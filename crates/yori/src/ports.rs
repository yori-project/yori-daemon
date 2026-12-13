//! `yori ports`: the TCP ports each terminal's programs listen on, as a
//! machine's daemon tells an Owner of the machine; with `--all`, every
//! port the user's programs there listen on, looked up when asked. Asked
//! through the client crate, as the app asks.

use crate::machines::Target;
use anyhow::Result;
use yori_client::{Port, Session};

/// `yori ports`: on this machine, or the one `machine` names.
pub(crate) async fn ports(machine: Option<&str>, all: bool, dials: &yori_client::Dials) -> Result<()> {
    let client = crate::attach::client_of(&Target::of(machine).await?, dials).await?;
    let lines = if all { every_port(&client.ports().await?) } else { terminals_ports(&client.sessions_now()) };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// Every port the user's programs listen on, one a line; or why there are
/// none.
fn every_port(ports: &[Port]) -> Vec<String> {
    if ports.is_empty() {
        return vec!["no program of yours listens on a TCP port there".into()];
    }
    ports.iter().map(Port::to_string).collect()
}

/// Each port a terminal's programs listen on, a line each, with the
/// terminal's address first (`api/1  127.0.0.1:5173`); or why there are
/// none: the daemon tells them to an Owner of the machine only.
fn terminals_ports(sessions: &[Session]) -> Vec<String> {
    let lines: Vec<String> = sessions
        .iter()
        .flat_map(|s| {
            s.terminals.iter().flat_map(move |t| t.ports.iter().map(move |p| format!("{}/{}\t{p}", s.name, t.name)))
        })
        .collect();
    if lines.is_empty() {
        return vec!["no terminal's programs listen on a TCP port (only an owner of the machine is told them)".into()];
    }
    lines
}

#[cfg(test)]
mod tests;
