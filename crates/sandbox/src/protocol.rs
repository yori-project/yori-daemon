//! Host-only Unix control socket protocol (`vm.sock`) between `yori-sandbox`
//! and the detached `yori-vm` supervisor binary.

use crate::config::NetworkMode;
use crate::provider::{CloneOutcome, SandboxEndpoint, SandboxError};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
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
}

impl ControlResponse {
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

/// Read one single-line JSON response from a connected `vm.sock` stream.
#[cfg(unix)]
pub fn read_response(
    stream: std::os::unix::net::UnixStream,
    read_timeout: Duration,
) -> Result<ControlResponse, SandboxError> {
    let _ = stream.set_read_timeout(Some(read_timeout));
    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    let n =
        reader.read_line(&mut reply).map_err(|e| SandboxError::HelperFailed(format!("read control socket: {e}")))?;
    if n == 0 {
        return Err(SandboxError::HelperFailed("yori-vm closed control socket without reply".into()));
    }
    serde_json::from_str(&reply).map_err(|e| SandboxError::HelperFailed(format!("invalid yori-vm reply: {e}")))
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
