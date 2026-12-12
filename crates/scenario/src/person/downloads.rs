//! A person's browser downloading a file through a forward (S-143): it
//! goes on while the story does something else, and what it carried
//! meanwhile is judged.

use crate::person::{Forward, Person};
use crate::wait::CHECK_TIMEOUT;
use crate::{Machine, WebServer};
use anyhow::{Context as _, Result};
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

/// What the browser reads at once.
const CHUNK: usize = 64 << 10;

/// A download going on through a forward, ended when dropped.
pub struct Downloading {
    received: Arc<AtomicU64>,
    task: tokio::task::AbortHandle,
}

/// What a download had carried by a moment ([`Downloading::mark`]).
#[derive(Clone, Copy)]
pub struct Carried {
    at: Instant,
    bytes: u64,
}

impl Downloading {
    /// What it has carried by now.
    pub fn mark(&self) -> Carried {
        Carried { at: Instant::now(), bytes: self.received.load(Ordering::Relaxed) }
    }
}

impl Drop for Downloading {
    fn drop(&mut self) {
        self.task.abort();
    }
}

// Steps.
impl Person {
    /// Their agent starts a web server on `machine`, listening at `ip` on
    /// its loopback alone, that serves a file of `bytes` to download.
    pub async fn starts_a_download_server(&self, machine: &Machine, ip: IpAddr, bytes: u64) -> Result<WebServer> {
        let what = format!("has their agent start a server of a {} MB file on {} at {ip}", bytes >> 20, machine.name());
        self.step(what, WebServer::start_a_download(machine.name(), ip, bytes)).await
    }

    /// Their browser starts downloading the file at `forward` here: its
    /// first bytes come, and it goes on, until the download is dropped.
    pub async fn starts_downloading_through(&self, forward: &Forward) -> Result<Downloading> {
        let what = format!("starts downloading a file from localhost:{} in their browser", forward.local());
        self.step(what, async {
            let mut tcp = TcpStream::connect(forward.here()).await?;
            tcp.write_all(b"GET /file HTTP/1.0\r\nHost: localhost\r\n\r\n").await?;
            let received = Arc::new(AtomicU64::new(0));
            let task = tokio::spawn(reading(tcp, received.clone())).abort_handle();
            let downloading = Downloading { received, task };
            let started = tokio::time::timeout(CHECK_TIMEOUT, async {
                while downloading.mark().bytes == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            });
            started.await.with_context(|| format!("nothing came within {}", crate::secs(CHECK_TIMEOUT)))?;
            Ok(downloading)
        })
        .await
    }
}

// Expectations.
impl Person {
    /// Since `from`, their download carried at least `least` bits a second:
    /// it went on all the while, at no less than that.
    pub fn sees_it_download_at_least(&self, downloading: &Downloading, from: Carried, least: u64) -> Result<()> {
        let now = downloading.mark();
        let rate = (now.bytes - from.bytes) as f64 * 8.0 / now.at.duration_since(from.at).as_secs_f64();
        let what = format!("sees the download go at {:.1} Mbit/s, at least {:.1}", rate / 1e6, least as f64 / 1e6);
        let result = if rate >= least as f64 { Ok(()) } else { Err(anyhow::anyhow!("it went slower")) };
        self.0.steps.record_now(&self.0.name, what, result)
    }
}

/// Read `tcp` to its end, counting what comes in `received`.
async fn reading(mut tcp: TcpStream, received: Arc<AtomicU64>) {
    let mut buffer = vec![0; CHUNK];
    while let Ok(n @ 1..) = tcp.read(&mut buffer).await {
        received.fetch_add(n as u64, Ordering::Relaxed);
    }
}
