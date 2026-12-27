//! Per-terminal peer verification on Linux mic sockets (M10i Q3, Blocker 2):
//! checks `SO_PEERCRED` and `/proc/<pid>/environ` for the expected
//! `YORI_TERMINAL_TOKEN` hash so a process in another terminal cannot simply
//! point `PULSE_SERVER` at this terminal's socket.

#[cfg(target_os = "linux")]
use crate::holder::sweep::TOKEN_VAR;
use crate::holder::sweep::TokenHash;

/// Verify that the peer connected on `stream` belongs to the terminal whose
/// `YORI_TERMINAL_TOKEN` hashes to `expected`.
#[cfg(target_os = "linux")]
pub fn verify_peer(stream: &tokio::net::UnixStream, expected: &TokenHash) -> Result<(), String> {
    let cred = stream.peer_cred().map_err(|e| format!("reading peer credentials: {e}"))?;
    let my_uid = unsafe { libc::geteuid() };
    if cred.uid() != my_uid {
        return Err(format!("peer uid {} does not match owner uid {my_uid}", cred.uid()));
    }
    let Some(pid) = cred.pid() else {
        return Err("peer did not report a pid".into());
    };
    verify_pid_token(pid, expected)
}

#[cfg(not(target_os = "linux"))]
pub fn verify_peer(_stream: &tokio::net::UnixStream, _expected: &TokenHash) -> Result<(), String> {
    Ok(())
}

/// Cap `/proc/<pid>/environ` read to 1 MiB (matching `holder::sweep`).
#[cfg(target_os = "linux")]
const MAX_ENVIRON_BYTES: u64 = 1 << 20;

/// Check `/proc/<pid>/environ` for `YORI_TERMINAL_TOKEN=<tok>` whose SHA-256
/// matches `expected`.
#[cfg(target_os = "linux")]
pub(crate) fn verify_pid_token(pid: i32, expected: &TokenHash) -> Result<(), String> {
    use std::io::Read as _;
    let path = format!("/proc/{pid}/environ");
    let file = std::fs::File::open(&path).map_err(|e| format!("reading {path}: {e}"))?;
    let mut raw = Vec::new();
    file.take(MAX_ENVIRON_BYTES).read_to_end(&mut raw).map_err(|e| format!("reading {path}: {e}"))?;
    let prefix = format!("{TOKEN_VAR}=");
    let prefix_bytes = prefix.as_bytes();
    for entry in raw.split(|&b| b == 0) {
        if let Some(val) = entry.strip_prefix(prefix_bytes)
            && let Ok(token) = std::str::from_utf8(val)
        {
            if TokenHash::of(token) == *expected {
                return Ok(());
            }
            return Err("connecting process belongs to a different terminal".into());
        }
    }
    Err("connecting process has no YORI_TERMINAL_TOKEN".into())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn rejects_process_without_matching_token() {
        let my_pid = std::process::id() as i32;
        let bogus = TokenHash([0x11; 32]);
        assert!(verify_pid_token(my_pid, &bogus).is_err());
    }
}
