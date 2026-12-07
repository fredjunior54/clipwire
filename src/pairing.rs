use crate::protocol::{read_control, write_message, Message};
use crate::state::{Pairing, State};
use crate::tls;
use ring::rand::{SecureRandom, SystemRandom};
use rustix::event::{poll, PollFd, PollFlags, Timespec};
use rustix::termios::{tcflush, QueueSelector};
use std::future::Future;
use std::io::{self, IsTerminal, Write};
use std::net::IpAddr;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_rustls::{client, server};

const LABEL: &[u8] = b"EXPORTER-Clipwire-Pairing-v1";
const PAIRING_TIMEOUT: Duration = Duration::from_secs(100);

pub async fn run(server: &str, state: &State) -> Result<(), String> {
    if !io::stdin().is_terminal() {
        return Err("Run `clipwire pair` in an interactive terminal.".into());
    }
    let address = address(server)?;
    let stream = tls::dial(&address, None).await?;
    let paired = within(PAIRING_TIMEOUT, pair_client(stream, address, confirm)).await?;
    state.save_pairing(&paired)?;
    println!(
        "Paired with {}. Run `clipwire connect` to sync.",
        paired.address
    );
    Ok(())
}

pub async fn connect(pairing: &Pairing) -> Result<client::TlsStream<TcpStream>, String> {
    let mut stream = tls::dial(&pairing.address, Some(&pairing.certificate)).await?;
    within(tls::HANDSHAKE_TIMEOUT, async {
        write_message(&mut stream, &Message::Authenticate(pairing.token)).await?;
        match read_control(&mut stream).await? {
            Message::Authenticated => Ok(()),
            _ => Err("Pairing not accepted. Run `clipwire pair <server>` again.".into()),
        }
    })
    .await?;
    Ok(stream)
}

async fn pair_client<F, Fut>(
    mut stream: client::TlsStream<TcpStream>,
    address: String,
    approve: F,
) -> Result<Pairing, String>
where
    F: FnOnce(u32) -> Fut,
    Fut: Future<Output = Result<bool, String>>,
{
    write_message(&mut stream, &Message::PairRequest).await?;
    match read_control(&mut stream).await? {
        Message::PairReady => (),
        _ => return Err("Server is not available for pairing.".into()),
    }
    let session = stream.get_ref().1;
    let certificate = session
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or("Server did not present a certificate.")?
        .to_vec();
    let code = session
        .export_keying_material([0; 8], LABEL, None)
        .map_err(|e| e.to_string())?;
    if !approve(display_code(code)).await? {
        return Err("Pairing declined.".into());
    }
    write_message(&mut stream, &Message::PairConfirm).await?;
    match read_control(&mut stream).await? {
        Message::Paired(token) => Ok(Pairing {
            address,
            certificate,
            token,
        }),
        _ => Err("Server declined pairing.".into()),
    }
}

pub async fn pair_server<F, Fut>(
    stream: &mut server::TlsStream<TcpStream>,
    state: &State,
    approve: F,
) -> Result<(), String>
where
    F: FnOnce(u32) -> Fut,
    Fut: Future<Output = Result<bool, String>>,
{
    within(PAIRING_TIMEOUT, async {
        let code = stream
            .get_ref()
            .1
            .export_keying_material([0; 8], LABEL, None)
            .map_err(|e| e.to_string())?;
        write_message(stream, &Message::PairReady).await?;
        if !approve(display_code(code)).await? {
            write_message(stream, &Message::Rejected).await?;
            return Err("Pairing declined.".into());
        }
        if !matches!(read_control(stream).await?, Message::PairConfirm) {
            return Err("Client did not confirm pairing.".into());
        }
        let mut token = [0; 32];
        SystemRandom::new()
            .fill(&mut token)
            .map_err(|_| "Cannot generate a pairing credential.")?;
        state.allow(&token)?;
        write_message(stream, &Message::Paired(token)).await
    })
    .await
}

