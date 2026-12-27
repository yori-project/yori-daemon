//! Control of a terminal, each way (D26): asking for it, giving and handing
//! it back up; who is there, asks and how they end, how control moved and
//! the notices about this connection's input down.

use super::areas::{Area, Taken};
use super::checked::{fingerprint_bytes, fingerprint_of, required, u16_of};
use super::people::{maybe_person_of, person_of, role_of, wire_person, wire_role};
use crate::wire::yori::client::m1 as wire;
use crate::{AskOutcome, ClientMsg, ControlHow, ControlMove, Notice, Presence, Present, ServerMsg};
use anyhow::Result;
use wire::ask_outcome::Outcome;
use wire::control_how::How;
use wire::from_daemon::Message as FromDaemon;
use wire::notice::Notice as Told;
use wire::to_daemon::Message as ToDaemon;

pub(super) const AREA: Area = Area {
    asked,
    ask,
    told,
    tell,
    #[cfg(test)]
    carries: super::areas::Carries {
        requests: &["TakeControl", "ReleaseControl", "GiveControl", "TurnDown", "CancelAsk", "AskControl", "HandBack"],
        to_clients: &["Presence", "ControlRequested", "AskEnded", "AskWithdrawn", "ControlMoved", "Notice"],
    },
    ..Area::BARE
};

fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::TakeControl(_) => ClientMsg::TakeControl { id },
        ToDaemon::ReleaseControl(_) => ClientMsg::ReleaseControl { id },
        ToDaemon::GiveControl(g) => ClientMsg::GiveControl { id, to: g.to },
        ToDaemon::TurnDown(t) => ClientMsg::TurnDown { id, by: t.by },
        ToDaemon::CancelAsk(_) => ClientMsg::CancelAsk { id },
        ToDaemon::AskControl(_) => ClientMsg::AskControl { id },
        ToDaemon::HandBack(_) => ClientMsg::HandBack { id },
        other => return Taken::Not(other),
    };
    Taken::Mine(Ok(read))
}

fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::TakeControl { .. } => ToDaemon::TakeControl(wire::TakeControl {}),
        ClientMsg::ReleaseControl { .. } => ToDaemon::ReleaseControl(wire::ReleaseControl {}),
        ClientMsg::GiveControl { to, .. } => ToDaemon::GiveControl(wire::GiveControl { to: *to }),
        ClientMsg::TurnDown { by, .. } => ToDaemon::TurnDown(wire::TurnDown { by: *by }),
        ClientMsg::CancelAsk { .. } => ToDaemon::CancelAsk(wire::CancelAsk {}),
        ClientMsg::AskControl { .. } => ToDaemon::AskControl(wire::AskControl {}),
        ClientMsg::HandBack { .. } => ToDaemon::HandBack(wire::HandBack {}),
        _ => return None,
    })
}

fn told(_: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Presence(p) => presence_of(p).map(ServerMsg::Presence),
        FromDaemon::ControlRequested(c) => Ok(ServerMsg::ControlRequested { by: c.by }),
        FromDaemon::AskEnded(a) => outcome_of(a.outcome).map(|outcome| ServerMsg::AskEnded { outcome }),
        FromDaemon::AskWithdrawn(a) => {
            outcome_of(a.outcome).map(|outcome| ServerMsg::AskWithdrawn { by: a.by, outcome })
        }
        FromDaemon::ControlMoved(m) => control_move_of(m).map(ServerMsg::ControlMoved),
        FromDaemon::Notice(n) => notice_of(n).map(ServerMsg::Notice),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Presence(p) => FromDaemon::Presence(wire_presence(p)),
        ServerMsg::ControlRequested { by } => FromDaemon::ControlRequested(wire::ControlRequested { by: *by }),
        ServerMsg::AskEnded { outcome } => {
            FromDaemon::AskEnded(wire::AskEnded { outcome: Some(wire_outcome(outcome)) })
        }
        ServerMsg::AskWithdrawn { by, outcome } => {
            FromDaemon::AskWithdrawn(wire::AskWithdrawn { by: *by, outcome: Some(wire_outcome(outcome)) })
        }
        ServerMsg::ControlMoved(m) => FromDaemon::ControlMoved(wire_control_move(m)),
        ServerMsg::Notice(n) => FromDaemon::Notice(wire_notice(n)),
        _ => return None,
    })
}

fn presence_of(p: wire::Presence) -> Result<Presence> {
    Ok(Presence {
        members: p.members.into_iter().map(present_of).collect::<Result<_>>()?,
        driver: p.driver,
        cols: u16_of("cols", p.cols)?,
        rows: u16_of("rows", p.rows)?,
    })
}

fn present_of(p: wire::Present) -> Result<Present> {
    Ok(Present {
        id: p.id,
        name: p.name,
        fingerprint: fingerprint_of(p.fingerprint)?,
        role: role_of(p.role)?,
        watching: p.watching,
        driving: p.driving,
        looking: p.looking,
        asking: p.asking,
        you: p.you,
        ask_order: p.ask_order,
        mic: p.mic,
    })
}

