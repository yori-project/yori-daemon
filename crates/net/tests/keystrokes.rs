//! Keystrokes and their echoes over a connection, timed: what typing
//! feels like across it. One end types a few bytes every
//! [`KEYSTROKE_EVERY`] on its stream; the other sends each straight back
//! ([`echo`]); each echo's round trip is kept.

use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::time::Instant;
use yori_net::quic::{RecvStream, SendStream};

/// How often a key is typed: a fast typist's pace.
pub const KEYSTROKE_EVERY: Duration = Duration::from_millis(20);

/// A keystroke as it goes: its number.
const KEYSTROKE: usize = 8;

/// Typing on a connection, and the round trips of the echoes so far.
pub struct Keystrokes {
    echoes: Arc<Mutex<Vec<Duration>>>,
    typing: tokio::task::JoinHandle<()>,
    reading: tokio::task::JoinHandle<()>,
}

impl Keystrokes {
    /// Type on `send` from now on, reading each echo on `recv`.
    pub fn start(mut send: SendStream, mut recv: RecvStream) -> Keystrokes {
        let sent: Arc<Mutex<Vec<Instant>>> = Arc::default();
        let echoes: Arc<Mutex<Vec<Duration>>> = Arc::default();
        let typing = tokio::spawn({
            let sent = sent.clone();
            async move {
                let mut every = tokio::time::interval(KEYSTROKE_EVERY);
                every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    every.tick().await;
                    let number = {
                        let mut sent = sent.lock().unwrap();
                        sent.push(Instant::now());
                        sent.len() as u64 - 1
                    };
                    send.write_all(&number.to_be_bytes()).await.unwrap();
                }
            }
        });
        let reading = tokio::spawn({
            let echoes = echoes.clone();
            async move {
                let mut keystroke = [0u8; KEYSTROKE];
                loop {
                    recv.read_exact(&mut keystroke).await.unwrap();
                    let number = u64::from_be_bytes(keystroke) as usize;
                    let typed = sent.lock().unwrap()[number];
                    echoes.lock().unwrap().push(typed.elapsed());
                }
            }
        });
        Keystrokes { echoes, typing, reading }
    }

    /// The round trips of the echoes that came since this was last asked.
    pub fn echoes(&self) -> Vec<Duration> {
        assert!(!self.reading.is_finished(), "the echoes stopped");
        std::mem::take(&mut *self.echoes.lock().unwrap())
    }
}

impl Drop for Keystrokes {
    fn drop(&mut self) {
        self.typing.abort();
        self.reading.abort();
    }
}

/// Send every keystroke read on `recv` straight back on `send`, for as
/// long as the task is kept.
pub fn echo(mut send: SendStream, mut recv: RecvStream) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut keystroke = [0u8; KEYSTROKE];
        while recv.read_exact(&mut keystroke).await.is_ok() {
            if send.write_all(&keystroke).await.is_err() {
                return;
            }
        }
    })
}

/// The `percent`th percentile of `samples` (nearest rank).
pub fn percentile(samples: &[Duration], percent: usize) -> Duration {
    assert!(!samples.is_empty(), "no samples");
    let mut sorted = samples.to_vec();
    sorted.sort();
    let rank = (sorted.len() * percent).div_ceil(100).max(1);
    sorted[rank - 1]
}
