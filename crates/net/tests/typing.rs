//! Typing through a connection while its path changes: numbers written
//! one after another on its stream, and read at the other end, each
//! checked to come once and in order.

use crate::relay_support::WAIT;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use yori_net::quic::{RecvStream, SendStream};

pub struct Typing {
    written: Arc<AtomicU32>,
    read: Arc<AtomicU32>,
    writing: tokio::task::JoinHandle<()>,
    reading: tokio::task::JoinHandle<()>,
}

impl Typing {
    /// Write numbers on `send` every few milliseconds, and read them on
    /// `recv`.
    pub fn start(mut send: SendStream, mut recv: RecvStream) -> Typing {
        let (written, read) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)));
        let writing = tokio::spawn({
            let written = written.clone();
            async move {
                loop {
                    let next = written.load(Ordering::Relaxed);
                    send.write_all(&next.to_be_bytes()).await.unwrap();
                    written.store(next + 1, Ordering::Relaxed);
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
            }
        });
        let reading = tokio::spawn({
            let read = read.clone();
            async move {
                let mut number = [0u8; 4];
                loop {
                    recv.read_exact(&mut number).await.unwrap();
                    let expected = read.load(Ordering::Relaxed);
                    assert_eq!(u32::from_be_bytes(number), expected, "a number lost, or come twice");
                    read.store(expected + 1, Ordering::Relaxed);
                }
            }
        });
        Typing { written, read, writing, reading }
    }

    /// How many numbers have been written so far.
    pub fn written(&self) -> u32 {
        self.written.load(Ordering::Relaxed)
    }

    /// Once more than `numbers` have been read, each once and in order.
    pub async fn reads_past(&self, numbers: u32) {
        let deadline = tokio::time::Instant::now() + WAIT;
        while self.read.load(Ordering::Relaxed) <= numbers {
            assert!(!self.reading.is_finished(), "the reader stopped");
            let read = self.read.load(Ordering::Relaxed);
            assert!(tokio::time::Instant::now() < deadline, "only {read} of {numbers} numbers came");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl Drop for Typing {
    fn drop(&mut self) {
        self.writing.abort();
        self.reading.abort();
    }
}
