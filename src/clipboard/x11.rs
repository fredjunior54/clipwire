use super::Clipboard;
use std::process::Command;

pub struct X11Clipboard;

impl Clipboard for X11Clipboard {
    fn read(&self) -> Result<String, String> {
        let output = Command::new("xclip")
            .args(["-selection", "clipboard", "-o"])
            .output()
            .map_err(|e| format!("Failed to run xclip: {}", e))?;

        if !output.status.success() {
            return Err(format!(
                "xclip failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }

        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    }

    fn write(&self, content: &str) -> Result<(), String> {
        let mut child = Command::new("xclip")
            .args(["-selection", "clipboard", "-i"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn xclip: {}", e))?;

        use std::io::Write;
        if let Some(ref mut stdin) = child.stdin {
            stdin
                .write_all(content.as_bytes())
                .map_err(|e| format!("Failed to write to xclip stdin: {}", e))?;
        }

        let status = child
            .wait()
            .map_err(|e| format!("Failed to wait for xclip: {}", e))?;

        if !status.success() {
            return Err("xclip write failed".to_string());
        }

        Ok(())
    }
}
