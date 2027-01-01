//! Terminal and JSON formatting for `yori sandbox` state output.

use anyhow::Result;
use yori_client::sandbox::{NetworkMode, Phase, ResourceMode, State};

pub(crate) fn print_state(state: &State, json: bool) -> Result<()> {
    if json {
        print_json(state)
    } else {
        print_human(state);
        Ok(())
    }
}

fn print_json(state: &State) -> Result<()> {
    let value = serde_json::json!({
        "supported": state.supported,
        "unsupported_reason": state.unsupported_reason,
        "phase": phase_word(state.phase),
        "generation": state.generation,
        "name": state.config.name,
        "network": network_word(state.config.network),
        "effective_network": state.effective_network.map(network_word),
        "resource_mode": resource_mode_word(state.config.resource_mode),
        "effective_cpus": state.effective_cpus,
        "effective_memory_mib": state.effective_memory_mib,
        "target_memory_mib": state.target_memory_mib,
        "cpus": state.config.cpus,
        "memory_mib": state.config.memory_mib,
        "disk_gib": state.config.disk_gib,
        "rosetta": state.config.rosetta,
        "effective_rosetta": state.effective_rosetta,
        "restart_needed": state.restart_needed,
        "verified_fingerprint": state.verified_fingerprint,
        "udp_addr": state.udp_addr,
        "busy": state.busy,
        "detail": state.detail,
        "mounts": state.config.mounts.iter().map(mount_json).collect::<Vec<_>>(),
        "effective_mounts": state
            .effective_mounts
            .as_ref()
            .map(|ms| ms.iter().map(mount_json).collect::<Vec<_>>()),
        "problems": state.problems,
    });
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn mount_json(m: &yori_client::sandbox::Mount) -> serde_json::Value {
    serde_json::json!({ "host_path": m.host_path, "guest_name": m.guest_name })
}

fn print_human(state: &State) {
    println!("sandbox: {} ({})", sanitize_terminal(&state.config.name), phase_word(state.phase));
    if !state.supported && !state.unsupported_reason.is_empty() {
        println!("note:    {}", sanitize_terminal(&state.unsupported_reason));
    }
    if let Some(gen_id) = state.generation {
        println!("gen:     {gen_id}");
    }
    let net_summary = format_network_summary(state);
    let res_summary = format_resource_summary(state);
    let rosetta_summary = format_rosetta_summary(state);
    println!(
        "policy:  network={net_summary} resources={res_summary} disk={}GiB rosetta={rosetta_summary}",
        state.config.disk_gib
    );
    print_optional_fields(state);
    for line in format_mount_lines(state) {
        println!("{line}");
    }
    for p in &state.problems {
        println!("problem: {}", sanitize_terminal(p));
    }
}

fn format_mount_lines(state: &State) -> Vec<String> {
    let mut lines = Vec::new();
    let fmt = |label: &str, m: &yori_client::sandbox::Mount| {
        format!("{label} {} -> /workspace/{}", sanitize_terminal(&m.host_path), sanitize_terminal(&m.guest_name))
    };
    if !phase_may_have_running_vm(state.phase) {
        return state.config.mounts.iter().map(|m| fmt("mount:  ", m)).collect();
    }
    match &state.effective_mounts {
        Some(live) if live == &state.config.mounts => {
            lines.extend(live.iter().map(|m| fmt("mount:  ", m)));
        }
        Some(live) => {
            if live.is_empty() {
                lines.push("mounts (live): none".into());
            } else {
                lines.extend(live.iter().map(|m| fmt("mount (live):", m)));
            }
            if state.config.mounts.is_empty() {
                lines.push("mounts (configured): none".into());
            } else {
                lines.extend(state.config.mounts.iter().map(|m| fmt("mount (configured):", m)));
            }
        }
        None => {
            lines.push("mounts (live): unknown".into());
            if state.config.mounts.is_empty() {
                lines.push("mounts (configured): none".into());
            } else {
                lines.extend(state.config.mounts.iter().map(|m| fmt("mount (configured):", m)));
            }
        }
    }
    lines
}

fn format_network_summary(state: &State) -> String {
    let configured = network_word(state.config.network);
    match state.effective_network {
        Some(live) if live != state.config.network => format!("{} (configured: {configured})", network_word(live)),
        Some(live) => network_word(live).to_string(),
        None if phase_may_have_running_vm(state.phase) => format!("unknown (configured: {configured})"),
        None => configured.to_string(),
    }
}

fn format_rosetta_summary(state: &State) -> String {
    let configured = state.config.rosetta;
    match state.effective_rosetta {
        Some(live) if live != configured => format!("{live} (configured: {configured})"),
        Some(live) => live.to_string(),
        None if phase_may_have_running_vm(state.phase) => format!("unknown (configured: {configured})"),
        None => configured.to_string(),
    }
}

fn phase_may_have_running_vm(phase: Phase) -> bool {
    matches!(
        phase,
        Phase::Running
            | Phase::Starting
            | Phase::Authenticating
            | Phase::Stopping
            | Phase::SupervisorUnreachable
            | Phase::IdentityMismatch
            | Phase::RecoveryRequired
            | Phase::Error
    )
}

fn format_configured_resources(state: &State) -> String {
    if state.config.resource_mode == ResourceMode::Auto {
        if state.effective_cpus > 0 && state.effective_memory_mib > 0 {
            format!("auto (up to {} vCPUs, {}MiB RAM)", state.effective_cpus, state.effective_memory_mib)
        } else {
            "auto".into()
        }
    } else {
        format!("manual ({} vCPUs, {}MiB RAM)", state.config.cpus, state.config.memory_mib)
    }
}

fn format_resource_summary(state: &State) -> String {
    if state.phase == Phase::Running
        || (phase_may_have_running_vm(state.phase) && state.effective_cpus > 0 && state.effective_memory_mib > 0)
    {
        return format_running_resources(state);
    }
    if phase_may_have_running_vm(state.phase) && (state.effective_cpus == 0 || state.effective_memory_mib == 0) {
        return format!("unknown (configured: {})", format_configured_resources(state));
    }
    format_configured_resources(state)
}

fn format_running_resources(state: &State) -> String {
    if state.effective_cpus == 0 || state.effective_memory_mib == 0 {
        return format!("unknown (configured: {})", format_configured_resources(state));
    }
    if let Some(target) = state.target_memory_mib {
        let live = format!(
            "auto (up to {} vCPUs, {}MiB RAM, target {}MiB)",
            state.effective_cpus, state.effective_memory_mib, target
        );
        return if state.config.resource_mode == ResourceMode::Auto {
            live
        } else {
            format!("{live} (configured: manual {} vCPUs, {}MiB RAM)", state.config.cpus, state.config.memory_mib)
        };
    }
    let live = format!("manual ({} vCPUs, {}MiB RAM)", state.effective_cpus, state.effective_memory_mib);
    if state.config.resource_mode == ResourceMode::Auto {
        format!("{live} (configured: auto)")
    } else if state.effective_cpus != state.config.cpus || state.effective_memory_mib != state.config.memory_mib {
        if state.restart_needed {
            format!("{live} (configured: manual {} vCPUs, {}MiB RAM)", state.config.cpus, state.config.memory_mib)
        } else {
            format!("{live} (requested: {} vCPUs, {}MiB RAM; host-clamped)", state.config.cpus, state.config.memory_mib)
        }
    } else {
        live
    }
}

fn sanitize_terminal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if yori_net::name::is_unsafe_char(c) {
            out.extend(c.escape_default());
        } else {
            out.push(c);
        }
    }
    out
}

