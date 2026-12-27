//! Minimal zero-dependency RFC 6455 WebSocket client/server codec for
//! tunneling Chrome DevTools Protocol (CDP) JSON text frames over loopback.
//!
//! Shared between `yori browser cdp` (server side for `chrome-devtools-mcp`)
//! and `yori-app` (client side to the isolated Agent `YoriBrowser` helper).

use std::io::{Error, ErrorKind, Result};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// RFC 6455 WebSocket handshake GUID.
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Maximum single assembled CDP text frame (12 MiB).
pub const MAX_WS_FRAME: usize = 12 * 1024 * 1024;

static NONCE_SEQ: AtomicU64 = AtomicU64::new(1);

fn io_err(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidData, msg.into())
}

fn next_bytes<const N: usize>() -> [u8; N] {
    let mut seed =
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0x9e37_79b9_7f4a_7c15)
            ^ NONCE_SEQ.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let mut out = [0u8; N];
    for b in &mut out {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *b = (seed >> 24) as u8;
    }
    out
}

/// Compute the RFC 6455 `Sec-WebSocket-Accept` value for `client_key`.
pub fn accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
    input.extend_from_slice(client_key.trim().as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    base64_encode(&sha1(&input))
}

/// Complete an RFC 6455 server handshake after reading an HTTP Upgrade request.
pub async fn send_server_handshake<W: AsyncWrite + Unpin>(writer: &mut W, client_key: &str) -> Result<()> {
    let accept = accept_key(client_key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    writer.write_all(resp.as_bytes()).await?;
    writer.flush().await
}

/// Perform an RFC 6455 client handshake to `host` at `path` (e.g. `/devtools/browser/...`).
pub async fn client_handshake<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S, host: &str, path: &str) -> Result<()> {
    let nonce: [u8; 16] = next_bytes();
    let key = base64_encode(&nonce);
    let req = format!(
        "GET {path} HTTP/1.1\r\n\
         Host: {host}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: {key}\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    let header = read_http_headers(stream).await?;
    let first = header.lines().next().unwrap_or("");
    if !first.contains(" 101 ") {
        return Err(io_err(format!("WebSocket handshake rejected: {first}")));
    }
    Ok(())
}

/// Read HTTP headers up to `\r\n\r\n` (bounded to 16 KiB).
pub async fn read_http_headers<R: AsyncRead + Unpin>(reader: &mut R) -> Result<String> {
    let mut buf = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    while !buf.ends_with(b"\r\n\r\n") {
        let n = reader.read(&mut byte).await?;
        if n == 0 {
            return Err(Error::new(ErrorKind::UnexpectedEof, "unexpected EOF reading HTTP headers"));
        }
        buf.push(byte[0]);
        if buf.len() > 16 * 1024 {
            return Err(io_err("HTTP headers exceed 16 KiB"));
        }
    }
    String::from_utf8(buf).map_err(|e| io_err(format!("non-UTF-8 HTTP headers: {e}")))
}

/// Decoded inbound WebSocket message.
#[derive(Debug, PartialEq, Eq)]
pub enum WsMsg {
    /// Complete UTF-8 text message (continuation frames already reassembled).
    Text(String),
    /// Peer sent Ping; caller should reply with Pong carrying the same bytes.
    Ping(Vec<u8>),
    /// Peer closed the connection cleanly.
    Close,
}

/// Read the next complete text/ping/close message from an RFC 6455 stream.
pub async fn read_msg<R: AsyncRead + Unpin>(reader: &mut R) -> Result<WsMsg> {
    let mut assembled = Vec::new();
    let mut in_text = false;
    loop {
        let (fin, opcode, payload) = read_raw_frame(reader).await?;
        match opcode {
            0x8 => return Ok(WsMsg::Close),
            0x9 => return Ok(WsMsg::Ping(payload)),
            0xA => continue,
            0x1 | 0x2 => {
                in_text = true;
                assembled = payload;
            }
            0x0 if in_text => append_fragment(&mut assembled, &payload)?,
            other => return Err(io_err(format!("unsupported WebSocket opcode {other:#x}"))),
        }
        if fin {
            return finish_text(assembled);
        }
    }
}

fn append_fragment(assembled: &mut Vec<u8>, payload: &[u8]) -> Result<()> {
    if assembled.len() + payload.len() > MAX_WS_FRAME {
        return Err(io_err(format!("fragmented WebSocket frame exceeds {MAX_WS_FRAME} bytes")));
    }
    assembled.extend_from_slice(payload);
    Ok(())
}

fn finish_text(assembled: Vec<u8>) -> Result<WsMsg> {
    let s = String::from_utf8(assembled).map_err(|e| io_err(format!("non-UTF-8 CDP frame: {e}")))?;
    Ok(WsMsg::Text(s))
}

/// Write one UTF-8 text frame (`masked = true` for client->server, `false` for server->client).
pub async fn write_text<W: AsyncWrite + Unpin>(writer: &mut W, text: &str, masked: bool) -> Result<()> {
    write_raw_frame(writer, 0x1, text.as_bytes(), masked).await
}

/// Write a Pong frame in reply to a Ping.
pub async fn write_pong<W: AsyncWrite + Unpin>(writer: &mut W, payload: &[u8], masked: bool) -> Result<()> {
    write_raw_frame(writer, 0xA, payload, masked).await
}

/// Write a Close frame.
pub async fn write_close<W: AsyncWrite + Unpin>(writer: &mut W, masked: bool) -> Result<()> {
    write_raw_frame(writer, 0x8, &[], masked).await
}

async fn read_raw_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<(bool, u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    if let Err(e) = reader.read_exact(&mut h).await {
        if e.kind() == ErrorKind::UnexpectedEof {
            return Ok((true, 0x8, Vec::new()));
        }
        return Err(e);
    }
    let fin = (h[0] & 0x80) != 0;
    let opcode = h[0] & 0x0F;
    let masked = (h[1] & 0x80) != 0;
    let len = read_payload_len(reader, h[1] & 0x7F).await?;
    if len > MAX_WS_FRAME {
        return Err(io_err(format!("WebSocket frame exceeds {MAX_WS_FRAME} bytes")));
    }
    let mask = if masked {
        let mut m = [0u8; 4];
        reader.read_exact(&mut m).await?;
        Some(m)
    } else {
        None
    };
    let mut data = vec![0u8; len];
    reader.read_exact(&mut data).await?;
    if let Some(m) = mask {
        for (i, b) in data.iter_mut().enumerate() {
            *b ^= m[i & 3];
        }
    }
    Ok((fin, opcode, data))
}

async fn read_payload_len<R: AsyncRead + Unpin>(reader: &mut R, len7: u8) -> Result<usize> {
    match len7 {
        0..=125 => Ok(usize::from(len7)),
        126 => {
            let mut b = [0u8; 2];
            reader.read_exact(&mut b).await?;
            Ok(usize::from(u16::from_be_bytes(b)))
        }
        _ => {
            let mut b = [0u8; 8];
            reader.read_exact(&mut b).await?;
            usize::try_from(u64::from_be_bytes(b)).map_err(|_| io_err("frame length overflow"))
        }
    }
}

async fn write_raw_frame<W: AsyncWrite + Unpin>(writer: &mut W, opcode: u8, data: &[u8], masked: bool) -> Result<()> {
    let mut frame = Vec::with_capacity(14 + data.len());
    frame.push(0x80 | opcode);
    let mask_bit = if masked { 0x80u8 } else { 0 };
    if data.len() < 126 {
        frame.push(mask_bit | (data.len() as u8));
    } else if data.len() <= u16::MAX as usize {
        frame.push(mask_bit | 126);
        frame.extend_from_slice(&(data.len() as u16).to_be_bytes());
    } else {
        frame.push(mask_bit | 127);
        frame.extend_from_slice(&(data.len() as u64).to_be_bytes());
    }
    if masked {
        let mask: [u8; 4] = next_bytes();
        frame.extend_from_slice(&mask);
        frame.extend(data.iter().enumerate().map(|(i, b)| b ^ mask[i & 3]));
    } else {
        frame.extend_from_slice(data);
    }
    writer.write_all(&frame).await?;
    writer.flush().await
}

/// Pure-Rust SHA-1 (used strictly for the RFC 6455 `Sec-WebSocket-Accept` handshake).
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut h = [0x67452301u32, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    for chunk in msg.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[4 * i], chunk[4 * i + 1], chunk[4 * i + 2], chunk[4 * i + 3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h = [
            h[0].wrapping_add(a),
            h[1].wrapping_add(b),
            h[2].wrapping_add(c),
            h[3].wrapping_add(d),
            h[4].wrapping_add(e),
        ];
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc_6455_accept_key_matches_spec_vector() {
        assert_eq!(accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[tokio::test]
    async fn client_and_server_handshake_and_round_trip_frames() {
        let (mut client, mut server) = tokio::io::duplex(256 * 1024);
        let srv = tokio::spawn(async move {
            let hdrs = read_http_headers(&mut server).await.unwrap();
            let key = hdrs
                .lines()
                .find_map(|l| l.strip_prefix("Sec-WebSocket-Key:").or_else(|| l.strip_prefix("sec-websocket-key:")))
                .unwrap()
                .trim()
                .to_string();
            send_server_handshake(&mut server, &key).await.unwrap();
            let msg = read_msg(&mut server).await.unwrap();
            assert_eq!(msg, WsMsg::Text("hello cdp".into()));
            let large = "x".repeat(70_000);
            write_text(&mut server, &large, false).await.unwrap();
            write_close(&mut server, false).await.unwrap();
        });

        client_handshake(&mut client, "127.0.0.1:9222", "/devtools/browser/test").await.unwrap();
        write_text(&mut client, "hello cdp", true).await.unwrap();
        let got = read_msg(&mut client).await.unwrap();
        assert_eq!(got, WsMsg::Text("x".repeat(70_000)));
        assert_eq!(read_msg(&mut client).await.unwrap(), WsMsg::Close);
        srv.await.unwrap();
    }

    #[tokio::test]
    async fn persistent_tcp_nodelay_websocket_round_trips_100_frames_fast() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = sock.set_nodelay(true);
            let hdrs = read_http_headers(&mut sock).await.unwrap();
            let key = hdrs
                .lines()
                .find_map(|l| l.strip_prefix("Sec-WebSocket-Key:").or_else(|| l.strip_prefix("sec-websocket-key:")))
                .unwrap()
                .trim()
                .to_string();
            send_server_handshake(&mut sock, &key).await.unwrap();
            while let Ok(WsMsg::Text(t)) = read_msg(&mut sock).await {
                write_text(&mut sock, &t, false).await.unwrap();
            }
        });

        let mut sock = tokio::net::TcpStream::connect(addr).await.unwrap();
        let _ = sock.set_nodelay(true);
        client_handshake(&mut sock, &addr.to_string(), "/devtools/browser/bench").await.unwrap();
        let start = std::time::Instant::now();
        for i in 0..100 {
            let msg = format!(r#"{{"id":{i},"method":"Runtime.evaluate"}}"#);
            write_text(&mut sock, &msg, true).await.unwrap();
            assert_eq!(read_msg(&mut sock).await.unwrap(), WsMsg::Text(msg));
        }
        let elapsed = start.elapsed();
        assert!(elapsed.as_millis() < 500, "100 loopback WS round-trips took {elapsed:?} (Nagle stall?)");
        let _ = write_close(&mut sock, true).await;
        srv.await.unwrap();
    }
}
