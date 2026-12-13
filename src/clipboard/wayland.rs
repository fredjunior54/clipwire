use super::{read_text, write_text, Clipboard, Read};
use async_trait::async_trait;
use tokio::process::Command;

pub struct WaylandClipboard;

#[async_trait]
impl Clipboard for WaylandClipboard {
    async fn read(&self) -> Result<Read, String> {
        let mut list = Command::new("wl-paste");
        list.arg("--list-types");
        let Read::Text(types) = read_text(list).await? else {
            return Ok(Read::NoText);
        };
        let Some(mime) = plain_text_type(&types) else {
            return Ok(Read::NoText);
        };
        let mut command = Command::new("wl-paste");
        command.args(["--type", mime, "--no-newline"]);
        read_text(command).await
    }

    async fn write(&self, content: &str) -> Result<(), String> {
        let mut command = Command::new("wl-copy");
        command.args(["--type", "text/plain;charset=utf-8"]);
        write_text(command, content).await
    }
}

fn plain_text_type(types: &str) -> Option<&'static str> {
    if types.lines().any(|mime| mime == "text/uri-list") {
        return None;
    }
    ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"]
        .into_iter()
        .find(|wanted| types.lines().any(|mime| mime == *wanted))
}

#[cfg(test)]
mod tests {
    use super::plain_text_type;

    #[test]
    fn accepts_plain_text_but_not_images_or_file_offers_with_text_aliases() {
        assert_eq!(plain_text_type("image/png\n"), None);
        assert_eq!(
            plain_text_type("text/uri-list\nUTF8_STRING\ntext/plain\n"),
            None
        );
        assert_eq!(
            plain_text_type("text/plain\ntext/plain;charset=utf-8\n"),
            Some("text/plain;charset=utf-8")
        );
        assert_eq!(plain_text_type("UTF8_STRING\n"), Some("UTF8_STRING"));
    }
}
