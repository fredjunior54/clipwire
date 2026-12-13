use crate::clipboard::{self, Clipboard, Read};
use crate::pairing::{pair_server, within};
use crate::protocol::{encode_message, read_control, read_message, write_message, Message};
use crate::state::State;
use crate::tls;
use std::collections::HashMap;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{self as async_io, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Mutex, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_rustls::server::TlsStream;

pub(crate) const MAX_PENDING_CONNECTIONS: usize = 32;
type PendingFrame = Option<Arc<[u8]>>;
type PeerMap = Arc<Mutex<HashMap<u64, watch::Sender<PendingFrame>>>>;

pub(crate) async fn serve<F, Fut>(
    listener: TcpListener,
    state: State,
    clipboard: Arc<dyn Clipboard>,
    approve: F,
    report_limit: impl Fn(bool) + Clone + Send + Sync + 'static,
    stop: impl Future<Output = ()>,
) -> Result<(), String>
where
    F: Fn(u32, SocketAddr) -> Fut + Clone + Send + Sync + 'static,
    Fut: Future<Output = Result<bool, String>> + Send,
{
    let acceptor = tls::acceptor(state.identity()?)?;
    let state = Arc::new(state);
    let pairing = Arc::new(Mutex::new(()));
    let pending = Arc::new(Semaphore::new(MAX_PENDING_CONNECTIONS));
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    tracing::info!("🔌 Server listening on {addr}");

    let peers: PeerMap = Arc::new(Mutex::new(HashMap::new()));

    // Shared "last known clipboard" so applying a remote update does not echo back
    let last = Arc::new(Mutex::new(Some(Read::NoText)));

    // Spawn clipboard polling task for the server itself
    let server_clipboard = clipboard.clone();
    let server_peers = peers.clone();
    let last_poll = last.clone();
    let mut tasks = JoinSet::new();
    let poll_limit = report_limit.clone();
    tasks.spawn(async move {
        loop {
            tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;

            let update = {
                let mut guard = last_poll.lock().await;
                clipboard::changed(&*server_clipboard, &mut guard).await
            };
            if let Some(update) = update {
                poll_limit(matches!(update, Read::TooLarge));
                if let Read::Text(content) = update {
                    broadcast(&server_peers, &Message::ClipboardUpdate { content }, None).await;
                }
            }
        }
    });

    tokio::pin!(stop);
    for next_id in 0u64.. {
        let (socket, peer_addr) = loop {
            tokio::select! {
                _ = &mut stop => {
                    tasks.shutdown().await;
                    return Ok(());
                }
                _ = tasks.join_next(), if !tasks.is_empty() => {},
                incoming = listener.accept() => break incoming.map_err(|e| format!("Accept connection: {e}"))?,
            }
        };
        let Ok(permit) = pending.clone().try_acquire_owned() else {
            // Drop the socket before spawning a task or starting TLS.
            continue;
        };
        let acceptor = acceptor.clone();
        let state = state.clone();
        let pairing = pairing.clone();

        let peers = peers.clone();
        let clipboard = clipboard.clone();
        let last = last.clone();

        let approve = approve.clone();
        let report_limit = report_limit.clone();
        tasks.spawn(async move {
            let result = async {
                let mut stream = within(tls::HANDSHAKE_TIMEOUT, async {
                    acceptor
                        .accept(socket)
                        .await
                        .map_err(|e| format!("TLS handshake failed: {e}"))
                })
                .await?;
                tls::check_alpn(stream.get_ref().1.alpn_protocol())?;
                match within(tls::HANDSHAKE_TIMEOUT, read_control(&mut stream)).await? {
                    Message::PairRequest => {
                        if let Ok(_guard) = pairing.try_lock() {
                            let label = peer_addr.ip().to_string();
                            pair_server(&mut stream, &state, Some(&label), |code| {
                                approve(code, peer_addr)
                            })
                            .await?;
                            return Ok(());
                        }
                        within(
                            tls::HANDSHAKE_TIMEOUT,
                            write_message(&mut stream, &Message::Rejected),
                        )
                        .await
                    }
                    Message::Authenticate(token) if state.allows(&token) => {
                        handle_client(
                            stream,
                            next_id,
                            peers,
                            clipboard,
                            last,
                            report_limit,
                            permit,
                        )
                        .await
                    }
                    _ => {
                        within(
                            tls::HANDSHAKE_TIMEOUT,
                            write_message(&mut stream, &Message::Rejected),
                        )
                        .await
                    }
                }
            }
            .await;
            if let Err(e) = result {
                tracing::warn!("Connection from {peer_addr} ended: {e}");
            }
        });
    }
    Ok(())
}

async fn handle_client(
    mut stream: TlsStream<TcpStream>,
    peer_id: u64,
    peers: PeerMap,
    clipboard: Arc<dyn Clipboard>,
    last: Arc<Mutex<Option<Read>>>,
    report_limit: impl Fn(bool),
    permit: OwnedSemaphorePermit,
) -> Result<(), String> {
    let (outbox, inbox) = watch::channel(None);
    peers.lock().await.insert(peer_id, outbox);
    let result = async {
        within(
            tls::HANDSHAKE_TIMEOUT,
            write_message(&mut stream, &Message::Authenticated),
        )
        .await?;
        // Existing sync sessions must not consume pending-connection slots.
        drop(permit);
        let (read_half, write_half) = async_io::split(stream);
        tokio::select! {
            result = receive_updates(read_half, peer_id, &peers, &*clipboard, &last, report_limit) => result,
            result = send_updates(write_half, inbox) => result,
        }
    }
    .await;
    peers.lock().await.remove(&peer_id);
    result
}

async fn receive_updates(
    mut read_half: impl async_io::AsyncRead + Unpin,
    peer_id: u64,
    peers: &PeerMap,
    clipboard: &dyn Clipboard,
    last: &Mutex<Option<Read>>,
    report_limit: impl Fn(bool),
) -> Result<(), String> {
    // Read messages from client
    loop {
        let msg = match read_message(&mut read_half).await {
            Ok(m) => m,
            Err(e) => {
                tracing::info!("🔌 Client {} closed: {}", peer_id, e);
                break;
            }
        };

        match msg {
            Message::ClipboardUpdate { content } => {
                tracing::info!(
                    "📤 Received clipboard update from {} ({} bytes)",
                    peer_id,
                    content.len()
                );

                // Apply to server's local clipboard and remember it (no echo)
                {
                    let mut guard = last.lock().await;
                    match clipboard.write(&content).await {
                        Ok(()) => {
                            if matches!(*guard, Some(Read::TooLarge)) {
                                report_limit(false);
                            }
                            *guard = Some(Read::Text(content.clone()));
                        }
                        Err(error) => tracing::warn!(%error, "Failed to write server clipboard"),
                    }
                }

                // Broadcast to all other peers
                broadcast(peers, &Message::ClipboardUpdate { content }, Some(peer_id)).await;
            }
            _ => break,
        }
    }

    Ok(())
}

async fn send_updates(
    mut writer: impl AsyncWrite + Unpin,
    mut inbox: watch::Receiver<PendingFrame>,
) -> Result<(), String> {
    while inbox.changed().await.is_ok() {
        let pending = inbox.borrow_and_update().clone();
        if let Some(frame) = pending {
            within(tls::HANDSHAKE_TIMEOUT, async {
                writer.write_all(&frame).await.map_err(|e| e.to_string())?;
                writer.flush().await.map_err(|e| e.to_string())
            })
            .await?;
        }
    }
    Ok(())
}

async fn broadcast(peers: &PeerMap, msg: &Message, exclude_id: Option<u64>) {
    let frame: Arc<[u8]> = match encode_message(msg) {
        Ok(frame) => frame.into(),
        Err(e) => {
            tracing::error!("Failed to serialize clipboard update: {e}");
            return;
        }
    };
    // Keep only the latest pending clipboard value for each peer, without waiting for network I/O.
    for (&id, outbox) in peers.lock().await.iter() {
        if Some(id) != exclude_id {
            let _ = outbox.send(Some(frame.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn slow_peer_does_not_block_and_keeps_only_the_latest_pending_update() {
        let peers = PeerMap::default();
        let (slow_outbox, slow_inbox) = watch::channel(None);
        let (fast_outbox, fast_inbox) = watch::channel(None);
        peers
            .lock()
            .await
            .extend([(0, slow_outbox), (1, fast_outbox)]);
        let (slow_writer, mut slow_reader) = async_io::duplex(1);
        let (fast_writer, mut fast_reader) = async_io::duplex(256);
        let slow = tokio::spawn(send_updates(slow_writer, slow_inbox));
        let fast = tokio::spawn(send_updates(fast_writer, fast_inbox));
        within(std::time::Duration::from_secs(3), async {
            let update = |content: &str| Message::ClipboardUpdate { content: content.into() };
            broadcast(&peers, &update("first"), None).await;
            // Wait for the slow writer to start a frame it cannot finish by itself.
            let mut first_byte = [0];
            async_io::AsyncReadExt::read_exact(&mut slow_reader, &mut first_byte).await.unwrap();
            broadcast(&peers, &update("superseded"), None).await;
            broadcast(&peers, &update("latest"), None).await;
            loop {
                if matches!(read_message(&mut fast_reader).await?, Message::ClipboardUpdate { content } if content == "latest") {
                    break;
                }
            }
            let mut first_frame = vec![0; encode_message(&update("first"))?.len() - 1];
            async_io::AsyncReadExt::read_exact(&mut slow_reader, &mut first_frame).await.unwrap();
            assert!(matches!(read_message(&mut slow_reader).await?, Message::ClipboardUpdate { content } if content == "latest"));
            Ok(())
        }).await.unwrap();
        slow.abort();
        fast.abort();
    }
}
