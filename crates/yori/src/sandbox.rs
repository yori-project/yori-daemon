//! Implementation of `yori sandbox` subcommands talking to the local daemon
//! via `yori-client`.

use crate::cli::{MountSubcommand, NetworkChoice, ResourceChoice, SandboxArgs, SandboxSubcommand};
use crate::sandbox_display::print_state;
use anyhow::{Context as _, Result, bail};
use std::path::Path;
use std::time::Duration;
use yori_client::sandbox::{ConfigPatch as ProtoPatch, NetworkMode, OperationKind, ResourceMode, State};
use yori_client::{Client, Connection, ConnectionTold, SandboxNews};

const RECONNECT_GRACE: Duration = Duration::from_secs(5);

pub async fn run(args: SandboxArgs, dials: &yori_client::Dials) -> Result<()> {
    let client = Client::connect_with(crate::attach::options(dials)?).await?;
    if let Some((op, all_generations)) = lifecycle_op(&args.action)? {
        return run_action(&client, op, all_generations).await;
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

fn lifecycle_op(action: &SandboxSubcommand) -> Result<Option<(OperationKind, bool)>> {
    match action {
        SandboxSubcommand::Start => Ok(Some((OperationKind::Start, false))),
        SandboxSubcommand::Stop => Ok(Some((OperationKind::Stop, false))),
        SandboxSubcommand::Restart => Ok(Some((OperationKind::Restart, false))),
        SandboxSubcommand::Reset { yes: true, all_generations } => {
            Ok(Some((OperationKind::ResetDisk, *all_generations)))
        }
        SandboxSubcommand::Reset { yes: false, .. } => {
            bail!("pass --yes to wipe the sandbox disk and re-create a fresh instance")
        }
        SandboxSubcommand::Repair => Ok(Some((OperationKind::RepairImage, false))),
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

async fn run_action(client: &Client, op: OperationKind, all_generations: bool) -> Result<()> {
    let mut news = client.watch_sandbox().await?;
    let session = news.session();
    let mut conn = client.connection();
    let initial = news.next_or_err().await?.context("daemon closed before sending sandbox state")?;
    let op_id = if op == OperationKind::ResetDisk {
        if all_generations {
            session.reset_all_generations().await?
        } else {
            session.action_for_generation(op, Some(initial.generation.unwrap_or(0))).await?
        }
    } else {
        session.action(op).await?
    };
    wait_for_operation(&mut news, &mut conn, op_id).await
}

async fn wait_for_operation(news: &mut SandboxNews, conn: &mut ConnectionTold, op_id: u64) -> Result<()> {
    let mut last_label = String::new();
    let mut saw_busy = false;
    let initial_nth = match conn.now() {
        Connection::Serving { nth } => Some(nth),
        Connection::Lost => None,
    };
    let mut reconnected = initial_nth.is_none();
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
                note_connection_state(conn.now(), initial_nth, &mut reconnected, &mut lost_deadline);
                if let Some(done) = process_operation_state(&state, op_id, &mut saw_busy, reconnected, &mut last_label) {
                    return done;
                }
            }
            changed = conn.next() => match changed {
                Some(c) => note_connection_state(c, initial_nth, &mut reconnected, &mut lost_deadline),
                None => bail!("connection closed while waiting for sandbox operation {op_id}"),
            },
            () = sleep_fut => {
                bail!("lost connection to daemon while waiting for sandbox operation {op_id}");
            }
        }
    }
}

fn note_connection_state(
    conn: Connection,
    initial_nth: Option<u64>,
    reconnected: &mut bool,
    lost_deadline: &mut Option<tokio::time::Instant>,
) {
    match conn {
        Connection::Serving { nth } => {
            *lost_deadline = None;
            *reconnected |= Some(nth) != initial_nth;
        }
        Connection::Lost => {
            *reconnected = true;
            lost_deadline.get_or_insert_with(|| tokio::time::Instant::now() + RECONNECT_GRACE);
        }
    }
}

fn process_operation_state(
    state: &State,
    op_id: u64,
    saw_busy: &mut bool,
    reconnected: bool,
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
    let active_matches = state.active_operation.is_some_and(|op| op.id == op_id);
    if !state.busy && (*saw_busy || (reconnected && !active_matches)) {
        return Some(Err(anyhow::anyhow!(
            "sandbox operation {op_id} was interrupted or ended without reporting an outcome"
        )));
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
            client.sandbox_add_mount(utf8_path(&abs)?).await?
        }
        MountSubcommand::Rm { guest_name } => client.sandbox_remove_mount(guest_name).await?,
    };
    print_state(&updated, json)
}

async fn run_clone(client: &Client, path: &Path, name: Option<String>) -> Result<()> {
    let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let outcome = client.sandbox_clone_project(utf8_path(&abs)?, name).await?;
    println!("cloned to {} ({})", outcome.guest_path, outcome.method);
    Ok(())
}

fn utf8_path(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("selected path is not valid UTF-8 and cannot be sent to the sandbox daemon"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::utf8_path;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    #[test]
    fn utf8_path_rejects_non_utf8_bytes_instead_of_rewriting_them() {
        assert!(utf8_path(Path::new(OsStr::from_bytes(b"/tmp/proj-\xff"))).is_err());
        assert_eq!(utf8_path(Path::new("/tmp/proj")).unwrap(), "/tmp/proj");
    }
}
