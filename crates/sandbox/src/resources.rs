//! Dynamic host resource sizing for sandbox VMs (`Auto` vs `Manual`).
//!
//! In `Auto` mode, the daemon derives safe CPU and RAM ceilings from the host
//! machine and enables dynamic memory ballooning (`VZVirtioTraditionalMemoryBalloonDevice`
//! on macOS) so unused RAM is reclaimed back to the host automatically.

use crate::config::{MAX_CPUS, MAX_MEMORY_MIB, MIN_CPUS, MIN_MEMORY_MIB, SandboxConfig};
use serde::{Deserialize, Serialize};

const AUTO_MIN_CPUS: u32 = 2;
const AUTO_MAX_CPUS: u32 = 12;
const AUTO_HOST_CPU_RESERVE: u32 = 2;
const AUTO_MIN_MEMORY_MIB: u64 = 2048;
const AUTO_MAX_MEMORY_MIB: u64 = 16384;
const AUTO_MEMORY_STEP_MIB: u64 = 512;
const BALLOON_FLOOR_MIB: u64 = 1024;

/// How VM CPU and RAM limits are chosen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceMode {
    /// Automatically scale CPU/RAM ceilings to this host and dynamically
    /// reclaim unused VM memory back to the host.
    #[default]
    Auto,
    /// Use explicit fixed `cpus` and `memory_mib` values from config.
    Manual,
}

/// Measured host hardware capacity used to compute `Auto` VM ceilings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostResources {
    pub cpus: u32,
    pub memory_mib: u64,
}

/// Resolved boot-time resource envelope passed to the VM supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectiveResources {
    pub cpus: u32,
    pub memory_mib: u64,
    pub min_memory_mib: u64,
    pub dynamic_memory: bool,
}

/// Resolve the effective CPU count, RAM ceiling, balloon floor, and dynamic
/// memory flag for `cfg` on a host with `host` capacity.
pub fn resolve_resources(cfg: &SandboxConfig, host: HostResources) -> EffectiveResources {
    match cfg.resource_mode {
        ResourceMode::Auto => {
            let host_cpus = host.cpus.max(1);
            let cpus =
                host_cpus.saturating_sub(AUTO_HOST_CPU_RESERVE).clamp(AUTO_MIN_CPUS, AUTO_MAX_CPUS).min(host_cpus);
            let half_mib = (host.memory_mib / 2 / AUTO_MEMORY_STEP_MIB) * AUTO_MEMORY_STEP_MIB;
            let hard_cap = ((host.memory_mib * 3 / 4) / AUTO_MEMORY_STEP_MIB) * AUTO_MEMORY_STEP_MIB;
            let memory_mib = half_mib
                .clamp(AUTO_MIN_MEMORY_MIB, AUTO_MAX_MEMORY_MIB)
                .min(hard_cap.max(MIN_MEMORY_MIB))
                .clamp(MIN_MEMORY_MIB, MAX_MEMORY_MIB);
            let min_memory_mib = BALLOON_FLOOR_MIB.min(memory_mib);
            EffectiveResources { cpus, memory_mib, min_memory_mib, dynamic_memory: true }
        }
        ResourceMode::Manual => {
            let cpus = cfg.cpus.clamp(MIN_CPUS, MAX_CPUS);
            let memory_mib = cfg.memory_mib.clamp(MIN_MEMORY_MIB, MAX_MEMORY_MIB);
            EffectiveResources { cpus, memory_mib, min_memory_mib: memory_mib, dynamic_memory: false }
        }
    }
}

/// Detect the current host's logical CPU count and total physical RAM in MiB.
pub fn detect_host_resources() -> HostResources {
    let cpus = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(4);
    let memory_mib = detect_host_memory_mib().unwrap_or(8192);
    HostResources { cpus, memory_mib }
}

#[cfg(target_os = "macos")]
fn detect_host_memory_mib() -> Option<u64> {
    let mut mem_bytes: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    let name = c"hw.memsize";
    // SAFETY: `sysctlbyname` writes `u64` bytes into `mem_bytes` bounded by `size`.
    let rc = unsafe {
        libc::sysctlbyname(name.as_ptr(), (&raw mut mem_bytes).cast(), &raw mut size, std::ptr::null_mut(), 0)
    };
    (rc == 0 && mem_bytes > 0).then_some(mem_bytes / (1024 * 1024))
}

#[cfg(target_os = "linux")]
fn detect_host_memory_mib() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib / 1024)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn detect_host_memory_mib() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_sizing_scales_cleanly_across_mac_hardware_tiers() {
        let cfg = SandboxConfig::default();
        assert_eq!(cfg.resource_mode, ResourceMode::Auto);

        let m1_8gb = resolve_resources(&cfg, HostResources { cpus: 8, memory_mib: 8192 });
        assert_eq!(
            m1_8gb,
            EffectiveResources { cpus: 6, memory_mib: 4096, min_memory_mib: 1024, dynamic_memory: true }
        );

        let m3_16gb = resolve_resources(&cfg, HostResources { cpus: 10, memory_mib: 16384 });
        assert_eq!(
            m3_16gb,
            EffectiveResources { cpus: 8, memory_mib: 8192, min_memory_mib: 1024, dynamic_memory: true }
        );

        let m4_24gb = resolve_resources(&cfg, HostResources { cpus: 12, memory_mib: 24576 });
        assert_eq!(
            m4_24gb,
            EffectiveResources { cpus: 10, memory_mib: 12288, min_memory_mib: 1024, dynamic_memory: true }
        );

        let max_64gb = resolve_resources(&cfg, HostResources { cpus: 16, memory_mib: 65536 });
        assert_eq!(
            max_64gb,
            EffectiveResources { cpus: 12, memory_mib: 16384, min_memory_mib: 1024, dynamic_memory: true }
        );
    }

    #[test]
    fn manual_mode_uses_explicit_fixed_limits_without_ballooning() {
        let cfg = SandboxConfig {
            resource_mode: ResourceMode::Manual,
            cpus: 3,
            memory_mib: 3072,
            ..SandboxConfig::default()
        };
        let eff = resolve_resources(&cfg, HostResources { cpus: 16, memory_mib: 65536 });
        assert_eq!(eff, EffectiveResources { cpus: 3, memory_mib: 3072, min_memory_mib: 3072, dynamic_memory: false });
    }
}
