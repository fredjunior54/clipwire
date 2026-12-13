use crate::protocol::{read_control, write_message, Message};
use crate::state::{Pairing, State};
use crate::tls;
use ring::rand::{SecureRandom, SystemRandom};
use std::future::Future;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio_rustls::{client, server};

const LABEL: &[u8] = b"EXPORTER-Clipwire-Pairing-v1";
const PAIRING_TIMEOUT: Duration = Duration::from_secs(100);

pub async fn run<F, Fut>(address: String, state: &State, approve: F) -> Result<Pairing, String>
where
    F: FnOnce(u32) -> Fut,
    Fut: Future<Output = Result<bool, String>>,
{
    let stream = tls::dial(&address, None).await?;
    let paired = within(PAIRING_TIMEOUT, pair_client(stream, address, approve)).await?;
    state.save_pairing(&paired)?;
    Ok(paired)
}

pub const REJECTED: &str = "Pairing was rejected. Remove the saved pairing and pair again.";

pub async fn connect(pairing: &Pairing) -> Result<client::TlsStream<TcpStream>, String> {
    let mut stream = tls::dial(&pairing.address, Some(&pairing.certificate)).await?;
    within(tls::HANDSHAKE_TIMEOUT, async {
        write_message(&mut stream, &Message::Authenticate(pairing.token)).await?;
        match read_control(&mut stream).await? {
            Message::Authenticated => Ok(()),
            Message::Rejected => Err(REJECTED.into()),
            _ => Err("Unexpected authentication response.".into()),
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
    label: Option<&str>,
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
        state.allow(&token, label)?;
        write_message(stream, &Message::Paired(token)).await
    })
    .await
}

pub async fn within<T>(
    duration: Duration,
    operation: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    tokio::time::timeout(duration, operation)
        .await
        .map_err(|_| "Request timed out.")?
}

const CODE_DIGITS: u32 = 4;

fn display_code(bytes: [u8; 8]) -> u32 {
    (u64::from_be_bytes(bytes) % 10_u64.pow(CODE_DIGITS)) as u32
}

pub fn format_code(code: u32) -> String {
    format!("{code:0width$}", width = CODE_DIGITS as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{Clipboard, Read};
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    #[test]
    fn pairing_code_has_exactly_four_digits() {
        assert_eq!(format_code(display_code(0_u64.to_be_bytes())), "0000");
        assert_eq!(format_code(display_code(10_042_u64.to_be_bytes())), "0042");
        assert_eq!(format_code(display_code(9_999_u64.to_be_bytes())), "9999");
    }

    #[derive(Default)]
    struct MemoryClipboard(Mutex<String>);

    #[async_trait]
    impl Clipboard for MemoryClipboard {
        async fn read(&self) -> Result<Read, String> {
            Ok(Read::Text(self.0.lock().unwrap().clone()))
        }

        async fn write(&self, content: &str) -> Result<(), String> {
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
            pair_server(&mut stream, &server_state, None, |code| async move {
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
            |_, _| async { Ok(false) },
            |_| (),
            std::future::pending(),
        ));
        let mut stored = State::at(client_path).unwrap().pairing().unwrap().unwrap();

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
        assert_eq!(clipboard.read().await.unwrap(), Read::Text(String::new()));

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
        clipboard.write("server update").await.unwrap();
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
        assert_eq!(
            clipboard.read().await.unwrap(),
            Read::Text("client update".into())
        );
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
                    pair_server(&mut stream, &state, None, |_| async { Ok(server_approves) })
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
