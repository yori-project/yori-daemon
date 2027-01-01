//! Typed sandbox configuration (`sandbox.toml`), validation, and paths.

pub use crate::mounts::validate_clone_source;
use crate::mounts::{derive_safe_name, unique_guest_name, validate_mount};
pub use crate::paths::SandboxPaths;
pub(crate) use crate::paths::{RegularReadError, atomic_write_private, read_regular_text_bounded, sync_dir};
use crate::provider::SandboxError;
use crate::resources::ResourceMode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const MAX_CONFIG_BYTES: u64 = 64 * 1024;

/// Config file name inside `YORI_HOME/sandbox/` (and legacy `YORI_CONFIG_HOME`).
pub const SANDBOX_CONFIG_FILE: &str = "config.toml";
/// Legacy v0.2.x config file name inside `YORI_CONFIG_HOME`.
pub const LEGACY_SANDBOX_CONFIG_FILE: &str = "sandbox.toml";
/// Default display name for the local sandbox machine.
pub const DEFAULT_SANDBOX_NAME: &str = "Mac Sandbox";
/// Default vCPU count for the local sandbox VM.
pub const DEFAULT_CPUS: u32 = 4;
/// Default memory size in MiB for the local sandbox VM.
pub const DEFAULT_MEMORY_MIB: u64 = 4096;
/// Default sparse disk ceiling in GiB for the local sandbox VM.
pub const DEFAULT_DISK_GIB: u64 = 32;
/// Hard bounds for VM resources.
pub const MIN_CPUS: u32 = 1;
pub const MAX_CPUS: u32 = 32;
pub const MIN_MEMORY_MIB: u64 = 1024;
pub const MAX_MEMORY_MIB: u64 = 65536;
pub const MIN_DISK_GIB: u64 = 8;
pub const MAX_DISK_GIB: u64 = 256;
/// Maximum number of host project folders mounted into one sandbox.
pub const MAX_MOUNTS: usize = 32;

/// How `This Mac` and `Mac Sandbox` appear in the sidebar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostVisibility {
    /// Show both `This machine` and the sandbox in the sidebar.
    #[default]
    Both,
    /// Hide `This machine` while the sandbox is enabled; sandbox is the default.
    SandboxOnly,
}

impl HostVisibility {
    /// Toggle between showing both and showing only the sandbox.
    pub fn toggled(self) -> Self {
        match self {
            Self::Both => Self::SandboxOnly,
            Self::SandboxOnly => Self::Both,
        }
    }
}

/// Configurable network isolation policy for the sandbox VM.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    /// Full internet access in/out, with host-side blocking of RFC1918,
    /// loopback, link-local, and local LAN subnets.
    #[default]
    Internet,
    /// No virtual NIC attached; Yori remains connected over VirtioVsock only.
    Offline,
    /// Standard NAT without LAN filtering (explicit opt-in).
    Full,
}

impl NetworkMode {
    /// Cycle through network modes in UI order.
    pub fn next(self) -> Self {
        match self {
            Self::Internet => Self::Offline,
            Self::Offline => Self::Full,
            Self::Full => Self::Internet,
        }
    }
}

/// A host project folder mounted read-write into `/workspace/<guest_name>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MountSpec {
    pub host_path: PathBuf,
    pub guest_name: String,
    /// Approved directory filesystem device ID (`st_dev`), pinned on approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_dev: Option<u64>,
    /// Approved directory inode number (`st_ino`), pinned on approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_ino: Option<u64>,
}

impl MountSpec {
    /// Construct an unpinned mount request before approval/canonicalization.
    pub fn new(host_path: PathBuf, guest_name: String) -> Self {
        Self { host_path, guest_name, host_dev: None, host_ino: None }
    }
}

/// Complete sandbox configuration stored in `YORI_CONFIG_HOME/sandbox.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SandboxConfig {
    pub enabled: bool,
    pub name: String,
    pub visibility: HostVisibility,
    pub network: NetworkMode,
    #[serde(default)]
    pub resource_mode: ResourceMode,
    pub cpus: u32,
    pub memory_mib: u64,
    pub disk_gib: u64,
    pub rosetta: bool,
    #[serde(default)]
    pub mounts: Vec<MountSpec>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            name: DEFAULT_SANDBOX_NAME.to_string(),
            visibility: HostVisibility::Both,
            network: NetworkMode::Internet,
            resource_mode: ResourceMode::Auto,
            cpus: DEFAULT_CPUS,
            memory_mib: DEFAULT_MEMORY_MIB,
            disk_gib: DEFAULT_DISK_GIB,
            rosetta: true,
            mounts: Vec::new(),
        }
    }
}

