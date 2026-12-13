use crate::clipboard::{self, Clipboard, Read};
use crate::protocol::{read_message, write_message, Message};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::Mutex;

pub async fn run(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    clipboard: &dyn Clipboard,
    report_limit: impl Fn(bool),
) -> Result<(), String> {
    let (mut read_half, mut write_half) = tokio::io::split(stream);
    tracing::info!("Connected to the paired server");

    // Never publish the contents left in the clipboard before this connection started.
    let baseline = clipboard.read().await.ok();
    report_limit(matches!(baseline, Some(Read::TooLarge)));
    let last = Mutex::new(baseline);

    let receive = async {
        loop {
            match read_message(&mut read_half).await? {
                Message::ClipboardUpdate { content } => {
                    let mut guard = last.lock().await;
                    match clipboard.write(&content).await {
                        Ok(()) => {
                            if matches!(*guard, Some(Read::TooLarge)) {
                                report_limit(false);
                            }
                            *guard = Some(Read::Text(content));
                        }
                        Err(error) => tracing::warn!(%error, "Failed to write clipboard"),
                    }
                }
                _ => return Err("Unexpected message from server.".into()),
            }
        }
    };

    let send = async {
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let update = {
                let mut guard = last.lock().await;
                clipboard::changed(clipboard, &mut guard).await
            };
            if let Some(update) = update {
                report_limit(matches!(update, Read::TooLarge));
                if let Read::Text(content) = update {
                    write_message(&mut write_half, &Message::ClipboardUpdate { content }).await?;
                }
            }
        }
    };
    tokio::select! { result = receive => result, result = send => result }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex as SyncMutex};
    use tokio::sync::mpsc;
    use tokio::time::timeout;

    struct TestClipboard(SyncMutex<Read>);

    #[async_trait]
    impl Clipboard for TestClipboard {
        async fn read(&self) -> Result<Read, String> {
            Ok(match &*self.0.lock().unwrap() {
                Read::TooLarge => Read::TooLarge,
                Read::Text(text) => Read::Text(text.clone()),
                Read::NoText => Read::NoText,
            })
        }

        async fn write(&self, content: &str) -> Result<(), String> {
            *self.0.lock().unwrap() = Read::Text(content.into());
            Ok(())
        }
    }

    #[tokio::test]
    async fn reconnect_does_not_replay_old_text_and_oversized_copies_do_not_disconnect() {
        let clipboard = Arc::new(TestClipboard(SyncMutex::new(Read::Text(
            "Offline text".into(),
        ))));
        let (local, mut remote) = tokio::io::duplex(1024);
        let (status, mut notices) = mpsc::unbounded_channel();
        let client = tokio::spawn({
            let clipboard = clipboard.clone();
            async move {
                run(local, &*clipboard, |limited| {
                    let _ = status.send(limited);
                })
                .await
            }
        });
        assert_eq!(notices.recv().await, Some(false));
        assert!(
            timeout(Duration::from_millis(400), read_message(&mut remote))
                .await
                .is_err()
        );
        *clipboard.0.lock().unwrap() = Read::TooLarge;
        assert_eq!(
            timeout(Duration::from_secs(2), notices.recv())
                .await
                .unwrap(),
            Some(true)
        );
        *clipboard.0.lock().unwrap() = Read::Text("Fresh copy".into());
        let update = timeout(Duration::from_secs(2), read_message(&mut remote))
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(update, Message::ClipboardUpdate { content } if content == "Fresh copy"));
        assert_eq!(notices.recv().await, Some(false));
        client.abort();
    }
}
