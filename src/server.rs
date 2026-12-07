use crate::clipboard::Clipboard;
use crate::protocol::{encode_message, read_message, Message};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

type PeerMap = Arc<Mutex<HashMap<String, Arc<Mutex<OwnedWriteHalf>>>>>;

pub async fn run(bind: &str, port: u16, clipboard: Arc<dyn Clipboard>) -> Result<(), String> {
    let addr = format!("{}:{}", bind, port);
    let listener = TcpListener::bind(&addr)
        .await
        .map_err(|e| format!("Failed to bind to {}: {}", addr, e))?;

    tracing::info!("🔌 Server listening on {}", addr);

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

    loop {
        let (socket, peer_addr) = listener
            .accept()
            .await
            .map_err(|e| format!("Failed to accept connection: {}", e))?;

        tracing::info!("📥 New client connected from {}", peer_addr);

        let peers = peers.clone();
        let clipboard = clipboard.clone();
        let last = last.clone();

        tokio::spawn(async move {
            if let Err(e) = handle_client(socket, peer_addr, peers, clipboard, last).await {
                tracing::error!("❌ Client error from {}: {}", peer_addr, e);
            }
            tracing::info!("📤 Client disconnected from {}", peer_addr);
        });
    }
}

async fn handle_client(
    socket: TcpStream,
    peer_addr: SocketAddr,
    peers: PeerMap,
    clipboard: Arc<dyn Clipboard>,
    last: Arc<Mutex<String>>,
) -> Result<(), String> {
    let (mut read_half, write_half) = socket.into_split();
    let write_half = Arc::new(Mutex::new(write_half));

    // Read Hello message
    let msg = read_message(&mut read_half)
        .await
        .map_err(|e| format!("Failed to read hello: {}", e))?;

    let peer_id = match msg {
        Message::Hello { peer_id } => peer_id,
        _ => return Err("Expected Hello message".to_string()),
    };

    tracing::info!("🤝 Client {} connected from {}", peer_id, peer_addr);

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
            Message::Hello { .. } => {
                tracing::warn!("⚠️  Unexpected Hello from {}", peer_id);
            }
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
    let targets: Vec<(String, Arc<Mutex<OwnedWriteHalf>>)> = {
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
        if let Err(e) = write_half.write_all(&frame).await {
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