fn print_optional_fields(state: &State) {
    for (label, val) in
        [("key:    ", &state.verified_fingerprint), ("addr:   ", &state.udp_addr), ("detail: ", &state.detail)]
    {
        if !val.is_empty() {
            println!("{label} {}", sanitize_terminal(val));
        }
    }
    if state.restart_needed {
        println!("restart: needed to apply updated settings");
    }
}

const PHASE_WORDS: &[(Phase, &str)] = &[
    (Phase::Off, "off"),
    (Phase::Starting, "starting"),
    (Phase::Authenticating, "authenticating"),
    (Phase::Running, "running"),
    (Phase::Stopping, "stopping"),
    (Phase::ImageMissing, "image_missing"),
    (Phase::Unsupported, "unsupported"),
    (Phase::IdentityMismatch, "identity_mismatch"),
    (Phase::SupervisorUnreachable, "supervisor_unreachable"),
    (Phase::RecoveryRequired, "recovery_required"),
    (Phase::Error, "error"),
];

fn phase_word(phase: Phase) -> &'static str {
    PHASE_WORDS.iter().find(|(k, _)| *k == phase).map_or("unknown", |(_, v)| *v)
}

fn network_word(network: NetworkMode) -> &'static str {
    match network {
        NetworkMode::Internet => "internet",
        NetworkMode::Offline => "offline",
        NetworkMode::Full => "full",
        NetworkMode::Unknown => "unknown",
    }
}

