//! One exchange per connection. Once connected, even a lost reply is final.

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use std::io::ErrorKind;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

const DEADLINE: Duration = Duration::from_secs(3);
const MAX_REPLY: u64 = 1 << 20;

pub(super) async fn ask(request: Value) -> Result<Option<Value>> {
    tokio::time::timeout(DEADLINE, exchange(request)).await.context("Yori app did not answer within 3 seconds")?
}

#[cfg(unix)]
async fn exchange(request: Value) -> Result<Option<Value>> {
    let mut socket = match tokio::net::UnixStream::connect(super::paths::socket()?).await {
        Ok(socket) => socket,
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => return Ok(None),
        Err(e) => return Err(e).context("connecting to the Yori app"),
    };
    let mut line = serde_json::to_vec(&request)?;
    line.push(b'\n');
    socket.write_all(&line).await.context("writing to the Yori app")?;
    Ok(Some(read_reply(socket).await?))
}

#[cfg(not(unix))]
async fn exchange(_: Value) -> Result<Option<Value>> {
    Ok(None)
}

async fn read_reply(reader: impl AsyncRead + Unpin) -> Result<Value> {
    let mut line = Vec::new();
    BufReader::new(reader.take(MAX_REPLY)).read_until(b'\n', &mut line).await?;
    ensure!(line.ends_with(b"\n"), "incomplete Yori app reply or reply exceeds 1 MiB");
    let reply: Value = serde_json::from_slice(&line).context("invalid JSON from the Yori app")?;
    ensure!(reply["ok"].is_boolean(), "invalid Yori app reply, expected a boolean ok");
    ensure!(reply["ok"] == false || reply["error"].is_null(), "Yori app reported both success and an error");
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn exactly_one_bounded_line_is_enough() {
        let mut line = String::from(r#"{"ok":true}"#);
        line.push_str(&" ".repeat(MAX_REPLY as usize - line.len() - 1));
        line.push('\n');
        assert_eq!(read_reply(line.as_bytes()).await.unwrap()["ok"], true);
        assert!(read_reply(format!(" {line}").as_bytes()).await.is_err());
        assert!(read_reply(b"{\"ok\":true,\"error\":\"refused\"}\n".as_slice()).await.is_err());
        assert_eq!(read_reply(b"{\"ok\":false}\n{}\n".as_slice()).await.unwrap()["ok"], false);
    }
}
