//! `yori ports`: the TCP ports each terminal's programs listen on, as a
//! machine's daemon tells an Owner of the machine; with `--all`, every
//! port the user's programs there listen on, looked up when asked.

use crate::Conn;
use crate::ls::list;
use crate::machines::Target;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, Port, ServerMsg, SessionInfo, capability};

/// `yori ports`: on this machine, or the one `machine` names.
pub(crate) async fn ports(machine: Option<&str>, all: bool, dials: &yori_client::Dials) -> Result<()> {
    let mut conn = Target::of(machine).await?.connect(dials).await?;
    if !conn.capabilities.iter().any(|c| c == capability::PORTS) {
        bail!("the daemon there doesn't tell ports: it is of an older release (`yori update` updates it)");
    }
    let lines = if all { every_port(&mut conn).await? } else { terminals_ports(&list(&mut conn).await?) };
    for line in lines {
        println!("{line}");
    }
    Ok(())
}

/// Every port the user's programs listen on, one a line; or why there are
/// none.
async fn every_port(conn: &mut Conn) -> Result<Vec<String>> {
    let ports = match conn.request(|id| ClientMsg::Ports { id }).await? {
        ServerMsg::PortList { ports, .. } => ports,
        other => bail!("unexpected reply {other:?}"),
    };
    if ports.is_empty() {
        return Ok(vec!["no program of yours listens on a TCP port there".into()]);
    }
    Ok(ports.iter().map(Port::to_string).collect())
}

/// Each port a terminal's programs listen on, a line each, with the
/// terminal's address first (`api/1  127.0.0.1:5173`); or why there are
/// none: the daemon tells them to an Owner of the machine only.
fn terminals_ports(sessions: &[SessionInfo]) -> Vec<String> {
    let lines: Vec<String> = sessions
        .iter()
        .flat_map(|s| {
            s.terminals.iter().flat_map(move |t| t.ports.iter().map(move |p| format!("{}\t{p}", t.address(&s.name))))
        })
        .collect();
    if lines.is_empty() {
        return vec!["no terminal's programs listen on a TCP port (only an owner of the machine is told them)".into()];
    }
    lines
}

#[cfg(test)]
mod tests;
