//! A bulk flow over a connection, as a forward downloading as fast as the
//! path allows: one end writes a fixed amount as fast as its connection
//! takes it, the other reads it and counts.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::quic::{RecvStream, SendStream};

/// What one write carries.
const CHUNK: usize = 64 << 10;

/// A bulk flow under way. Dropping it stops it.
pub struct Bulk {
    received: Arc<AtomicU64>,
    writing: tokio::task::JoinHandle<()>,
    reading: Option<tokio::task::JoinHandle<()>>,
}

impl Bulk {
    /// Write `bytes` on `send` as fast as it takes them. The other end's
    /// stream comes with the first of them ([`Bulk::counting`]).
    pub fn start(mut send: SendStream, bytes: u64) -> Bulk {
        let writing = tokio::spawn(async move {
            let chunk = vec![0x5a; CHUNK];
            let mut left = bytes;
            while left > 0 {
                let now = left.min(CHUNK as u64) as usize;
                if send.write_all(&chunk[..now]).await.is_err() {
                    return;
                }
                left -= now as u64;
            }
            let _ = send.shutdown().await;
        });
        Bulk { received: Arc::new(AtomicU64::new(0)), writing, reading: None }
    }

    /// Count what arrives on `recv`, the other end's stream.
    pub fn counting(&mut self, mut recv: RecvStream) {
        self.reading = Some(tokio::spawn({
            let received = self.received.clone();
            async move {
                let mut buf = vec![0u8; CHUNK];
                while let Ok(read) = recv.read(&mut buf).await
                    && read > 0
                {
                    received.fetch_add(read as u64, Ordering::Relaxed);
                }
            }
        }));
    }

    /// How many bytes have arrived so far.
    pub fn received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }
}

impl Drop for Bulk {
    fn drop(&mut self) {
        self.writing.abort();
        if let Some(reading) = &self.reading {
            reading.abort();
        }
    }
}
