//! A member leaving a session for good, each way.

use super::areas::{Area, Taken};
use crate::ClientMsg;
use crate::wire::yori::client::m1 as wire;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &["LeaveForGood"], to_clients: &[] },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    match case {
        ToDaemon::LeaveForGood(l) => Taken::Mine(Ok(ClientMsg::LeaveForGood { id, session: l.session })),
        other => Taken::Not(other),
    }
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    match msg {
        ClientMsg::LeaveForGood { session, .. } => {
            Some(ToDaemon::LeaveForGood(wire::LeaveForGood { session: session.clone() }))
        }
        _ => None,
    }
}
