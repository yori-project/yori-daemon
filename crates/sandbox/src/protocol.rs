//! Host-only Unix control socket protocol (`vm.sock`) between `yori-sandbox`
//! and the detached `yori-vm` supervisor binary.

use crate::config::NetworkMode;
use crate::provider::{CloneOutcome, SandboxEndpoint, SandboxError};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;
use std::time::Duration;

/// JSON request sent over `vm.sock` (one newline-delimited JSON line).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum ControlRequest {
    Status,
    Stop,
    CloneProject {
        project_name: String,
        bundle_path: String,
        is_git: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        expected_generation: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        expected_pubkey: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        git_head_ref: Option<String>,
    },
}

/// JSON response returned by `yori-vm` over `vm.sock`.
/// Optional fields preserve backward compatibility with v0.2.x `yori-vm`
/// supervisors adopted during upgrade.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlResponse {
    pub ok: bool,
    #[serde(default)]
    pub protocol_version: Option<u32>,
    #[serde(default)]
    pub guest_protocol: Option<u32>,
    #[serde(default)]
    pub generation: Option<u64>,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub pubkey: Option<String>,
    #[serde(default)]
    pub fingerprint: Option<String>,
    #[serde(default)]
    pub udp_port: Option<u16>,
    #[serde(default)]
    pub network: Option<NetworkMode>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub config_hash: Option<String>,
    #[serde(default)]
    pub guest_path: Option<String>,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub effective_cpus: Option<u32>,
    #[serde(default)]
    pub effective_memory_mib: Option<u64>,
    #[serde(default)]
    pub target_memory_mib: Option<u64>,
    #[serde(default)]
    pub effective_mounts: Option<Vec<crate::config::MountSpec>>,
    #[serde(default)]
    pub effective_rosetta: Option<bool>,
    #[serde(default)]
    pub rosetta_warning: Option<String>,
    #[serde(default)]
    pub network_warning: Option<String>,
}

/// Live supervisor-reported policy and resource telemetry preserved even when
/// the guest daemon is not yet ready or authentication failed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxLivePolicy {
    #[serde(default)]
    pub network: Option<NetworkMode>,
    #[serde(default)]
    pub effective_cpus: Option<u32>,
    #[serde(default)]
    pub effective_memory_mib: Option<u64>,
    #[serde(default)]
    pub target_memory_mib: Option<u64>,
    #[serde(default)]
    pub effective_mounts: Option<Vec<crate::config::MountSpec>>,
    #[serde(default)]
    pub effective_rosetta: Option<bool>,
    #[serde(default)]
    pub rosetta_warning: Option<String>,
    #[serde(default)]
    pub network_warning: Option<String>,
}

impl SandboxLivePolicy {
    pub fn from_endpoint(ep: &SandboxEndpoint) -> Self {
        Self {
            network: ep.network,
            effective_cpus: ep.effective_cpus,
            effective_memory_mib: ep.effective_memory_mib,
            target_memory_mib: ep.target_memory_mib,
            effective_mounts: ep.effective_mounts.clone(),
            effective_rosetta: ep.effective_rosetta,
            rosetta_warning: ep.rosetta_warning.clone(),
            network_warning: ep.network_warning.clone(),
        }
    }
}

impl ControlResponse {
    /// Extract supervisor-reported live policy and resource telemetry even when
    /// the guest daemon is temporarily not ready (`starting` / `stopping` / `error`).
    pub fn live_policy(&self) -> Option<SandboxLivePolicy> {
        if self.network.is_none()
            && self.effective_cpus.is_none()
            && self.effective_memory_mib.is_none()
            && self.target_memory_mib.is_none()
            && self.effective_mounts.is_none()
            && self.effective_rosetta.is_none()
            && self.rosetta_warning.is_none()
            && self.network_warning.is_none()
        {
            return None;
        }
        Some(SandboxLivePolicy {
            network: self.network,
            effective_cpus: self.effective_cpus,
            effective_memory_mib: self.effective_memory_mib,
            target_memory_mib: self.target_memory_mib,
            effective_mounts: self.effective_mounts.clone(),
            effective_rosetta: self.effective_rosetta,
            rosetta_warning: self.rosetta_warning.clone(),
            network_warning: self.network_warning.clone(),
        })
    }

