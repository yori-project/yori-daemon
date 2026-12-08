//! Downloads, with the system's curl, else wget. The tool writes to its
//! standard output and the bytes are counted here as they are read, so the cap
//! holds for any response and any version of either tool.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use crate::sha256::Sha256Stream;

/// The most any download may bring: Ghostty's archive is about 40 MB and a
/// Zig tarball about 50.
pub const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;

/// Whether cargo was told not to use the network. Cargo doesn't pass its
/// `--offline` flag to build scripts; this variable it does.
pub fn offline() -> bool {
    std::env::var("CARGO_NET_OFFLINE").is_ok_and(|v| v == "true")
}

/// Download `url` into the file `to`, returning its SHA-256. A failed
/// download leaves no file.
pub fn download_file(url: &str, to: &Path) -> Result<String, String> {
    let mut file = File::create(to).map_err(|e| format!("creating {}: {e}", to.display()))?;
    let fetched = fetch(url, &mut file);
    if fetched.is_err() {
        let _ = std::fs::remove_file(to);
    }
    fetched
}

/// Download `url` into memory.
pub fn download_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    fetch(url, &mut bytes)?;
    Ok(bytes)
}

fn fetch(url: &str, sink: &mut dyn Write) -> Result<String, String> {
    let mut child = spawn_tool(url)?;
    let copied = copy_capped(&mut child, sink, url);
    if copied.is_err() {
        let _ = child.kill();
    }
    let out = child.wait_with_output().map_err(|e| format!("downloading {url}: {e}"))?;
    let sha256 = copied?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("downloading {url} failed ({}): {}", out.status, said.trim()));
    }
    Ok(sha256)
}

/// curl, else wget, writing `url`'s body to its standard output. curl gives
/// up below 10 KB/s for a minute, wget after a minute without data.
fn spawn_tool(url: &str) -> Result<Child, String> {
    let mut curl = Command::new("curl");
    curl.args(["--fail", "--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https"]);
    curl.args(["--tlsv1.2", "--connect-timeout", "30", "--speed-limit", "10240", "--speed-time", "60", url]);
    match spawn_piped(&mut curl) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        started => return started.map_err(|e| format!("running curl: {e}")),
    }
    let mut wget = Command::new("wget");
    wget.args(["--quiet", "--https-only", "--timeout=60", "--output-document=-", url]);
    spawn_piped(&mut wget).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!(
            "downloading {url} needs curl or wget, and neither is installed: set YORI_VT_GHOSTTY and YORI_ZIG instead"
        ),
        _ => format!("running wget: {e}"),
    })
}

fn spawn_piped(command: &mut Command) -> std::io::Result<Child> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
}

/// Copy the tool's output into `sink`, hashing it, and fail past
/// [`MAX_DOWNLOAD`].
fn copy_capped(child: &mut Child, sink: &mut dyn Write, url: &str) -> Result<String, String> {
    let stdout = child.stdout.as_mut().expect("the tool's output is piped");
    let mut hash = Sha256Stream::default();
    let mut total: u64 = 0;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = stdout.read(&mut buffer).map_err(|e| format!("downloading {url}: {e}"))?;
        if read == 0 {
            return Ok(hash.finish());
        }
        total += read as u64;
        if total > MAX_DOWNLOAD {
            return Err(format!("downloading {url}: it is larger than {MAX_DOWNLOAD} bytes, so it was stopped"));
        }
        hash.update(&buffer[..read]);
        sink.write_all(&buffer[..read]).map_err(|e| format!("writing {url}'s download: {e}"))?;
    }
}
