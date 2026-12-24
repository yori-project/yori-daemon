//! Updates, each way: updating a machine through its daemon, how its last
//! update went, the newest signed release its daemon knows of, and the machine's
//! usage ID and system.

use super::areas::{Area, Taken};
use super::checked::required;
use super::times::{ms_of, seconds_of};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, ServerMsg, System, UpdateEnd, UpdateReport, UsageId};
use anyhow::Result;
use wire::from_daemon::Message as FromDaemon;
use wire::to_daemon::Message as ToDaemon;
use wire::update_end::End;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["Update", "LastUpdate", "UsageId"],
        to_clients: &["LastUpdate", "Release", "UsageId"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    Taken::Mine(Ok(match case {
        ToDaemon::Update(u) => ClientMsg::Update { id, version: u.version },
        ToDaemon::LastUpdate(_) => ClientMsg::LastUpdate { id },
        ToDaemon::GetUsageId(_) => ClientMsg::UsageId { id },
        other => return Taken::Not(other),
    }))
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Update { version, .. } => ToDaemon::Update(wire::Update { version: version.clone() }),
        ClientMsg::LastUpdate { .. } => ToDaemon::LastUpdate(wire::LastUpdate {}),
        ClientMsg::UsageId { .. } => ToDaemon::GetUsageId(wire::GetUsageId {}),
        _ => return None,
    })
}

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::LastUpdate(l) => {
            l.update.map(report_of).transpose().map(|update| ServerMsg::LastUpdate { id, update })
        }
        FromDaemon::Release(r) => Ok(ServerMsg::Release { latest: r.latest }),
        FromDaemon::UsageId(r) => {
            let usage_id = r.id.and_then(|bytes| Some(UsageId(bytes.as_slice().try_into().ok()?)));
            let system = r.system.and_then(|word| System::from_word(&word));
            Ok(ServerMsg::UsageId { id, usage_id, system })
        }
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn report_of(r: wire::UpdateReport) -> Result<UpdateReport> {
    let ended = r.ended.map(|e| required("how the update ended", e.end)).transpose()?.map(|end| match end {
        End::Updated(version) => UpdateEnd::Updated { version },
        End::Failed(why) => UpdateEnd::Failed { why },
    });
    Ok(UpdateReport { asked: r.asked, started: seconds_of(r.started), ended })
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::LastUpdate { update, .. } => {
            FromDaemon::LastUpdate(wire::LastUpdateReport { update: update.as_ref().map(wire_report) })
        }
        ServerMsg::Release { latest } => FromDaemon::Release(wire::LatestRelease { latest: latest.clone() }),
        ServerMsg::UsageId { usage_id, system, .. } => FromDaemon::UsageId(wire::UsageIdReport {
            id: usage_id.map(|usage_id| usage_id.0.into()),
            system: system.map(|system| system.word().into()),
        }),
        _ => return None,
    })
}

fn wire_report(r: &UpdateReport) -> wire::UpdateReport {
    let ended = r.ended.as_ref().map(|end| {
        let end = match end {
            UpdateEnd::Updated { version } => End::Updated(version.clone()),
            UpdateEnd::Failed { why } => End::Failed(why.clone()),
        };
        wire::UpdateEnd { end: Some(end) }
    });
    wire::UpdateReport { asked: r.asked.clone(), started: ms_of(r.started), ended }
}
