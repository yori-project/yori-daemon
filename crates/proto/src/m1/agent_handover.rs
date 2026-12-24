//! Checked handover wire boundaries, including diagnostics-safe brief parsing.

mod values;

use super::areas::{Area, Taken};
use crate::agent_handover::{Ask, Paste, Reply, ReviewedBrief, Start};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg};
use anyhow::Result;
use values::{address, failure, required, source, target, wire_address, wire_source, wire_target};
use wire::from_daemon::Message as From;
use wire::to_daemon::Message as To;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["AgentHandover"], to_clients: &["AgentHandover"] },
    ..Area::BARE
};

fn asked(id: u64, message: To) -> Taken<ClientMsg, To> {
    let read = match message {
        To::ObserveHandoverSource(observe) => required(observe.source).and_then(address).map(Ask::Observe),
        To::StartHandover(start) => start_of(start).map(Ask::Start),
        To::PasteHandover(paste) => paste_of(paste).map(Ask::Paste),
        other => return Taken::Not(other),
    };
    Taken::Mine(read.map(|ask| ClientMsg::AgentHandover { id, ask }))
}

fn start_of(start: wire::StartHandover) -> Result<Start> {
    let command = required(start.command)?;
    let executable = String::from_utf8(command.executable).map_err(|_| failure())?;
    let command = crate::agent_handover::Command::new(executable, command.arguments).map_err(|_| failure())?;
    let cols = u16::try_from(start.cols).map_err(|_| failure())?;
    let rows = u16::try_from(start.rows).map_err(|_| failure())?;
    anyhow::ensure!(cols > 0 && rows > 0, "invalid checked handover request");
    Ok(Start { source: source(required(start.source)?)?, command, cols, rows, keep: start.keep })
}

fn paste_of(paste: wire::PasteHandover) -> Result<Paste> {
    Ok(Paste {
        target: target(required(paste.target)?)?,
        brief: ReviewedBrief::new(paste.brief).map_err(|_| failure())?,
    })
}

fn ask(message: &ClientMsg) -> Option<To> {
    let ClientMsg::AgentHandover { ask, .. } = message else { return None };
    Some(match ask {
        Ask::Observe(source) => {
            To::ObserveHandoverSource(wire::ObserveHandoverSource { source: Some(wire_address(source)) })
        }
        Ask::Start(start) => To::StartHandover(wire::StartHandover {
            source: Some(wire_source(&start.source)),
            command: Some(wire::HandoverCommand {
                executable: start.command.executable().as_bytes().to_vec(),
                arguments: start.command.arguments().to_vec(),
            }),
            cols: start.cols.into(),
            rows: start.rows.into(),
            keep: start.keep,
        }),
        Ask::Paste(paste) => To::PasteHandover(wire::PasteHandover {
            target: Some(wire_target(&paste.target)),
            brief: paste.brief.as_str().into(),
        }),
    })
}

fn told(id: u64, message: From) -> Taken<ServerMsg, From> {
    let read = match message {
        From::HandoverSource(observation) => source(observation).map(Reply::Source),
        From::HandoverStarted(started) => required(started.target).and_then(target).map(Reply::Started),
        From::HandoverStartUncertain(_) => Ok(Reply::StartUncertain),
        From::HandoverPasted(pasted) => {
            receipt(pasted.bytes_written).map(|bytes_written| Reply::Pasted { bytes_written })
        }
        From::HandoverRefused(refused) => Ok(Reply::Refused(values::refusal(refused.reason))),
        From::HandoverPasteIncomplete(incomplete) => {
            incomplete.bytes_written.map(receipt).transpose().map(|bytes_written| Reply::Incomplete { bytes_written })
        }
        other => return Taken::Not(other),
    };
    Taken::Mine(read.map(|reply| ServerMsg::AgentHandover { id, reply }))
}

fn tell(message: &ServerMsg) -> Option<From> {
    let ServerMsg::AgentHandover { reply, .. } = message else { return None };
    Some(match reply {
        Reply::Source(source) => From::HandoverSource(wire_source(source)),
        Reply::Started(target) => From::HandoverStarted(wire::HandoverStarted { target: Some(wire_target(target)) }),
        Reply::StartUncertain => From::HandoverStartUncertain(wire::HandoverStartUncertain {}),
        Reply::Pasted { bytes_written } => From::HandoverPasted(wire::HandoverPasted { bytes_written: *bytes_written }),
        Reply::Refused(reason) => From::HandoverRefused(wire::HandoverRefused { reason: *reason as i32 }),
        Reply::Incomplete { bytes_written } => {
            From::HandoverPasteIncomplete(wire::HandoverPasteIncomplete { bytes_written: *bytes_written })
        }
    })
}

fn receipt(bytes_written: u32) -> Result<u32> {
    anyhow::ensure!(bytes_written <= 64 << 10, "invalid checked handover receipt");
    Ok(bytes_written)
}

#[cfg(test)]
mod tests;
