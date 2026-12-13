mod wayland;
mod x11;

use crate::protocol::MAX_CLIPBOARD_TEXT;
use async_trait::async_trait;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);
pub const LIMIT_NOTICE: &str = "Clipboard text exceeds the 16 MiB message limit. Update skipped.";

#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    Text(String),
    NoText,
    TooLarge,
}

#[async_trait]
pub trait Clipboard: Send + Sync {
    async fn read(&self) -> Result<Read, String>;
    async fn write(&self, content: &str) -> Result<(), String>;
}

// A missing baseline means the first successful read must not publish existing text.
pub async fn changed(clipboard: &dyn Clipboard, last: &mut Option<Read>) -> Option<Read> {
    match clipboard.read().await {
        Ok(value) if Some(&value) != last.as_ref() => {
            let previous = last.replace(value);
            match last.as_ref()? {
                Read::Text(text) if previous.is_some() => Some(Read::Text(text.clone())),
                Read::Text(_) => None,
                Read::NoText => Some(Read::NoText),
                Read::TooLarge => Some(Read::TooLarge),
            }
        }
        Ok(_) => None,
        Err(error) => {
            tracing::debug!(%error, "Clipboard read failed");
            None
        }
    }
}

pub fn detect_backend() -> Result<Box<dyn Clipboard>, String> {
    let (tools, clipboard): (&[_], Box<dyn Clipboard>) = if std::env::var_os("WAYLAND_DISPLAY")
        .is_some_and(|display| !display.is_empty())
    {
        (
            &["wl-paste", "wl-copy"],
            Box::new(wayland::WaylandClipboard),
        )
    } else if std::env::var_os("DISPLAY").is_some_and(|display| !display.is_empty()) {
        (&["xclip"], Box::new(x11::X11Clipboard))
    } else {
        return Err("No display server found (neither WAYLAND_DISPLAY nor DISPLAY is set).".into());
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    for tool in tools {
        require_tool(tool, &path)?;
    }
    Ok(clipboard)
}

fn require_tool(tool: &str, path: &std::ffi::OsStr) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    if std::env::split_paths(path).any(|dir| {
        dir.join(tool)
            .metadata()
            .is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
    }) {
        Ok(())
    } else {
        Err(format!(
            "Clipboard tool `{tool}` is missing. Install it and try again."
        ))
    }
}

async fn read_text(mut command: Command) -> Result<Read, String> {
    let mut child = command
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or("Clipboard command has no output pipe.")?;
    let result = tokio::time::timeout(COMMAND_TIMEOUT, async {
        let mut bytes = Vec::new();
        (&mut stdout)
            .take((MAX_CLIPBOARD_TEXT + 1) as u64)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() > MAX_CLIPBOARD_TEXT {
            return Ok(Read::TooLarge);
        }
        if !child.wait().await?.success() {
            return Ok(Read::NoText);
        }
        Ok::<_, std::io::Error>(String::from_utf8(bytes).map_or(Read::NoText, Read::Text))
    })
    .await;
    if !matches!(result, Ok(Ok(Read::NoText | Read::Text(_)))) {
        let _ = child.kill().await;
    }
    result
        .map_err(|_| "Clipboard read timed out.")?
        .map_err(|error| error.to_string())
}

async fn write_text(mut command: Command, content: &str) -> Result<(), String> {
    let mut child = command
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let result = tokio::time::timeout(COMMAND_TIMEOUT, async {
        let mut stdin = child
            .stdin
            .take()
            .ok_or("Clipboard command has no input pipe.")?;
        stdin
            .write_all(content.as_bytes())
            .await
            .map_err(|error| error.to_string())?;
        drop(stdin);
        match child.wait().await {
            Ok(status) if status.success() => Ok(()),
            Ok(status) => Err(format!("Clipboard command failed: {status}")),
            Err(error) => Err(error.to_string()),
        }
    })
    .await;
    if !matches!(result, Ok(Ok(()))) {
        let _ = child.kill().await;
    }
    result.map_err(|_| "Clipboard write timed out.")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_tool_is_named_in_the_startup_error() {
        let empty = tempfile::tempdir().unwrap();
        assert!(require_tool("wl-paste", empty.path().as_os_str())
            .unwrap_err()
            .contains("wl-paste"));
    }

    #[tokio::test]
    async fn ignores_invalid_utf8_and_bounds_helper_reads() {
        let mut invalid = Command::new("sh");
        invalid.args(["-c", "printf '\\377'"]);
        assert_eq!(read_text(invalid).await.unwrap(), Read::NoText);
        let large = Command::new("yes");
        assert_eq!(read_text(large).await.unwrap(), Read::TooLarge);
        let mut stuck = Command::new("sleep");
        stuck.arg("30");
        assert_eq!(
            read_text(stuck).await.unwrap_err(),
            "Clipboard read timed out."
        );
    }

    #[tokio::test]
    async fn a_helper_that_does_not_read_cannot_block_writes() {
        let mut stuck = Command::new("sleep");
        stuck.arg("30");
        assert_eq!(
            write_text(stuck, &"x".repeat(1024 * 1024))
                .await
                .unwrap_err(),
            "Clipboard write timed out."
        );
    }
}
