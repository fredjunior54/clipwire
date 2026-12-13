use super::{read_text, write_text, Clipboard, Read};
use async_trait::async_trait;
use tokio::process::Command;

pub struct X11Clipboard;

#[async_trait]
impl Clipboard for X11Clipboard {
    async fn read(&self) -> Result<Read, String> {
        let mut command = Command::new("xclip");
        command.args(["-selection", "clipboard", "-t", "UTF8_STRING", "-o"]);
        read_text(command).await
    }

    async fn write(&self, content: &str) -> Result<(), String> {
        let mut command = Command::new("xclip");
        command.args(["-selection", "clipboard", "-t", "UTF8_STRING", "-i"]);
        write_text(command, content).await
    }
}