    /// Extract a [`SandboxEndpoint`] if the VM is ready and reported its key,
    /// normalizing valid Ed25519 keys to their canonical string form.
    pub fn endpoint(&self) -> Option<SandboxEndpoint> {
        let raw_key = self.pubkey.clone()?;
        let public_key = crate::identity::parse_public_key(&raw_key).map(|k| k.to_string()).unwrap_or(raw_key);
        Some(SandboxEndpoint {
            public_key,
            fingerprint: self.fingerprint.clone()?,
            udp_addr: format!("127.0.0.1:{}", self.udp_port?),
            network: self.network,
            pid: self.pid.unwrap_or(0),
            effective_cpus: self.effective_cpus,
            effective_memory_mib: self.effective_memory_mib,
            target_memory_mib: self.target_memory_mib,
            effective_mounts: self.effective_mounts.clone(),
            effective_rosetta: self.effective_rosetta,
            rosetta_warning: self.rosetta_warning.clone(),
            network_warning: self.network_warning.clone(),
        })
    }

    /// Extract a [`CloneOutcome`] on a successful clone response.
    pub fn clone_outcome(&self) -> Option<CloneOutcome> {
        Some(CloneOutcome {
            guest_path: self.guest_path.clone()?,
            method: self.method.clone().unwrap_or_else(|| "git".into()),
        })
    }
}

/// Connect to `vm.sock` and write one JSON request line without waiting for its reply.
#[cfg(unix)]
pub fn write_request(
    socket_path: &Path,
    request: &ControlRequest,
    write_timeout: Duration,
) -> Result<std::os::unix::net::UnixStream, SandboxError> {
    use std::os::unix::net::UnixStream;

    let mut stream = UnixStream::connect(socket_path)
        .map_err(|e| SandboxError::NotRunning(format!("connect {}: {e}", socket_path.display())))?;
    let _ = stream.set_write_timeout(Some(write_timeout));

    let mut line = serde_json::to_string(request)
        .map_err(|e| SandboxError::HelperFailed(format!("encode control request: {e}")))?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| SandboxError::HelperFailed(format!("write control socket: {e}")))?;
    Ok(stream)
}

/// Maximum size of a single JSON control line accepted from `yori-vm` (64 KiB).
pub const MAX_CONTROL_RESPONSE_BYTES: usize = 64 * 1024;

/// Read one single-line JSON response from a connected `vm.sock` stream,
/// bounded by [`MAX_CONTROL_RESPONSE_BYTES`] and an absolute `read_timeout` deadline.
#[cfg(unix)]
pub fn read_response(
    mut stream: std::os::unix::net::UnixStream,
    read_timeout: Duration,
) -> Result<ControlResponse, SandboxError> {
    let buf = read_bounded_control_line(&mut stream, read_timeout)?;
    if buf.is_empty() {
        return Err(SandboxError::HelperFailed("yori-vm closed control socket without reply".into()));
    }
    let reply = std::str::from_utf8(&buf)
        .map_err(|e| SandboxError::HelperFailed(format!("invalid UTF-8 in yori-vm reply: {e}")))?;
    serde_json::from_str(reply).map_err(|e| SandboxError::HelperFailed(format!("invalid yori-vm reply: {e}")))
}

#[cfg(unix)]
fn read_bounded_control_line(
    stream: &mut std::os::unix::net::UnixStream,
    read_timeout: Duration,
) -> Result<Vec<u8>, SandboxError> {
    use std::io::Read as _;
    let deadline = std::time::Instant::now() + read_timeout;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        if rem.is_zero() {
            return Err(SandboxError::HelperFailed("timed out waiting for yori-vm control reply".into()));
        }
        let _ = stream.set_read_timeout(Some(rem));
        let n = match stream.read(&mut chunk) {
            Ok(0) => return Ok(buf),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(SandboxError::HelperFailed(format!("read control socket: {e}"))),
        };
        if append_bounded_line_chunk(&mut buf, &chunk[..n])? {
            return Ok(buf);
        }
    }
}

