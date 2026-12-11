//! The answers any request may have, each way: done, failed in the
//! daemon's words, or refused as a value the client words.

use super::areas::{Area, Taken};
use super::checked::required;
use super::people::{person_of, watcher_of, wire_person, wire_watcher};
use crate::utf8_bytes::text_of_bytes;
use crate::wire::yori::client::m1 as wire;
use crate::{Refusal, ServerMsg};
use anyhow::Result;
use wire::from_daemon::Message as FromDaemon;
use wire::refusal::Why;

/// A client sends none of these.
pub(super) const AREA: Area = Area {
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries { requests: &[], to_clients: &["Done", "Error", "Refused"] },
    ..Area::BARE
};

fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Done(_) => Ok(ServerMsg::Done { id }),
        // Id 0 answers no request: a notice.
        FromDaemon::Error(e) => Ok(ServerMsg::Error { id: (id != 0).then_some(id), message: e.message }),
        FromDaemon::Refusal(r) => refusal_of(r).map(|refusal| ServerMsg::Refused { id, refusal }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Done { .. } => FromDaemon::Done(wire::Done {}),
        ServerMsg::Error { message, .. } => FromDaemon::Error(wire::Error { message: message.clone() }),
        ServerMsg::Refused { refusal, .. } => FromDaemon::Refusal(wire_refusal(refusal)),
        _ => return None,
    })
}

fn refusal_of(refusal: wire::Refusal) -> Result<Refusal> {
    Ok(match required("the refusal's reason", refusal.why)? {
        Why::NotNow(n) => Refusal::NotNow { by: person_of(required("who said not now", n.by)?)?, seconds: n.seconds },
        Why::NotFound(_) => Refusal::NotFound,
        Why::NotAllowed(_) => Refusal::NotAllowed,
        Why::DrivenBy(d) => Refusal::DrivenBy { by: person_of(required("who drives", d.by)?)? },
        Why::Busy(_) => Refusal::Busy,
        Why::Ended(_) => Refusal::Ended,
        Why::InputStopped(_) => Refusal::InputStopped,
        Why::NotInTerminal(_) => Refusal::NotInTerminal,
        Why::TooManyHelpers(t) => Refusal::TooManyHelpers { most: t.most },
        Why::Watched(w) => Refusal::Watched { people: w.people.into_iter().map(watcher_of).collect::<Result<_>>()? },
        Why::NotThere(n) => Refusal::NotThere { path: text_of_bytes("the path not there", n.path)? },
        Why::Unreachable(_) => Refusal::Unreachable,
    })
}

fn wire_refusal(refusal: &Refusal) -> wire::Refusal {
    let nothing = wire::Nothing {};
    let why = match refusal {
        Refusal::NotNow { by, seconds } => {
            Why::NotNow(wire::refusal::NotNow { by: Some(wire_person(by)), seconds: *seconds })
        }
        Refusal::NotFound => Why::NotFound(nothing),
        Refusal::NotAllowed => Why::NotAllowed(nothing),
        Refusal::DrivenBy { by } => Why::DrivenBy(wire::refusal::DrivenBy { by: Some(wire_person(by)) }),
        Refusal::Busy => Why::Busy(nothing),
        Refusal::Ended => Why::Ended(nothing),
        Refusal::InputStopped => Why::InputStopped(nothing),
        Refusal::NotInTerminal => Why::NotInTerminal(nothing),
        Refusal::TooManyHelpers { most } => Why::TooManyHelpers(wire::refusal::TooManyHelpers { most: *most }),
        Refusal::Watched { people } => {
            Why::Watched(wire::refusal::Watched { people: people.iter().map(wire_watcher).collect() })
        }
        Refusal::NotThere { path } => Why::NotThere(wire::refusal::NotThere { path: path.as_bytes().to_vec() }),
        Refusal::Unreachable => Why::Unreachable(nothing),
    };
    wire::Refusal { why: Some(why) }
}
