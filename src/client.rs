use crate::clipboard::Clipboard;
use crate::protocol::{read_message, write_message, Message};
use std::sync::Arc;
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_rustls::client::TlsStream;

pub async fn run(
    stream: TlsStream<TcpStream>,
    clipboard: Arc<dyn Clipboard>,
) -> Result<(), String> {
    let (mut read_half, mut write_half) = tokio::io::split(stream);
    tracing::info!("Connected to the paired server");

    // Shared "last known clipboard" so applying a remote update does not echo back
    let last = Arc::new(Mutex::new(String::new()));

    // Task: receive updates from the server and apply them locally

    let receive = async {
        loop {
            let msg = match read_message(&mut read_half).await {
                Ok(m) => m,
                Err(e) => {
                    tracing::info!("🔌 Server connection closed: {}", e);
                    return Err(format!("Server connection closed: {e}"));
                }
            };

            match msg {
                Message::ClipboardUpdate { content } => {
                    tracing::info!("📥 Received clipboard update ({} bytes)", content.len());
                    // Hold the guard across write+update so the polling loop can
                    // never observe a "local change" caused by this remote write.
                    let mut guard = last.lock().await;
                    if let Err(e) = clipboard.write(&content) {
                        tracing::error!("❌ Failed to write clipboard: {}", e);
                    }
                    *guard = content;
                }
                _ => return Err("Unexpected message from server.".into()),
            }
        }
    };

    // Loop: poll local clipboard and send changes to the server
    let send = async {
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
                    return Err(format!("Failed to send clipboard update: {e}"));
                }
            }
        }
    };
    tokio::select! { result = receive => result, result = send => result }
}
