//! A web server on a machine's loopback, as a program a person's agent
//! starts there: every machine of a run is on this host, whose loopback
//! is each machine's, so the harness serves it itself. It answers every
//! request with a page naming its machine and address, and can be stopped
//! and started again at the same port, as a server restarting is.

use anyhow::{Context as _, Result};
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// The most of a request the server reads before it answers.
const MAX_REQUEST: usize = 4096;

/// A web server on a machine's loopback, serving until stopped or dropped.
pub struct WebServer {
    machine: String,
    at: SocketAddr,
    serving: Mutex<Option<JoinHandle<()>>>,
}

impl WebServer {
    /// Serve at `ip` (a loopback address) on a port the system picks,
    /// standing for a server on `machine`.
    pub(crate) async fn start(machine: &str, ip: IpAddr) -> Result<WebServer> {
        let listener = TcpListener::bind(SocketAddr::new(ip, 0)).await.with_context(|| format!("serving at {ip}"))?;
        let at = listener.local_addr()?;
        let server = WebServer { machine: machine.into(), at, serving: Mutex::new(None) };
        server.serve(listener);
        Ok(server)
    }

    /// Its port on the machine.
    pub fn port(&self) -> u16 {
        self.at.port()
    }

    /// The page it answers every request with.
    pub fn page(&self) -> String {
        format!("hello from {} at {}", self.machine, self.at.ip())
    }

    /// It stops: nothing listens at its port any more.
    pub(crate) fn stop(&self) {
        if let Some(serving) = self.serving.lock().unwrap().take() {
            serving.abort();
        }
    }

    /// It starts again at the same address and port.
    pub(crate) async fn start_again(&self) -> Result<()> {
        let listener = TcpListener::bind(self.at).await.with_context(|| format!("serving at {} again", self.at))?;
        self.serve(listener);
        Ok(())
    }

    fn serve(&self, listener: TcpListener) {
        let page = self.page();
        let serving = tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                tokio::spawn(answer(tcp, page.clone()));
            }
        });
        *self.serving.lock().unwrap() = Some(serving);
    }
}

impl Drop for WebServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Read a request to its blank line, or its end, and answer it with `page`.
async fn answer(mut tcp: TcpStream, page: String) {
    let mut request = Vec::new();
    let mut buffer = [0; 512];
    while !request.windows(4).any(|w| w == b"\r\n\r\n") && request.len() < MAX_REQUEST {
        match tcp.read(&mut buffer).await {
            Ok(0) | Err(_) => break,
            Ok(n) => request.extend_from_slice(&buffer[..n]),
        }
    }
    let answer = format!("HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{page}", page.len());
    let _ = tcp.write_all(answer.as_bytes()).await;
    let _ = tcp.shutdown().await;
}
