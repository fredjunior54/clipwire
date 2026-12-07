use crate::clipboard::Clipboard;
use crate::pairing::{confirm, pair_server, within};
use crate::protocol::{encode_message, read_control, read_message, write_message, Message};
use crate::state::State;
use crate::tls;
use std::collections::HashMap;
use std::io::{self, IsTerminal};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::{self as async_io, AsyncWriteExt, WriteHalf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio_rustls::server::TlsStream;

type PeerWriter = Arc<Mutex<WriteHalf<TlsStream<TcpStream>>>>;

type PeerMap = Arc<Mutex<HashMap<String, PeerWriter>>>;

pub async fn run(
    addr: SocketAddr,
    state: State,
    clipboard: Arc<dyn Clipboard>,
) -> Result<(), String> {
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed to bind to {addr}: {e}"))?;
    serve(listener, state, clipboard).await
}

pub(crate) async fn serve(
    listener: TcpListener,
    state: State,
    clipboard: Arc<dyn Clipboard>,
) -> Result<(), String> {
    let acceptor = tls::acceptor(state.identity()?)?;
    let state = Arc::new(state);
    let pairing = Arc::new(Mutex::new(()));
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    tracing::info!("🔌 Server listening on {addr}");

    let peers: PeerMap = Arc::new(Mutex::new(HashMap::new()));
    let server_id = format!("server-{}", std::process::id());

    // Shared "last known clipboard" so applying a remote update does not echo back
    let last: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));

    // Spawn clipboard polling task for the server itself
    let server_clipboard = clipboard.clone();
    let server_peers = peers.clone();
    let server_id_clone = server_id.clone();
    let last_poll = last.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;

            let to_send = {
                let mut guard = last_poll.lock().await;
                match server_clipboard.read() {
                    Ok(content) if content != *guard => {
                        *guard = content.clone();
                        tracing::info!("📋 Server clipboard changed ({} bytes)", content.len());
                        Some(content)
                    }
                    _ => None,
                }
            };

            if let Some(content) = to_send {
                broadcast(
                    &server_peers,
                    &Message::ClipboardUpdate { content },
                    &server_id_clone,
                )
                .await;
            }
        }
    });

    for next_id in 0u64.. {
        let (socket, peer_addr) = listener
            .accept()
            .await
            .map_err(|e| format!("Failed to accept connection: {}", e))?;

        let acceptor = acceptor.clone();
        let state = state.clone();
        let pairing = pairing.clone();

        let peers = peers.clone();
        let clipboard = clipboard.clone();
        let last = last.clone();

        tokio::spawn(async move {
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
                            if io::stdin().is_terminal() {
                                tracing::info!("Pairing requested by {peer_addr}");
                                pair_server(&mut stream, &state, confirm).await?;
                                tracing::info!("Client paired: {peer_addr}");
                                return Ok(());
                            }
                        }
                        within(
                            tls::HANDSHAKE_TIMEOUT,
                            write_message(&mut stream, &Message::Rejected),
                        )
                        .await
                    }
                    Message::Authenticate(token) if state.allows(&token) => {
                        within(
                            tls::HANDSHAKE_TIMEOUT,
                            write_message(&mut stream, &Message::Authenticated),
                        )
                        .await?;
                        handle_client(stream, next_id.to_string(), peers, clipboard, last).await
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
    stream: TlsStream<TcpStream>,
    peer_id: String,
    peers: PeerMap,
    clipboard: Arc<dyn Clipboard>,
    last: Arc<Mutex<String>>,
) -> Result<(), String> {
    let (mut read_half, write_half) = async_io::split(stream);
    let write_half = Arc::new(Mutex::new(write_half));
    // Register the peer's write half
    {
        let mut peers_guard = peers.lock().await;
        peers_guard.insert(peer_id.clone(), write_half);
    }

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
                    if let Err(e) = clipboard.write(&content) {
                        tracing::error!("❌ Failed to write to server clipboard: {}", e);
                    }
                    *guard = content.clone();
                }

                // Broadcast to all other peers
                broadcast(&peers, &Message::ClipboardUpdate { content }, &peer_id).await;
            }
            _ => break,
        }
    }

    // Remove from peers
    {
        let mut peers_guard = peers.lock().await;
        peers_guard.remove(&peer_id);
    }

    Ok(())
}

async fn broadcast(peers: &PeerMap, msg: &Message, exclude_id: &str) {
    let frame = match encode_message(msg) {
        Ok(f) => f,
        Err(e) => {
            tracing::error!("❌ Failed to serialize message: {}", e);
            return;
        }
    };

    // Snapshot the target write halves without holding the map lock during I/O
    let targets: Vec<(String, PeerWriter)> = {
        let peers_guard = peers.lock().await;
        peers_guard
            .iter()
            .filter(|(id, _)| id.as_str() != exclude_id)
            .map(|(id, w)| (id.clone(), w.clone()))
            .collect()
    };

    let mut dead = Vec::new();
    for (id, write_half) in targets {
        let mut write_half = write_half.lock().await;
        if let Err(e) = within(tls::HANDSHAKE_TIMEOUT, async {
            write_half
                .write_all(&frame)
                .await
                .map_err(|e| e.to_string())?;
            write_half.flush().await.map_err(|e| e.to_string())
        })
        .await
        {
            tracing::error!("❌ Failed to send to {}: {}", id, e);
            dead.push(id);
        }
    }

    if !dead.is_empty() {
        let mut peers_guard = peers.lock().await;
        for id in dead {
            peers_guard.remove(&id);
        }
    }
}
