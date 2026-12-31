//! Implementation of `yori sandbox` subcommands talking to the local daemon
//! via `yori-client`.

use crate::cli::{MountSubcommand, NetworkChoice, ResourceChoice, SandboxArgs, SandboxSubcommand};
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::time::Duration;
use yori_client::sandbox::{ConfigPatch as ProtoPatch, NetworkMode, OperationKind, Phase, ResourceMode, State};
use yori_client::{Client, Connection, ConnectionTold, SandboxNews};

const RECONNECT_GRACE: Duration = Duration::from_secs(5);

pub async fn run(args: SandboxArgs, dials: &yori_client::Dials) -> Result<()> {
    let client = Client::connect_with(crate::attach::options(dials)?).await?;
    if let Some(op) = lifecycle_op(&args.action)? {
        return run_action(&client, op).await;
    }
    match args.action {
        SandboxSubcommand::Status => run_status(&client, args.json).await,
        SandboxSubcommand::Config { name, network, resources, cpus, memory_mib, disk_gib, rosetta } => {
            let patch = ConfigPatch { name, network, resources, cpus, memory_mib, disk_gib, rosetta };
            run_config(&client, patch, args.json).await
        }
        SandboxSubcommand::Mount { action } => run_mount(&client, action, args.json).await,
        SandboxSubcommand::Clone { path, name } => run_clone(&client, &path, name).await,
        _ => unreachable!("lifecycle subcommands handled above"),
    }
}

fn lifecycle_op(action: &SandboxSubcommand) -> Result<Option<OperationKind>> {
    match action {
        SandboxSubcommand::Start => Ok(Some(OperationKind::Start)),
        SandboxSubcommand::Stop => Ok(Some(OperationKind::Stop)),
        SandboxSubcommand::Restart => Ok(Some(OperationKind::Restart)),
        SandboxSubcommand::Reset { yes: true } => Ok(Some(OperationKind::ResetDisk)),
        SandboxSubcommand::Reset { yes: false } => {
            bail!("pass --yes to wipe the sandbox disk and re-create a fresh instance")
        }
        SandboxSubcommand::Repair => Ok(Some(OperationKind::RepairImage)),
        _ => Ok(None),
    }
}

struct ConfigPatch {
    name: Option<String>,
    network: Option<NetworkChoice>,
    resources: Option<ResourceChoice>,
    cpus: Option<u32>,
    memory_mib: Option<u64>,
    disk_gib: Option<u64>,
    rosetta: Option<bool>,
}

async fn run_status(client: &Client, json: bool) -> Result<()> {
    let mut news = client.watch_sandbox().await?;
    let state = news.next().await.context("daemon closed before sending sandbox state")?;
    print_state(&state, json)
}

async fn run_action(client: &Client, op: OperationKind) -> Result<()> {
    let mut news = client.watch_sandbox().await?;
    let session = news.session();
    let mut conn = client.connection();
    let initial = news.next_or_err().await?.context("daemon closed before sending sandbox state")?;
    let op_id = if op == OperationKind::ResetDisk {
        // Bind reset strictly to the observed generation; `0` means "expect no
        // active generation (empty or missing-metadata recovery)" so a new disk
        // created concurrently is never wiped unconditionally.
        let expected_gen = Some(initial.generation.unwrap_or(0));
        session.action_for_generation(op, expected_gen).await?
    } else {
        session.action(op).await?
    };
    wait_for_operation(&mut news, &mut conn, op_id).await
}