#[cfg(unix)]
fn append_bounded_line_chunk(buf: &mut Vec<u8>, slice: &[u8]) -> Result<bool, SandboxError> {
    let (take, done) = match slice.iter().position(|&b| b == b'\n') {
        Some(nl) => (&slice[..=nl], true),
        None => (slice, false),
    };
    if buf.len() + take.len() > MAX_CONTROL_RESPONSE_BYTES {
        return Err(SandboxError::HelperFailed("yori-vm control reply exceeded 64 KiB limit".into()));
    }
    buf.extend_from_slice(take);
    Ok(done)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn read_response_enforces_64kib_limit_and_absolute_deadline() {
        // 1. Oversized unterminated response is rejected without unbounded buffering.
        let (client, mut server) = UnixStream::pair().unwrap();
        let writer = std::thread::spawn(move || {
            let chunk = vec![b'a'; 8192];
            for _ in 0..16 {
                if server.write_all(&chunk).is_err() {
                    break;
                }
            }
        });
        let err = read_response(client, Duration::from_secs(2)).expect_err("oversized control reply must fail");
        assert!(err.to_string().contains("64 KiB"), "unexpected error: {err}");
        let _ = writer.join();

        // 2. Slow trickle without newline times out at the absolute deadline rather than resetting per read.
        let (client2, mut server2) = UnixStream::pair().unwrap();
        let trickle = std::thread::spawn(move || {
            for _ in 0..15 {
                if server2.write_all(b"{").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(35));
            }
        });
        let started = std::time::Instant::now();
        let err2 = read_response(client2, Duration::from_millis(120)).expect_err("slow trickle must time out");
        assert!(started.elapsed() < Duration::from_millis(400), "deadline not enforced: {:?}", started.elapsed());
        assert!(
            err2.to_string().contains("timed out")
                || err2.to_string().contains("WouldBlock")
                || err2.to_string().contains("Resource temporarily unavailable"),
            "unexpected timeout error: {err2}"
        );
        let _ = trickle.join();
    }
}

/// Send one request to `vm.sock`, running `before_transfer` around only the
/// request write so locks held by `before_transfer` are released before waiting
/// for a long-running reply.
#[cfg(unix)]
pub fn send_request_serialized(
    socket_path: &Path,
    request: &ControlRequest,
    timeouts: (Duration, Duration),
    before_transfer: &crate::provider::CloneTransferCheck,
) -> Result<ControlResponse, SandboxError> {
    let mut stream = None;
    before_transfer(&mut || {
        stream = Some(write_request(socket_path, request, timeouts.0)?);
        Ok(())
    })?;
    read_response(stream.expect("handoff wrote request"), timeouts.1)
}

#[cfg(not(unix))]
pub fn send_request_serialized(
    _socket_path: &Path,
    _request: &ControlRequest,
    _timeouts: (Duration, Duration),
    _before_transfer: &crate::provider::CloneTransferCheck,
) -> Result<ControlResponse, SandboxError> {
    Err(SandboxError::UnsupportedPlatform("Unix control socket unavailable on this OS".into()))
}

/// Send one request to `vm.sock` and decode its single-line JSON answer.
#[cfg(unix)]
pub fn send_request(
    socket_path: &Path,
    request: &ControlRequest,
    timeout: Duration,
) -> Result<ControlResponse, SandboxError> {
    read_response(write_request(socket_path, request, timeout)?, timeout)
}

#[cfg(not(unix))]
pub fn send_request(
    _socket_path: &Path,
    _request: &ControlRequest,
    _timeout: Duration,
) -> Result<ControlResponse, SandboxError> {
    Err(SandboxError::UnsupportedPlatform("Unix control socket unavailable on this OS".into()))
}
