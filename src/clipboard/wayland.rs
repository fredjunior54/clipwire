use super::Clipboard;
use std::process::Command;

pub struct WaylandClipboard;

impl Clipboard for WaylandClipboard {
    fn read(&self) -> Result<String, String> {
        // --no-newline: wl-paste appends a trailing newline by default,
        // which would corrupt the clipboard content on every sync.
        let output = Command::new("wl-paste")
            .arg("--no-newline")
            .output()
            .map_err(|e| format!("Failed to run wl-paste: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "wl-paste failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    fn write(&self, content: &str) -> Result<(), String> {
        let mut child = Command::new("wl-copy")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn wl-copy: {}", e))?;

        use std::io::Write;
        if let Some(ref mut stdin) = child.stdin {
            stdin
                .write_all(content.as_bytes())
                .map_err(|e| format!("Failed to write to wl-copy stdin: {}", e))?;
        }

        let status = child
            .wait()
            .map_err(|e| format!("Failed to wait for wl-copy: {}", e))?;

        if !status.success() {
            return Err("wl-copy write failed".to_string());
        }

        Ok(())
    }
}