async fn wait_for_operation(news: &mut SandboxNews, conn: &mut ConnectionTold, op_id: u64) -> Result<()> {
    let mut last_label = String::new();
    let mut saw_busy = false;
    let mut lost_deadline =
        matches!(conn.now(), Connection::Lost).then(|| tokio::time::Instant::now() + RECONNECT_GRACE);
    loop {
        let sleep_fut = async {
            match lost_deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            state = news.next_or_err() => {
                let Some(state) = state? else {
                    bail!("connection closed while waiting for sandbox operation {op_id}");
                };
                if matches!(conn.now(), Connection::Serving { .. }) {
                    lost_deadline = None;
                }
                if let Some(done) = process_operation_state(&state, op_id, &mut saw_busy, &mut last_label) {
                    return done;
                }
            }
            changed = conn.next() => match changed {
                Some(Connection::Serving { .. }) => {}
                Some(Connection::Lost) => {
                    lost_deadline.get_or_insert_with(|| tokio::time::Instant::now() + RECONNECT_GRACE);
                }
                None => bail!("connection closed while waiting for sandbox operation {op_id}"),
            },
            () = sleep_fut => {
                bail!("lost connection to daemon while waiting for sandbox operation {op_id}");
            }
        }
    }
}

fn process_operation_state(
    state: &State,
    op_id: u64,
    saw_busy: &mut bool,
    last_label: &mut String,
) -> Option<Result<()>> {
    *saw_busy |= state.busy;
    if let Some(progress) = &state.progress
        && progress.label != *last_label
    {
        *last_label = progress.label.clone();
        eprintln!("sandbox: {last_label}");
    }
    if let Some(done) = check_operation_outcome(state, op_id) {
        return Some(done);
    }
    if *saw_busy && !state.busy {
        return Some(Err(anyhow::anyhow!("sandbox operation {op_id} ended without reporting an outcome")));
    }
    None
}

fn check_operation_outcome(state: &State, op_id: u64) -> Option<Result<()>> {
    let outcome = state.last_operation.as_ref()?;
    if outcome.id == op_id {
        return Some(if outcome.ok {
            print_state(state, false)
        } else {
            Err(anyhow::anyhow!("{}", outcome.error.as_deref().unwrap_or("sandbox operation failed")))
        });
    }
    (outcome.id > op_id).then(|| Err(anyhow::anyhow!("sandbox operation {op_id} was superseded by {}", outcome.id)))
}

async fn run_config(client: &Client, patch: ConfigPatch, json: bool) -> Result<()> {
    let resource_mode = match patch.resources {
        Some(ResourceChoice::Auto) => Some(ResourceMode::Auto),
        Some(ResourceChoice::Manual) => Some(ResourceMode::Manual),
        None if patch.cpus.is_some() || patch.memory_mib.is_some() => Some(ResourceMode::Manual),
        None => None,
    };
    let wire_patch = ProtoPatch {
        enabled: None,
        name: patch.name,
        network: patch.network.map(network_of),
        resource_mode,
        cpus: patch.cpus,
        memory_mib: patch.memory_mib,
        disk_gib: patch.disk_gib,
        rosetta: patch.rosetta,
    };
    let updated = client.sandbox_patch_config(wire_patch).await?;
    print_state(&updated, json)
}

fn network_of(choice: NetworkChoice) -> NetworkMode {
    match choice {
        NetworkChoice::Internet => NetworkMode::Internet,
        NetworkChoice::Offline => NetworkMode::Offline,
        NetworkChoice::Full => NetworkMode::Full,
    }
}

async fn run_mount(client: &Client, action: MountSubcommand, json: bool) -> Result<()> {
    let updated = match action {
        MountSubcommand::Add { path } => {
            let abs = std::fs::canonicalize(&path).unwrap_or(path);
            client.sandbox_add_mount(abs.to_string_lossy().into_owned()).await?
        }
        MountSubcommand::Rm { guest_name } => client.sandbox_remove_mount(guest_name).await?,
    };
    print_state(&updated, json)
}

async fn run_clone(client: &Client, path: &Path, name: Option<String>) -> Result<()> {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let outcome = client.sandbox_clone_project(abs.to_string_lossy().into_owned(), name).await?;
    println!("cloned to {} ({})", outcome.guest_path, outcome.method);
    Ok(())
}

