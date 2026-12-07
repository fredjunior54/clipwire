use crate::clipboard::Clipboard;
use crate::protocol::{read_message, write_message, Message};
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio::sync::Mutex;

pub async fn run(server_addr: &str, clipboard: Arc<dyn Clipboard>) -> Result<(), String> {
    let mut stream = TcpStream::connect(server_addr)
        .await
        .map_err(|e| format!("Failed to connect to {}: {}", server_addr, e))?;

    tracing::info!("🔌 Connected to server at {}", server_addr);

    let peer_id = format!("client-{}", std::process::id());

    // Send Hello (framed)
    let hello = Message::Hello {
        peer_id: peer_id.clone(),
    };
    write_message(&mut stream, &hello).await?;

    // Split the stream into independent read/write halves (no shared lock)
    let (mut read_half, mut write_half) = stream.into_split();

    // Shared "last known clipboard" so applying a remote update does not echo back
    let last = Arc::new(Mutex::new(String::new()));

    // Task: receive updates from the server and apply them locally
    let clipboard_recv = clipboard.clone();
    let last_recv = last.clone();

    let recv_task = tokio::spawn(async move {
        loop {
            let msg = match read_message(&mut read_half).await {
                Ok(m) => m,
                Err(e) => {
                    tracing::info!("🔌 Server connection closed: {}", e);
                    break;
                }
            };

            match msg {
                Message::ClipboardUpdate { content } => {
                    tracing::info!("📥 Received clipboard update ({} bytes)", content.len());
                    // Hold the guard across write+update so the polling loop can
                    // never observe a "local change" caused by this remote write.
                    let mut guard = last_recv.lock().await;
                    if let Err(e) = clipboard_recv.write(&content) {
                        tracing::error!("❌ Failed to write clipboard: {}", e);
                    }
                    *guard = content;
                }
                Message::Hello { .. } => {}
            }
        }
    });

    // Loop: poll local clipboard and send changes to the server
    loop {
        tokio::time::sleep(tokio::time::Duration::from_millis(300)).await;

        let to_send = {
            let mut guard = last.lock().await;
            match clipboard.read() {
                Ok(content) if content != *guard => {
                    *guard = content.clone();
                    tracing::info!("📋 Local clipboard changed ({} bytes)", content.len());
                    Some(content)
                }
                _ => None,
            }
        };

        if let Some(content) = to_send {
            if let Err(e) =
                write_message(&mut write_half, &Message::ClipboardUpdate { content }).await
            {
                tracing::error!("❌ Failed to send to server: {}", e);
                break;
            }
        }
    }

    recv_task.abort();
    Ok(())
}
