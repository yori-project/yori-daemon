//! Microphone pass-through (M10i): isolated `yori mic` helper, Opus CBR codec
//! with band-limited resampling, Linux PulseAudio/ALSA environment setup, and
//! daemon-side per-terminal authority and `yori-mic/1` ingestion.

pub mod alsa;
pub mod audio_bus;
pub mod authority;
pub mod codec;
pub mod control;
pub mod helper;
pub mod peer_check;
#[cfg(target_os = "linux")]
pub mod pulse_server;
pub mod supervisor;

use std::path::Path;

/// Marker environment variable set on Yori terminals so a nested `yori daemon`
/// started inside a Yori terminal never takes Yori's own `PULSE_SERVER` as its
/// host audio server (M10i Q2, nested-Yori guard).
pub const NESTED_GUARD_VAR: &str = "YORI_MIC_SELF";

/// Environment variables injected into a newly spawned `mic_ready` terminal on
/// Linux (`crates/daemon/src/start_terminal/program.rs`).
pub fn env_for_terminal(home: &Path, terminal_id: u64) -> Vec<(String, String)> {
    let sock = helper::terminal_socket(home, terminal_id);
    let alsa_path = helper::terminal_asoundrc(home, terminal_id);
    vec![
        ("PULSE_SERVER".into(), format!("unix:{}", sock.display())),
        ("ALSA_CONFIG_PATH".into(), alsa_path.display().to_string()),
        (NESTED_GUARD_VAR.into(), "1".into()),
    ]
}

/// Detect the host machine's own PulseAudio/PipeWire socket (never Yori's own
/// socket when nested inside a Yori terminal).
pub fn host_pulse_from_env() -> Option<String> {
    if std::env::var_os(NESTED_GUARD_VAR).is_some() {
        return None;
    }
    if let Ok(server) = std::env::var("PULSE_SERVER")
        && !server.is_empty()
    {
        return Some(server);
    }
    if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
        let candidate = Path::new(&runtime).join("pulse").join("native");
        if candidate.exists() {
            return Some(format!("unix:{}", candidate.display()));
        }
    }
    None
}

/// Remove inherited Yori mic socket variables from a nested holder's base
/// environment when `YORI_MIC_SELF` is present (M10i Q2).
pub fn strip_nested_env(env: &mut Vec<(std::ffi::OsString, std::ffi::OsString)>) {
    if env.iter().any(|(key, _)| key == NESTED_GUARD_VAR) {
        env.retain(|(key, _)| key != "PULSE_SERVER" && key != "ALSA_CONFIG_PATH" && key != NESTED_GUARD_VAR);
    }
}