/// Parsed `sandbox.toml` along with whether `network` was explicitly present.
#[derive(Debug, Clone)]
pub struct ParsedSandboxConfig {
    pub config: SandboxConfig,
    pub has_network: bool,
    pub problems: Vec<String>,
}

impl SandboxConfig {
    /// Parse `sandbox.toml` text, returning clamped/validated config plus any
    /// non-fatal parse diagnostics. Unknown/invalid network values fail closed
    /// to [`NetworkMode::Offline`].
    pub fn parse(text: &str) -> (Self, Vec<String>) {
        let parsed = Self::parse_detailed(text);
        (parsed.config, parsed.problems)
    }

    /// Like [`Self::parse`], also reporting whether `network` was explicitly set
    /// so callers can fail closed on an existing disk whose config lost `network`.
    pub fn parse_detailed(text: &str) -> ParsedSandboxConfig {
        let mut problems = Vec::new();
        let Ok(value) = text.parse::<toml::Table>() else {
            problems.push("sandbox.toml could not be parsed; failing closed to offline defaults".into());
            let safe = Self { network: NetworkMode::Offline, ..Self::default() };
            return ParsedSandboxConfig { config: safe, has_network: false, problems };
        };
        let has_network = value.contains_key("network");
        let mut cfg = Self::default();
        cfg.apply_identity(&value, &mut problems);
        cfg.apply_policies(&value, &mut problems);
        cfg.apply_resources(&value, &mut problems);
        if let Some(raw) = value.get("mounts") {
            if let Some(arr) = raw.as_array() {
                if arr.len() > MAX_MOUNTS {
                    problems.push(format!("sandbox.toml: mounts exceeds maximum of {MAX_MOUNTS}"));
                }
                for item in arr.iter().take(MAX_MOUNTS) {
                    crate::mounts::parse_mount_entry(item, &mut cfg.mounts, &mut problems);
                }
            } else {
                problems.push("sandbox.toml: mounts must be an array".into());
            }
        }
        ParsedSandboxConfig { config: cfg, has_network, problems }
    }

    fn apply_identity(&mut self, value: &toml::Table, problems: &mut Vec<String>) {
        if let Some(raw) = value.get("enabled") {
            match raw.as_bool() {
                Some(v) => self.enabled = v,
                None => problems.push("sandbox.toml: enabled must be a boolean".into()),
            }
        }
        if let Some(raw) = value.get("name") {
            match raw.as_str() {
                Some(v) => {
                    let trimmed = v.trim();
                    if !trimmed.is_empty() && trimmed.chars().count() <= 64 && !trimmed.chars().any(char::is_control) {
                        self.name = trimmed.to_string();
                    } else {
                        problems.push("sandbox.toml: name must be 1..=64 printable characters".into());
                    }
                }
                None => problems.push("sandbox.toml: name must be a string".into()),
            }
        }
    }

    fn apply_policies(&mut self, value: &toml::Table, problems: &mut Vec<String>) {
        if let Some(raw) = value.get("visibility") {
            match raw.as_str() {
                Some("both") => self.visibility = HostVisibility::Both,
                Some("sandbox_only") => self.visibility = HostVisibility::SandboxOnly,
                _ => problems.push("sandbox.toml: invalid visibility; keeping default".into()),
            }
        }
        if let Some(raw) = value.get("network") {
            match raw.as_str() {
                Some("internet") => self.network = NetworkMode::Internet,
                Some("offline") => self.network = NetworkMode::Offline,
                Some("full") => self.network = NetworkMode::Full,
                _ => {
                    self.network = NetworkMode::Offline;
                    problems.push("sandbox.toml: invalid network value; failing closed to offline".into());
                }
            }
        }
        self.apply_resource_mode(value, problems);
    }

    fn apply_resource_mode(&mut self, value: &toml::Table, problems: &mut Vec<String>) {
        if let Some(raw) = value.get("resource_mode") {
            match raw.as_str() {
                Some("auto") => self.resource_mode = ResourceMode::Auto,
                Some("manual") => self.resource_mode = ResourceMode::Manual,
                _ => problems.push("sandbox.toml: invalid resource_mode; keeping auto".into()),
            }
        }
    }