pub async fn confirm(code: u32) -> Result<bool, String> {
    tokio::task::spawn_blocking(move || {
        let stdin = io::stdin();
        if !stdin.is_terminal() {
            return Ok(false);
        }
        tcflush(&stdin, QueueSelector::IFlush).map_err(|e| e.to_string())?;
        print!(
            "Pairing code: {code:08}\nIf the other terminal shows the same code, type yes [y/N]: "
        );
        io::stdout().flush().map_err(|e| e.to_string())?;
        let ready = poll(
            &mut [PollFd::new(&stdin, PollFlags::IN)],
            Some(&Timespec {
                tv_sec: 90,
                tv_nsec: 0,
            }),
        )
        .map_err(|e| e.to_string())?;
        if ready == 0 {
            println!("\nPairing confirmation expired.");
            return Ok(false);
        }
        let mut answer = String::new();
        stdin.read_line(&mut answer).map_err(|e| e.to_string())?;
        Ok(matches!(answer.trim(), "yes" | "y"))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub async fn within<T>(
    duration: Duration,
    operation: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(duration, operation)
        .await
        .map_err(|_| "Request timed out.")?
}

fn display_code(bytes: [u8; 8]) -> u32 {
    (u64::from_be_bytes(bytes) % 100_000_000) as u32
}

fn address(server: &str) -> Result<String, String> {
    if server.trim().is_empty() {
        return Err("Supply a server as HOST or HOST:PORT.".into());
    }
    if let Ok(ip) = server.parse::<IpAddr>() {
        return Ok(std::net::SocketAddr::new(ip, 8484).to_string());
    }
    if server.starts_with('[') && server.ends_with(']') || !server.contains(':') {
        return Ok(format!("{server}:8484"));
    }
    Ok(server.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::Clipboard;
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    #[derive(Default)]
    struct MemoryClipboard(Mutex<String>);

    impl Clipboard for MemoryClipboard {
        fn read(&self) -> Result<String, String> {
            Ok(self.0.lock().unwrap().clone())
        }

        fn write(&self, content: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = content.to_owned();
            Ok(())
        }
    }

    #[tokio::test]
    async fn pair_then_authenticate_and_sync_over_tls_after_reload() {
        let dir = tempfile::tempdir().unwrap();
        let server_path = dir.path().join("server");
        let server_state = State::at(server_path.clone()).unwrap();
        let client_path = dir.path().join("client");
        let acceptor = tls::acceptor(server_state.identity().unwrap()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let pairing_server = tokio::spawn(async move {
            let mut stream = acceptor
                .accept(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            assert!(matches!(
                read_control(&mut stream).await.unwrap(),
                Message::PairRequest
            ));
            pair_server(&mut stream, &server_state, |code| async move {
                tx.send(code).unwrap();
                Ok(true)
            })
            .await
            .unwrap();
            listener
        });
        let stream = tls::dial(&address, None).await.unwrap();
        let paired = pair_client(stream, address.clone(), |code| async move {
            Ok(rx.await.unwrap() == code)
        })
        .await
        .unwrap();
        State::at(client_path.clone())
            .unwrap()
            .save_pairing(&paired)
            .unwrap();
        let listener = pairing_server.await.unwrap();
        let clipboard = Arc::new(MemoryClipboard::default());
        let server = tokio::spawn(crate::server::serve(
            listener,
            State::at(server_path).unwrap(),
            clipboard.clone(),
        ));
        let mut stored = State::at(client_path).unwrap().pairing().unwrap();

        // A fresh, unpaired connection cannot submit text or receive broadcasts.
        let mut stranger = tls::dial(&address, Some(&stored.certificate))
            .await
            .unwrap();
        write_message(
            &mut stranger,
            &Message::ClipboardUpdate {
                content: "untrusted".into(),
            },
        )
        .await
        .unwrap();
        assert!(matches!(
            read_control(&mut stranger).await.unwrap(),
            Message::Rejected
        ));
        assert_eq!(clipboard.read().unwrap(), "");

        let real_token = stored.token;
        stored.token = [0; 32];
        assert!(connect(&stored).await.is_err());
        stored.token = real_token;
        let mut sender = connect(&stored).await.unwrap();
        let mut receiver = connect(&stored).await.unwrap();
        let mut pending = Vec::new();
        for _ in 0..crate::server::MAX_PENDING_CONNECTIONS {
            pending.push(
                tls::dial(&address, Some(&stored.certificate))
                    .await
                    .unwrap(),
            );
        }
        assert!(tls::dial(&address, Some(&stored.certificate))
            .await
            .is_err());

        // Paired clients keep syncing even when all pending connection slots are occupied.
        clipboard.write("server update").unwrap();
        let msg = within(
            Duration::from_secs(3),
            crate::protocol::read_message(&mut receiver),
        )
        .await
        .unwrap();
        assert!(matches!(msg, Message::ClipboardUpdate { content } if content == "server update"));
        let msg = within(
            Duration::from_secs(3),
            crate::protocol::read_message(&mut sender),
        )
        .await
        .unwrap();
        assert!(matches!(msg, Message::ClipboardUpdate { content } if content == "server update"));
        write_message(
            &mut sender,
            &Message::ClipboardUpdate {
                content: "client update".into(),
            },
        )
        .await
        .unwrap();
        let msg = within(
            Duration::from_secs(3),
            crate::protocol::read_message(&mut receiver),
        )
        .await
        .unwrap();
        assert!(matches!(msg, Message::ClipboardUpdate { content } if content == "client update"));
        assert_eq!(clipboard.read().unwrap(), "client update");
        assert!(within(
            Duration::from_millis(400),
            crate::protocol::read_message(&mut sender)
        )
        .await
        .is_err());

        drop(pending);
        within(Duration::from_secs(3), async {
            loop {
                if connect(&stored).await.is_ok() {
                    return Ok(());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();

        let replacement = State::at(dir.path().join("replacement"))
            .unwrap()
            .identity()
            .unwrap();
        stored.certificate = replacement.certificate;
        assert!(connect(&stored)
            .await
            .err()
            .unwrap()
            .contains("differs from the saved pairing"));
        server.abort();
    }

    #[tokio::test]
    async fn declined_pairing_never_creates_a_client_credential() {
        for server_approves in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = State::at(dir.path().to_owned()).unwrap();
            let acceptor = tls::acceptor(state.identity().unwrap()).unwrap();
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap().to_string();
            let server = tokio::spawn(async move {
                let mut stream = acceptor
                    .accept(listener.accept().await.unwrap().0)
                    .await
                    .unwrap();
                assert!(matches!(
                    read_control(&mut stream).await.unwrap(),
                    Message::PairRequest
                ));
                assert!(
                    pair_server(&mut stream, &state, |_| async { Ok(server_approves) })
                        .await
                        .is_err()
                );
            });
            let stream = tls::dial(&address, None).await.unwrap();
            assert!(
                pair_client(stream, address, |_| async { Ok(!server_approves) })
                    .await
                    .is_err()
            );
            server.await.unwrap();
            assert!(!dir.path().join("paired-clients").exists());
        }
    }
}