fn wire_presence(p: &Presence) -> wire::Presence {
    let present = |m: &Present| wire::Present {
        id: m.id,
        name: m.name.clone(),
        fingerprint: fingerprint_bytes(&m.fingerprint),
        role: wire_role(m.role).into(),
        watching: m.watching,
        driving: m.driving,
        looking: m.looking,
        asking: m.asking,
        you: m.you,
        ask_order: m.ask_order,
        mic: m.mic,
    };
    wire::Presence {
        members: p.members.iter().map(present).collect(),
        driver: p.driver,
        cols: p.cols.into(),
        rows: p.rows.into(),
    }
}

fn outcome_of(outcome: Option<wire::AskOutcome>) -> Result<AskOutcome> {
    Ok(match required("how the ask ended", outcome.and_then(|o| o.outcome))? {
        Outcome::Handed(_) => AskOutcome::Handed,
        Outcome::TurnedDown(t) => AskOutcome::TurnedDown { by: maybe_person_of(t.by)? },
        Outcome::Cancelled(_) => AskOutcome::Cancelled,
        Outcome::Moved(to) => AskOutcome::Moved { to },
        Outcome::Unanswered(_) => AskOutcome::Unanswered,
        Outcome::Ended(_) => AskOutcome::Ended,
    })
}

fn wire_outcome(outcome: &AskOutcome) -> wire::AskOutcome {
    let nothing = wire::Nothing {};
    let outcome = match outcome {
        AskOutcome::Handed => Outcome::Handed(nothing),
        AskOutcome::TurnedDown { by } => {
            Outcome::TurnedDown(wire::ask_outcome::TurnedDown { by: by.as_ref().map(wire_person) })
        }
        AskOutcome::Cancelled => Outcome::Cancelled(nothing),
        AskOutcome::Moved { to } => Outcome::Moved(*to),
        AskOutcome::Unanswered => Outcome::Unanswered(nothing),
        AskOutcome::Ended => Outcome::Ended(nothing),
    };
    wire::AskOutcome { outcome: Some(outcome) }
}

pub(super) fn control_move_of(m: wire::ControlMoved) -> Result<ControlMove> {
    let how = required("how control moved", m.how.and_then(|h| h.how))?;
    Ok(ControlMove { from: maybe_person_of(m.from)?, to: maybe_person_of(m.to)?, how: how_of(how)? })
}

fn how_of(how: How) -> Result<ControlHow> {
    let by = |b: wire::control_how::By| person_of(required("who moved control", b.by)?);
    Ok(match how {
        How::Took(_) => ControlHow::Took,
        How::Handed(b) => ControlHow::Handed { by: by(b)? },
        How::HandedBack(_) => ControlHow::HandedBack,
        How::FirstKey(_) => ControlHow::FirstKey,
        How::Attached(_) => ControlHow::Attached,
        How::Released(_) => ControlHow::Released,
        How::DriverLeft(_) => ControlHow::DriverLeft,
        How::Lowered(l) => ControlHow::Lowered { by: maybe_person_of(l.by)?, owner: l.owner },
        How::Ended(_) => ControlHow::Ended,
        How::TakenPrivate(b) => ControlHow::TakenPrivate { by: by(b)? },
    })
}

pub(super) fn wire_control_move(m: &ControlMove) -> wire::ControlMoved {
    let nothing = wire::Nothing {};
    let by = |p| wire::control_how::By { by: Some(wire_person(p)) };
    let how = match &m.how {
        ControlHow::Took => How::Took(nothing),
        ControlHow::Handed { by: p } => How::Handed(by(p)),
        ControlHow::HandedBack => How::HandedBack(nothing),
        ControlHow::FirstKey => How::FirstKey(nothing),
        ControlHow::Attached => How::Attached(nothing),
        ControlHow::Released => How::Released(nothing),
        ControlHow::DriverLeft => How::DriverLeft(nothing),
        ControlHow::Lowered { by, owner } => {
            How::Lowered(wire::control_how::Lowered { by: by.as_ref().map(wire_person), owner: *owner })
        }
        ControlHow::Ended => How::Ended(nothing),
        ControlHow::TakenPrivate { by: p } => How::TakenPrivate(by(p)),
    };
    wire::ControlMoved {
        from: m.from.as_ref().map(wire_person),
        to: m.to.as_ref().map(wire_person),
        how: Some(wire::ControlHow { how: Some(how) }),
    }
}

fn notice_of(n: wire::Notice) -> Result<Notice> {
    Ok(match required("the notice", n.notice)? {
        Told::KeysGoNowhere(k) => Notice::KeysGoNowhere { driver: maybe_person_of(k.driver)? },
        Told::InputStopped(_) => Notice::InputStopped,
        Told::InputTakenAgain(_) => Notice::InputTakenAgain,
        Told::InputRefusedOnce(_) => Notice::InputRefusedOnce,
    })
}

fn wire_notice(n: &Notice) -> wire::Notice {
    let nothing = wire::Nothing {};
    let notice = match n {
        Notice::KeysGoNowhere { driver } => {
            Told::KeysGoNowhere(wire::notice::KeysGoNowhere { driver: driver.as_ref().map(wire_person) })
        }
        Notice::InputStopped => Told::InputStopped(nothing),
        Notice::InputTakenAgain => Told::InputTakenAgain(nothing),
        Notice::InputRefusedOnce => Told::InputRefusedOnce(nothing),
    };
    wire::Notice { notice: Some(notice) }
}