    fn apply_resources(&mut self, value: &toml::Table, problems: &mut Vec<String>) {
        if let Some(v) = clamp_int(value, "cpus", i64::from(MIN_CPUS), i64::from(MAX_CPUS), problems) {
            self.cpus = v as u32;
        }
        if let Some(v) = clamp_int(value, "memory_mib", MIN_MEMORY_MIB as i64, MAX_MEMORY_MIB as i64, problems) {
            self.memory_mib = v as u64;
        }
        if let Some(v) = clamp_int(value, "disk_gib", MIN_DISK_GIB as i64, MAX_DISK_GIB as i64, problems) {
            self.disk_gib = v as u64;
        }
        if let Some(raw) = value.get("rosetta") {
            match raw.as_bool() {
                Some(v) => self.rosetta = v,
                None => problems.push("sandbox.toml: rosetta must be a boolean".into()),
            }
        }
    }

    /// Load `sandbox.toml` from disk; returns defaults when absent, failing closed to offline on bad files.
    pub fn load(path: &Path) -> (Self, Vec<String>) {
        let loaded = Self::load_detailed(path);
        (loaded.config, loaded.problems)
    }

    /// Like [`Self::load`], also reporting whether `network` was explicitly present.
    pub fn load_detailed(path: &Path) -> ParsedSandboxConfig {
        match read_regular_text_bounded(path, MAX_CONFIG_BYTES) {
            Ok(Some(text)) => Self::parse_detailed(&text),
            Ok(None) => ParsedSandboxConfig { config: Self::default(), has_network: false, problems: Vec::new() },
            Err(RegularReadError::Io(err) | RegularReadError::Malformed(err)) => ParsedSandboxConfig {
                config: Self { network: NetworkMode::Offline, ..Self::default() },
                has_network: false,
                problems: vec![format!("could not read sandbox.toml (failing closed to offline): {err}")],
            },
        }
    }

    /// Load `sandbox.toml` strictly for mutating patches, failing closed on bad files.
    pub fn load_strict(path: &Path) -> Result<Option<Self>, SandboxError> {
        Ok(Self::load_strict_detailed(path)?.map(|(cfg, _)| cfg))
    }

    /// Like [`Self::load_strict`], also returning whether `network` was present.
    pub fn load_strict_detailed(path: &Path) -> Result<Option<(Self, bool)>, SandboxError> {
        let Some(text) = read_regular_text_bounded(path, MAX_CONFIG_BYTES).map_err(|e| match e {
            RegularReadError::Io(err) | RegularReadError::Malformed(err) => {
                SandboxError::Config(format!("could not read {}: {err}", path.display()))
            }
        })?
        else {
            return Ok(None);
        };
        let parsed = Self::parse_detailed(&text);
        if let Some(first) = parsed.problems.into_iter().next() {
            return Err(SandboxError::Config(format!("refusing to overwrite invalid config.toml ({first})")));
        }
        Ok(Some((parsed.config, parsed.has_network)))
    }

