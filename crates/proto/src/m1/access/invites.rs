//! Invites, each way: making one, waiting on it, listing and taking one
//! away; on an invite's channel, each join asked, its answer and end, and
//! how the invite came to let nobody in any more.

use super::super::areas::Taken;
use super::super::checked::{a_fingerprint, maybe_key_of, required};
use super::super::people::{role_of, wire_role};
use super::super::times::{ms_of, seconds_of};
use crate::wire::yori::client::m1 as wire;
use crate::{ClientMsg, InviteEnd, InviteInfo, JoinOutcome, ServerMsg};
use anyhow::Result;
use wire::from_daemon::Message as FromDaemon;
use wire::invite_over::How;
use wire::join_ended::Outcome;
use wire::to_daemon::Message as ToDaemon;

pub(super) fn asked(id: u64, case: ToDaemon) -> Taken<ClientMsg, ToDaemon> {
    let read = match case {
        ToDaemon::Invite(i) => {
            role_of(i.role).map(|role| ClientMsg::Invite { id, session: i.session, role, expires: i.expires })
        }
        ToDaemon::InviteWait(w) => Ok(ClientMsg::InviteWait { id, invite: w.invite }),
        ToDaemon::Invites(_) => Ok(ClientMsg::Invites { id }),
        ToDaemon::InviteRemove(r) => Ok(ClientMsg::InviteRemove { id, invite: r.invite }),
        ToDaemon::ConfirmJoin(c) => Ok(ClientMsg::ConfirmJoin { id, join: c.join, yes: c.yes }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn ask(msg: &ClientMsg) -> Option<ToDaemon> {
    Some(match msg {
        ClientMsg::Invite { session, role, expires, .. } => ToDaemon::Invite(wire::Invite {
            session: session.clone(),
            role: wire_role(*role).into(),
            expires: *expires,
        }),
        ClientMsg::InviteWait { invite, .. } => ToDaemon::InviteWait(wire::InviteWait { invite: *invite }),
        ClientMsg::Invites { .. } => ToDaemon::Invites(wire::Invites {}),
        ClientMsg::InviteRemove { invite, .. } => ToDaemon::InviteRemove(wire::InviteRemove { invite: *invite }),
        ClientMsg::ConfirmJoin { join, yes, .. } => ToDaemon::ConfirmJoin(wire::ConfirmJoin { join: *join, yes: *yes }),
        _ => return None,
    })
}

pub(super) fn told(id: u64, case: FromDaemon) -> Taken<ServerMsg, FromDaemon> {
    let read = match case {
        FromDaemon::Invites(list) => list
            .invites
            .into_iter()
            .map(invite_of)
            .collect::<Result<_>>()
            .map(|invites| ServerMsg::Invites { id, invites }),
        FromDaemon::Inviting(i) => required("the invite", i.invite)
            .and_then(invite_of)
            .map(|invite| ServerMsg::Inviting { id, invite, code: i.code }),
        FromDaemon::JoinAsked(j) => join_asked_of(j),
        FromDaemon::JoinEnded(j) => outcome_of(j.outcome).map(|outcome| ServerMsg::JoinEnded { join: j.join, outcome }),
        FromDaemon::InviteOver(o) => invite_end_of(o.how).map(|how| ServerMsg::InviteOver { how }),
        other => return Taken::Not(other),
    };
    Taken::Mine(read)
}

pub(super) fn tell(msg: &ServerMsg) -> Option<FromDaemon> {
    Some(match msg {
        ServerMsg::Invites { invites, .. } => {
            FromDaemon::Invites(wire::InviteList { invites: invites.iter().map(wire_invite).collect() })
        }
        ServerMsg::Inviting { invite, code, .. } => {
            FromDaemon::Inviting(wire::Inviting { invite: Some(wire_invite(invite)), code: code.clone() })
        }
        ServerMsg::JoinAsked { join, name, fingerprint, code, key } => FromDaemon::JoinAsked(wire::JoinAsked {
            join: *join,
            name: name.clone(),
            fingerprint: fingerprint.0.to_vec(),
            code: code.clone(),
            key: key.map(|k| k.to_vec()),
        }),
        ServerMsg::JoinEnded { join, outcome } => {
            FromDaemon::JoinEnded(wire::JoinEnded { join: *join, outcome: Some(wire_outcome(outcome)) })
        }
        ServerMsg::InviteOver { how } => FromDaemon::InviteOver(wire::InviteOver { how: Some(wire_invite_end(how)) }),
        _ => return None,
    })
}

fn invite_of(i: wire::InviteInfo) -> Result<InviteInfo> {
    Ok(InviteInfo {
        id: i.id,
        session: i.session,
        session_name: i.session_name,
        role: role_of(i.role)?,
        expires: seconds_of(i.expires_ms),
        uses: i.uses,
        failures: i.failures,
        waiting: i.waiting,
        expires_in: i.expires_in,
        anywhere: i.anywhere,
    })
}

fn wire_invite(i: &InviteInfo) -> wire::InviteInfo {
    wire::InviteInfo {
        id: i.id,
        session: i.session,
        session_name: i.session_name.clone(),
        role: wire_role(i.role).into(),
        expires_ms: ms_of(i.expires),
        uses: i.uses,
        failures: i.failures,
        waiting: i.waiting,
        expires_in: i.expires_in,
        anywhere: i.anywhere.clone(),
    }
}

fn join_asked_of(j: wire::JoinAsked) -> Result<ServerMsg> {
    Ok(ServerMsg::JoinAsked {
        join: j.join,
        name: j.name,
        fingerprint: a_fingerprint(j.fingerprint)?,
        code: j.code,
        key: maybe_key_of("the joiner's key", j.key)?,
    })
}

fn outcome_of(outcome: Option<Outcome>) -> Result<JoinOutcome> {
    Ok(match required("how the join ended", outcome)? {
        Outcome::LetIn(_) => JoinOutcome::LetIn,
        Outcome::Refused(why) => JoinOutcome::Refused(why),
    })
}

fn wire_outcome(outcome: &JoinOutcome) -> Outcome {
    match outcome {
        JoinOutcome::LetIn => Outcome::LetIn(wire::join_ended::LetIn {}),
        JoinOutcome::Refused(why) => Outcome::Refused(why.clone()),
    }
}

pub(in crate::m1) fn invite_end_of(how: Option<How>) -> Result<InviteEnd> {
    Ok(match required("how the invite ended", how)? {
        How::UsedBy(by) => InviteEnd::Used { by },
        How::Expired(_) => InviteEnd::Expired,
        How::Revoked(_) => InviteEnd::Revoked,
        How::Failed(_) => InviteEnd::Failed,
        How::SessionEnded(_) => InviteEnd::SessionEnded,
    })
}

pub(in crate::m1) fn wire_invite_end(how: &InviteEnd) -> How {
    use wire::invite_over::{Expired, Failed, Revoked, SessionEnded};
    match how {
        InviteEnd::Used { by } => How::UsedBy(by.clone()),
        InviteEnd::Expired => How::Expired(Expired {}),
        InviteEnd::Revoked => How::Revoked(Revoked {}),
        InviteEnd::Failed => How::Failed(Failed {}),
        InviteEnd::SessionEnded => How::SessionEnded(SessionEnded {}),
    }
}