fn resource_mode_word(mode: ResourceMode) -> &'static str {
    match mode {
        ResourceMode::Auto => "auto",
        ResourceMode::Manual => "manual",
        ResourceMode::Unknown => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state(mode: ResourceMode, target: Option<u64>) -> State {
        State {
            phase: Phase::Running,
            effective_cpus: 4,
            effective_memory_mib: 4096,
            target_memory_mib: target,
            config: yori_client::sandbox::Config {
                resource_mode: mode,
                cpus: 2,
                memory_mib: 2048,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn resource_summary_distinguishes_live_clamped_and_pending_config() {
        let manual_to_auto = sample_state(ResourceMode::Auto, None);
        assert_eq!(format_resource_summary(&manual_to_auto), "manual (4 vCPUs, 4096MiB RAM) (configured: auto)");
        let auto_to_manual = sample_state(ResourceMode::Manual, Some(2048));
        assert_eq!(
            format_resource_summary(&auto_to_manual),
            "auto (up to 4 vCPUs, 4096MiB RAM, target 2048MiB) (configured: manual 2 vCPUs, 2048MiB RAM)"
        );
        let mut clamped = sample_state(ResourceMode::Manual, None);
        (clamped.config.cpus, clamped.config.memory_mib, clamped.restart_needed) = (16, 32768, false);
        assert_eq!(
            format_resource_summary(&clamped),
            "manual (4 vCPUs, 4096MiB RAM) (requested: 16 vCPUs, 32768MiB RAM; host-clamped)"
        );
        clamped.restart_needed = true;
        assert_eq!(
            format_resource_summary(&clamped),
            "manual (4 vCPUs, 4096MiB RAM) (configured: manual 16 vCPUs, 32768MiB RAM)"
        );
    }

    #[test]
    fn network_summary_marks_live_policy_unknown_when_vm_may_still_be_running() {
        let mut unreachable = sample_state(ResourceMode::Auto, None);
        unreachable.phase = Phase::SupervisorUnreachable;
        unreachable.effective_network = None;
        unreachable.config.network = NetworkMode::Offline;
        assert_eq!(format_network_summary(&unreachable), "unknown (configured: offline)");

        let mut off = unreachable.clone();
        off.phase = Phase::Off;
        assert_eq!(format_network_summary(&off), "offline");

        let mut changed = unreachable;
        changed.phase = Phase::Running;
        changed.effective_network = Some(NetworkMode::Full);
        assert_eq!(format_network_summary(&changed), "full (configured: offline)");

        // Legacy supervisor or unreachable VM with missing telemetry must not infer live resource mode.
        let mut legacy = sample_state(ResourceMode::Auto, None);
        (legacy.effective_cpus, legacy.effective_memory_mib) = (0, 0);
        assert_eq!(format_resource_summary(&legacy), "unknown (configured: auto)");
        legacy.config.resource_mode = ResourceMode::Manual;
        assert_eq!(format_resource_summary(&legacy), "unknown (configured: manual (2 vCPUs, 2048MiB RAM))");
        legacy.phase = Phase::SupervisorUnreachable;
        assert_eq!(format_resource_summary(&legacy), "unknown (configured: manual (2 vCPUs, 2048MiB RAM))");

        // Authenticating VM (Starting with measured live telemetry) must display live allocation, not pending config.
        let mut auth = sample_state(ResourceMode::Manual, None);
        auth.phase = Phase::Starting;
        (auth.config.cpus, auth.config.memory_mib, auth.restart_needed) = (8, 8192, true);
        assert_eq!(
            format_resource_summary(&auth),
            "manual (4 vCPUs, 4096MiB RAM) (configured: manual 8 vCPUs, 8192MiB RAM)"
        );

        // Terminal sanitization must escape Unicode bidi overrides and line separators, not just ASCII control chars.
        let dirty_path = "/tmp/demo\u{202e}txt\u{2028}next\x1b[31m";
        let safe = sanitize_terminal(dirty_path);
        assert!(!safe.contains('\u{202e}') && !safe.contains('\u{2028}') && !safe.contains('\x1b'));
        assert!(safe.contains("\\u{202e}") && safe.contains("\\u{2028}"));
    }

    #[test]
    fn mount_display_distinguishes_live_configured_and_unknown_mounts() {
        let mount_a = yori_client::sandbox::Mount { host_path: "/tmp/a".into(), guest_name: "a".into() };
        let mount_b = yori_client::sandbox::Mount { host_path: "/tmp/b".into(), guest_name: "b".into() };
        let mut s = sample_state(ResourceMode::Auto, None);
        s.config.mounts = vec![];
        s.effective_mounts = Some(vec![mount_a.clone()]);
        assert_eq!(format_mount_lines(&s), vec!["mount (live): /tmp/a -> /workspace/a", "mounts (configured): none"]);

        s.config.mounts = vec![mount_b];
        s.effective_mounts = Some(vec![]);
        assert_eq!(format_mount_lines(&s), vec!["mounts (live): none", "mount (configured): /tmp/b -> /workspace/b"]);

        s.effective_mounts = None;
        assert_eq!(
            format_mount_lines(&s),
            vec!["mounts (live): unknown", "mount (configured): /tmp/b -> /workspace/b"]
        );

        s.config.mounts = vec![mount_a.clone()];
        s.effective_mounts = Some(vec![mount_a]);
        assert_eq!(format_mount_lines(&s), vec!["mount:   /tmp/a -> /workspace/a"]);

        // Rosetta summary distinguishes live, configured, and unknown while running.
        s.config.rosetta = false;
        s.effective_rosetta = Some(true);
        assert_eq!(format_rosetta_summary(&s), "true (configured: false)");
        s.effective_rosetta = None;
        assert_eq!(format_rosetta_summary(&s), "unknown (configured: false)");
        s.phase = Phase::Off;
        assert_eq!(format_rosetta_summary(&s), "false");
    }
}