    /// Serialize and atomically persist `sandbox.toml` with private permissions.
    pub fn save(&self, path: &Path) -> Result<(), SandboxError> {
        if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(SandboxError::Config(format!("refusing to overwrite symlinked config {}", path.display())));
        }
        let encoded = toml::to_string_pretty(self)
            .map_err(|e| SandboxError::Config(format!("failed to encode sandbox.toml: {e}")))?;
        if encoded.len() as u64 > MAX_CONFIG_BYTES {
            return Err(SandboxError::Config(format!("sandbox.toml exceeds {MAX_CONFIG_BYTES} bytes")));
        }
        atomic_write_private(path, encoded.as_bytes())
    }
    /// Validate scalar settings and mount name uniqueness without checking host mount accessibility.
    pub fn validate_scalars(&self) -> Result<(), SandboxError> {
        if self.name.trim().is_empty() || self.name.chars().count() > 64 || self.name.chars().any(char::is_control) {
            return Err(SandboxError::Config("sandbox name must be 1..=64 printable characters".into()));
        }
        if !(MIN_CPUS..=MAX_CPUS).contains(&self.cpus) {
            return Err(SandboxError::Config(format!("sandbox cpus must be in {MIN_CPUS}..={MAX_CPUS}")));
        }
        if !(MIN_MEMORY_MIB..=MAX_MEMORY_MIB).contains(&self.memory_mib) {
            return Err(SandboxError::Config(format!(
                "sandbox memory_mib must be in {MIN_MEMORY_MIB}..={MAX_MEMORY_MIB}"
            )));
        }
        if !(MIN_DISK_GIB..=MAX_DISK_GIB).contains(&self.disk_gib) {
            return Err(SandboxError::Config(format!("sandbox disk_gib must be in {MIN_DISK_GIB}..={MAX_DISK_GIB}")));
        }
        if self.mounts.len() > MAX_MOUNTS {
            return Err(SandboxError::Config(format!("at most {MAX_MOUNTS} project mounts allowed")));
        }
        let mut seen = BTreeSet::new();
        for mount in &self.mounts {
            if !seen.insert(&mount.guest_name) {
                return Err(SandboxError::Config(format!("duplicate mount name '{}'", mount.guest_name)));
            }
        }
        Ok(())
    }
    /// Validate mounts and resource limits against host paths.
    pub fn validate(&self, paths: &SandboxPaths) -> Result<(), SandboxError> {
        self.validate_scalars()?;
        self.mounts.iter().try_for_each(|m| validate_mount(m, paths).map(|_| ()))
    }
    /// Validate scalars and verify every persisted mount remains pinned.
    pub fn validate_pinned_mounts(&self, paths: &SandboxPaths) -> Result<(), SandboxError> {
        self.validate_scalars()?;
        crate::mounts::validate_pinned_mounts(&self.mounts, paths)
    }
    /// Pin newly added mounts while rejecting redirection of any mount in `existing`.
    pub fn pin_mounts_against(&mut self, existing: &[MountSpec], paths: &SandboxPaths) -> Result<(), SandboxError> {
        self.validate_scalars()?;
        crate::mounts::pin_mounts_against(&mut self.mounts, existing, paths)
    }
    /// Build a validated [`MountSpec`] pinned to the canonical host directory and filesystem identity.
    pub fn add_mount(&mut self, host_path: PathBuf, paths: &SandboxPaths) -> Result<MountSpec, SandboxError> {
        let guest_name = unique_guest_name(&derive_safe_name(&host_path)?, &self.mounts);
        let canonical = validate_mount(&MountSpec::new(host_path, guest_name.clone()), paths)?;
        let (host_dev, host_ino) = crate::mounts::dir_identity(&canonical)?;
        let spec = MountSpec { host_path: canonical, guest_name, host_dev: Some(host_dev), host_ino: Some(host_ino) };
        let dup = self.mounts.iter().any(|m| {
            m.host_path == spec.host_path
                || (m.host_dev.is_some() && m.host_dev == spec.host_dev && m.host_ino == spec.host_ino)
        });
        if dup {
            return Err(SandboxError::Config("that project folder is already mounted".into()));
        }
        if self.mounts.len() >= MAX_MOUNTS {
            return Err(SandboxError::Config(format!("at most {MAX_MOUNTS} project mounts allowed")));
        }
        self.mounts.push(spec.clone());
        Ok(spec)
    }

    /// Remove a mount by its guest name.
    pub fn remove_mount(&mut self, guest_name: &str) -> bool {
        self.remove_mount_matching(guest_name, None)
    }
    /// Remove a mount by guest name, optionally requiring its host path to match.
    pub fn remove_mount_matching(&mut self, guest_name: &str, expected_host_path: Option<&str>) -> bool {
        let before = self.mounts.len();
        self.mounts.retain(|m| {
            m.guest_name != guest_name || expected_host_path.is_some_and(|w| m.host_path.to_string_lossy() != w)
        });
        self.mounts.len() != before
    }
}

fn clamp_int(value: &toml::Table, key: &str, min: i64, max: i64, problems: &mut Vec<String>) -> Option<i64> {
    let Some(raw) = value.get(key)?.as_integer() else {
        problems.push(format!("sandbox.toml: {key} must be an integer"));
        return None;
    };
    let clamped = raw.clamp(min, max);
    if clamped != raw {
        problems.push(format!("sandbox.toml: {key} {raw} clamped to {clamped}"));
    }
    Some(clamped)
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
