use crate::state::Token;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Serialize, Deserialize)]
pub enum Message {
    PairRequest,
    PairReady,
    PairConfirm,
    Paired(Token),
    Authenticate(Token),
    Authenticated,
    Rejected,
    ClipboardUpdate { content: String },
}

/// Upper bound for a single framed message (16 MiB).
pub const MAX_MESSAGE_SIZE: u32 = 16 * 1024 * 1024;
// Bincode encodes a 4-byte variant tag and an 8-byte string length.
pub const MAX_CLIPBOARD_TEXT: usize = MAX_MESSAGE_SIZE as usize - 12;

/// Serializes `msg` into a length-prefixed frame: `[u32 big-endian length][bincode payload]`.
pub fn encode_message(msg: &Message) -> Result<Vec<u8>, String> {
    if bincode::serialized_size(msg).map_err(|e| e.to_string())? > u64::from(MAX_MESSAGE_SIZE) {
        return Err("Message exceeds the 16 MiB limit.".into());
    }
    let payload = bincode::serialize(msg).map_err(|e| e.to_string())?;
    let len = payload.len() as u32;

    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(&payload);
    Ok(frame)
}

/// Writes a single framed message. TCP is a byte stream, so every message is
/// length-prefixed to prevent coalescing/splitting across reads.
pub async fn write_message<W>(writer: &mut W, msg: &Message) -> Result<(), String>
where
    W: AsyncWrite + Unpin,
{
    let frame = encode_message(msg)?;
    writer
        .write_all(&frame)
        .await
        .map_err(|e| format!("Failed to write message: {e}"))?;
    writer
        .flush()
        .await
        .map_err(|e| format!("Failed to flush message: {e}"))
}

/// Reads exactly one framed message. Returns an error on EOF or malformed input.
pub async fn read_message<R>(reader: &mut R) -> Result<Message, String>
where
    R: AsyncRead + Unpin,
{
    read_frame(reader, MAX_MESSAGE_SIZE).await
}

pub async fn read_control<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Message, String> {
    read_frame(reader, 128).await
}

async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R, limit: u32) -> Result<Message, String> {
    let mut len_buf = [0u8; 4];
    reader
        .read_exact(&mut len_buf)
        .await
        .map_err(|e| format!("Failed to read message length: {}", e))?;

    let len = u32::from_be_bytes(len_buf);
    if len == 0 || len > limit {
        return Err(format!("Invalid message length: {}", len));
    }

    let mut payload = vec![0u8; len as usize];
    reader
        .read_exact(&mut payload)
        .await
        .map_err(|e| format!("Failed to read message body: {}", e))?;

    bincode::deserialize(&payload).map_err(|e| format!("Failed to deserialize message: {}", e))
}
