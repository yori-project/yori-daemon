//! A folder of releases served over HTTP on loopback, laid out as the
//! releases' host lays them out, for a run's release hosts (the stand-in
//! [`crate::ReleaseHost`] and the run's own [`crate::RunReleaseHost`]). A
//! machine's `YORI_RELEASES` names the host with the machine's name after
//! it, so every request is `GET /<machine>/<file>` and who asked for what is
//! recorded.

use anyhow::{Context as _, Result, bail};
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// The most of a request's head read.
const MAX_HEAD: usize = 8 << 10;

/// How long one answer may take: a release's build is tens of megabytes,
/// read and written on loopback.
const ANSWER_TIME: std::time::Duration = std::time::Duration::from_secs(60);

/// One request: the machine it was from, and the file it asked for.
pub(crate) struct Asked {
    pub machine: String,
    pub file: String,
}

/// A folder served on loopback until this is dropped.
pub(crate) struct Serving {
    at: SocketAddr,
    asked: Arc<Mutex<Vec<Asked>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Serving {
    /// Serve `root` at a port on 127.0.0.1 the OS picks.
    pub(crate) async fn start(root: PathBuf) -> Result<Serving> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let at = listener.local_addr()?;
        let asked = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(serve(listener, root, asked.clone()));
        Ok(Serving { at, asked, task })
    }

    /// What a `yori` of `machine` is given as `YORI_RELEASES`.
    pub(crate) fn releases_for(&self, machine: &str) -> String {
        format!("http://{}/{machine}", self.at)
    }

    /// How many times `machine` has asked for `file`.
    pub(crate) fn asks_of(&self, machine: &str, file: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|a| a.machine == machine && a.file == file).count()
    }

    /// Every file `machine` has asked for, in order.
    pub(crate) fn asked_by(&self, machine: &str) -> Vec<String> {
        let all = self.asked.lock().unwrap();
        all.iter().filter(|a| a.machine == machine).map(|a| a.file.clone()).collect()
    }
}

/// Answer each request, one at a time, until the host is dropped.
async fn serve(listener: tokio::net::TcpListener, root: PathBuf, asked: Arc<Mutex<Vec<Asked>>>) {
    while let Ok((stream, _)) = listener.accept().await {
        // One that never asks, or never reads its answer, is given up on.
        let _ = tokio::time::timeout(ANSWER_TIME, answer(stream, &root, &asked)).await;
    }
}

/// Read one `GET /<machine>/<file>` and answer it with `root/<file>`, or
/// that there is none; either way it is recorded.
async fn answer(mut stream: tokio::net::TcpStream, root: &Path, asked: &Mutex<Vec<Asked>>) -> Result<()> {
    let head = request_head(&mut stream).await?;
    let path = head.split_whitespace().nth(1).context("a request with no path")?;
    let (machine, file) = path.trim_start_matches('/').split_once('/').context("a path with no machine")?;
    asked.lock().unwrap().push(Asked { machine: machine.to_string(), file: file.to_string() });
    let (status, body) = match published(root, file).await {
        Some(body) => ("200 OK", body),
        None => ("404 Not Found", Vec::new()),
    };
    let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(&body).await?;
    stream.shutdown().await?;
    Ok(())
}

/// A request's head: everything up to its blank line.
async fn request_head(stream: &mut tokio::net::TcpStream) -> Result<String> {
    let mut head = Vec::new();
    let mut piece = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut piece).await?;
        if n == 0 || head.len() > MAX_HEAD {
            bail!("not a request");
        }
        head.extend_from_slice(&piece[..n]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

/// The bytes of `file` as published under `root`, if it is: never a file
/// outside it (a published file may be a link to one in the release cache).
async fn published(root: &Path, file: &str) -> Option<Vec<u8>> {
    if !Path::new(file).components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    tokio::fs::read(root.join(file)).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn get(at: SocketAddr, path: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect(at).await.unwrap();
        stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").as_bytes()).await.unwrap();
        let mut said = String::new();
        stream.read_to_string(&mut said).await.unwrap();
        said
    }

    #[tokio::test]
    async fn release_host_serves_what_is_published_and_records_who_asked() {
        const SUMS: &str = "latest/download/SHA256SUMS";
        const SIGNATURE: &str = "latest/download/SHA256SUMS.minisig";
        let root = std::env::temp_dir().join(format!("yori-release-host-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("latest/download")).unwrap();
        std::fs::write(root.join(SUMS), "the list\n").unwrap();
        let serving = Serving::start(root.clone()).await.unwrap();
        let at = serving.at;
        assert_eq!(serving.releases_for("studio"), format!("http://{at}/studio"));

        let said = get(at, &format!("/studio/{SUMS}")).await;
        assert!(said.starts_with("HTTP/1.1 200 OK\r\n") && said.ends_with("\r\n\r\nthe list\n"), "{said:?}");
        // Nothing published there, and nothing outside what is published.
        for missing in [format!("/studio/{SIGNATURE}"), "/build/../../etc/hostname".to_string()] {
            let said = get(at, &missing).await;
            assert!(said.starts_with("HTTP/1.1 404 Not Found\r\n"), "{missing}: {said:?}");
        }
        assert_eq!(serving.asked_by("studio"), [SUMS, SIGNATURE]);
        assert_eq!(serving.asked_by("build"), ["../../etc/hostname"]);
        assert_eq!(serving.asks_of("studio", SUMS), 1);
        drop(serving);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