fn print_state(state: &State, json: bool) -> Result<()> {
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
        "restart_needed": state.restart_needed,
        "verified_fingerprint": state.verified_fingerprint,
        "udp_addr": state.udp_addr,
        "busy": state.busy,
        "detail": state.detail,
        "mounts": state.config.mounts.iter().map(|m| serde_json::json!({
            "host_path": m.host_path,
            "guest_name": m.guest_name,
        })).collect::<Vec<_>>(),
        "problems": state.problems,
    });
    println!("{}", serde_json::to_string_pretty(&value)?);
    Ok(())
}

fn print_human(state: &State) {
    println!("sandbox: {} ({})", sanitize_terminal(&state.config.name), phase_word(state.phase));
    if !state.supported && !state.unsupported_reason.is_empty() {
        println!("note:    {}", sanitize_terminal(&state.unsupported_reason));
    }
    if let Some(gen_id) = state.generation {
        println!("gen:     {gen_id}");
    }
    let net_summary = match state.effective_network {
        Some(live) if live != state.config.network => {
            format!("{} (pending: {})", network_word(live), network_word(state.config.network))
        }
        Some(live) => network_word(live).to_string(),
        None => network_word(state.config.network).to_string(),
    };
    let res_summary = format_resource_summary(state);
    println!(
        "policy:  network={} resources={} disk={}GiB rosetta={}",
        net_summary, res_summary, state.config.disk_gib, state.config.rosetta,
    );
    print_optional_fields(state);
    for m in &state.config.mounts {
        println!("mount:   {} -> /workspace/{}", sanitize_terminal(&m.host_path), sanitize_terminal(&m.guest_name));
    }
    for p in &state.problems {
        println!("problem: {}", sanitize_terminal(p));
    }
}

fn format_resource_summary(state: &State) -> String {
    if state.phase == Phase::Running {
        return format_running_resources(state);
    }
    if state.config.resource_mode == ResourceMode::Auto {
        format!("auto (up to {} vCPUs, {}MiB RAM)", state.effective_cpus, state.effective_memory_mib)
    } else {
        format!("manual ({} vCPUs, {}MiB RAM)", state.config.cpus, state.config.memory_mib)
    }
}

fn format_running_resources(state: &State) -> String {
    if state.effective_cpus == 0 || state.effective_memory_mib == 0 {
        return match state.config.resource_mode {
            ResourceMode::Auto => "auto (legacy supervisor)".into(),
            _ => "manual (legacy supervisor)".into(),
        };
    }
    if let Some(target) = state.target_memory_mib {
        let live = format!(
            "auto (up to {} vCPUs, {}MiB RAM, target {}MiB)",
            state.effective_cpus, state.effective_memory_mib, target
        );
        return if state.config.resource_mode == ResourceMode::Auto {
            live
        } else {
            format!("{live} (pending: manual {} vCPUs, {}MiB RAM)", state.config.cpus, state.config.memory_mib)
        };
    }
    let live = format!("manual ({} vCPUs, {}MiB RAM)", state.effective_cpus, state.effective_memory_mib);
    if state.config.resource_mode == ResourceMode::Auto {
        format!("{live} (pending: auto)")
    } else if state.effective_cpus != state.config.cpus || state.effective_memory_mib != state.config.memory_mib {
        format!("{live} (pending: manual {} vCPUs, {}MiB RAM)", state.config.cpus, state.config.memory_mib)
    } else {
        live
    }
}

fn sanitize_terminal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_control() {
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
    fn resource_summary_distinguishes_live_mode_from_pending_config() {
        let manual_to_auto = sample_state(ResourceMode::Auto, None);
        assert_eq!(format_resource_summary(&manual_to_auto), "manual (4 vCPUs, 4096MiB RAM) (pending: auto)");
        let auto_to_manual = sample_state(ResourceMode::Manual, Some(2048));
        assert_eq!(
            format_resource_summary(&auto_to_manual),
            "auto (up to 4 vCPUs, 4096MiB RAM, target 2048MiB) (pending: manual 2 vCPUs, 2048MiB RAM)"
        );
    }
}
