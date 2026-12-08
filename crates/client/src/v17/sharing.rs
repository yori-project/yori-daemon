//! Invites, joining and who may connect, on protocol version 19: what
//! [`crate::Client::invite`], `invites`, `revoke`, `trust`, `set_role`,
//! `untrust` and [`crate::Client::join`] ask the daemon.

use super::link::{Link, Waiter};
use super::{Core, role};
use crate::reach::joining::JoinAt;
use crate::sharing::{
    Invite, InviteEnd, InviteEvent, InviteId, JoinId, Trusted, TrustedDevice, TrustedMember, Untrusting,
};
use crate::{Error, Fingerprint, GivenSession, Role, SessionId, TerminalId};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, oneshot};
use yori_net::join::Joining;
use yori_proto::relay::RelayAsk;
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// An invite's channel, just opened: what `Inviting` said, and where the
/// reader sends what comes on it from now on.
pub(crate) struct InviteOpening {
    pub channel: u16,
    pub invite: proto::InviteInfo,
    pub code: Option<String>,
    pub inbox: mpsc::UnboundedReceiver<ServerMsg>,
}

/// What an invitation's task is asked to do.
pub(crate) enum Confirm {
    Join { join: u64, yes: bool },
}

pub(crate) fn when(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

pub(crate) fn invite(i: &proto::InviteInfo) -> Invite {
    Invite {
        id: InviteId(i.id),
        session: SessionId::new(proto::id_address(i.session)),
        session_name: i.session_name.clone(),
        role: role(i.role),
        // The daemon's own time left, from 20, so a countdown here needs
        // nothing of this machine's clock but its pace;
        // from an older daemon, its clock's time.
        expires: match i.expires_in {
            Some(left) => std::time::SystemTime::now() + std::time::Duration::from_secs(u64::from(left)),
            None => when(i.expires),
        },
        uses: i.uses,
        waiting: i.waiting,
        anywhere: i.anywhere.clone(),
    }
}

fn proto_role(r: Role) -> Result<proto::Role, Error> {
    match r {
        Role::Viewer => Ok(proto::Role::Viewer),
        Role::Editor => Ok(proto::Role::Editor),
        Role::Owner => Err(Error::NotAnswered("an invite makes a viewer or an editor, never an owner".into())),
    }
}

impl Core {
    /// `Invite`: an invite to `session`, waited on by a channel of its own.
    pub async fn invite(
        &self,
        session: &str,
        r: Role,
        expires: Duration,
        from: crate::JoinFrom,
    ) -> Result<(Arc<Link>, InviteOpening), Error> {
        let role = proto_role(r)?;
        let expires = u32::try_from(expires.as_secs()).unwrap_or(u32::MAX);
        if from == crate::JoinFrom::Anywhere {
            self.home_keeps_relays()?;
        }
        let link = self.current()?;
        let id = self.id();
        let (reply, opened) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Invite { reply });
        let session = session.to_string();
        let ask = match from {
            crate::JoinFrom::Networks => ClientMsg::Invite { id, session, role, expires },
            crate::JoinFrom::Anywhere => ClientMsg::Relay(RelayAsk::Invite { id, session, role, expires }),
        };
        if let Err(e) = link.send(0, &ask).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        match opened.await {
            Ok(Ok(opening)) => Ok((link, opening)),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::Disconnected),
        }
    }

    /// `InviteWait`: wait on live invite `invite` again from the
    /// connection now (the one that waited on it ended), on a channel of
    /// its own, as `Invite`'s (its code isn't sent again).
    pub async fn invite_wait(&self, invite: u64) -> Result<(Arc<Link>, InviteOpening), Error> {
        let link = self.current()?;
        let id = self.id();
        let (reply, opened) = oneshot::channel();
        link.waiting.lock().unwrap().insert(id, Waiter::Invite { reply });
        if let Err(e) = link.send(0, &ClientMsg::InviteWait { id, invite }).await {
            link.waiting.lock().unwrap().remove(&id);
            return Err(e);
        }
        match opened.await {
            Ok(Ok(opening)) => Ok((link, opening)),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(Error::Disconnected),
        }
    }

    /// `Invites`.
    pub async fn invites(&self) -> Result<Vec<Invite>, Error> {
        match self.ask(|id| ClientMsg::Invites { id }).await? {
            ServerMsg::Invites { invites, .. } => Ok(invites.iter().map(invite).collect()),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// `InviteRemove`.
    pub async fn revoke(&self, invite: InviteId) -> Result<(), Error> {
        self.ask(|id| ClientMsg::InviteRemove { id, invite: invite.0 }).await.map(|_| ())
    }

    /// `Trust`.
    pub async fn trust(&self) -> Result<Trusted, Error> {
        let trust = self.trust_info().await?;
        let given = |s: &proto::MemberSession| GivenSession {
            session: SessionId::new(proto::id_address(s.session)),
            name: s.name.clone(),
            role: role(s.role),
        };
        Ok(Trusted {
            devices: trust
                .devices
                .iter()
                .map(|d| TrustedDevice {
                    name: d.name.clone(),
                    fingerprint: Fingerprint(d.fingerprint.0),
                    paired: d.added == proto::Added::Pair,
                    since: when(d.since),
                    last_seen: d.last_seen.map(when),
                })
                .collect(),
            members: trust
                .members
                .iter()
                .map(|m| TrustedMember {
                    name: m.name.clone(),
                    fingerprint: Fingerprint(m.fingerprint.0),
                    since: when(m.since),
                    sessions: m.sessions.iter().map(given).collect(),
                })
                .collect(),
        })
    }

    /// The names this machine's trust store gives devices and members, by
    /// their whole keys.
    pub(crate) async fn trusted_names(&self) -> Result<Vec<([u8; 32], String)>, Error> {
        let trust = self.trust_info().await?;
        let devices = trust.devices.into_iter().map(|device| (device.key, device.name));
        Ok(devices.chain(trust.members.into_iter().map(|member| (member.key, member.name))).collect())
    }

    async fn trust_info(&self) -> Result<proto::TrustInfo, Error> {
        match self.ask(|id| ClientMsg::Trust { id }).await? {
            ServerMsg::Trust { trust, .. } => Ok(trust),
            _ => Err(Error::NotAnswered("the daemon didn't say who may connect".into())),
        }
    }

    /// `MemberRole`, only to a daemon that offers it: one
    /// that doesn't is refused here, saying so, with nothing sent.
    pub async fn set_role(&self, who: &str, session: &str, r: Role) -> Result<(), Error> {
        if !self.can(crate::Feature::Roles) {
            return Err(Error::NotAnswered(
                "that machine's yori is older: it can't change a role (update it, or remove them and invite them again)"
                    .into(),
            ));
        }
        let role = match r {
            Role::Viewer => proto::Role::Viewer,
            Role::Editor => proto::Role::Editor,
            Role::Owner => return Err(Error::NotAnswered("a member is a viewer or an editor, never an owner".into())),
        };
        let (who, session) = (who.to_string(), session.to_string());
        self.ask(move |id| ClientMsg::MemberRole { id, who, session, role }).await.map(|_| ())
    }

    /// `Untrust`: with `check`, only what it would end.
    pub async fn untrust(&self, who: &str, session: Option<&str>, check: bool) -> Result<Untrusting, Error> {
        let (who, session) = (who.to_string(), session.map(str::to_string));
        let asked = session.clone();
        let ServerMsg::Untrusted { untrusted: u, .. } =
            self.ask(move |id| ClientMsg::Untrust { id, who, session: asked, check }).await?
        else {
            return Err(Error::NotAnswered("the daemon didn't say what that ends".into()));
        };
        Ok(Untrusting {
            name: u.name,
            fingerprint: Fingerprint(u.fingerprint.0),
            entirely: u.entirely,
            sessions: u.sessions,
            disconnected: u.disconnected,
            watching: u.watching.into_iter().map(TerminalId::new).collect(),
            driving: u.driving.into_iter().map(TerminalId::new).collect(),
            key: u.key,
            session,
        })
    }

    /// Dial `at` (an address, or a `y1:` address, which goes through its
    /// relay) with this home's key and prove the key code
    /// `code` there as `name` (this machine's name if `None`), on
    /// `yori-pair`; then the code exchange shows the six
    /// digits to compare. A `y1:` address is refused before anything is
    /// dialed when this home's daemon couldn't record a machine reached
    /// so (one from before relays).
    pub async fn begin_join(&self, code: &str, at: &str, name: Option<&str>) -> Result<(Joining, String), Error> {
        let code = yori_net::code::KeyCode::parse(code).map_err(|e| Error::NotAnswered(format!("{e:#}")))?;
        let at = JoinAt::typed(at)?;
        if let JoinAt::Relay(_) = at {
            self.home_keeps_relays()?;
        }
        let name = match name {
            Some(n) => n.to_string(),
            None => self.key().await?.name,
        };
        let key = yori_net::key::load(self.daemon.home()).map_err(|e| Error::NoDaemon(format!("{e:#}")))?;
        let dialer = self.dials_with.dialer(key, yori_net::quic::Timers::default());
        let joining = at.begin(&dialer, &code, &name).await?;
        let digits = joining.code().digits();
        Ok((joining, digits))
    }
}

/// Wait on `invite` again from the next connection after `old`: why not,
/// if it can't be (the machine says the invite is gone, or the client was
/// closed). Whether the invite is still live is the machine's to say,
/// never this one's clock: a clock ahead of the machine's would give up
/// on an invite still live there (and from protocol 20 its countdown is
/// the machine's own time left).
async fn wait_again(
    core: &Arc<Core>,
    old: &Arc<Link>,
    invite: &proto::InviteInfo,
) -> Result<(Arc<Link>, InviteOpening), InviteEnd> {
    let mut old = old.clone();
    loop {
        let Some(new) = core.next_link(Some(&old)).await else {
            return Err(InviteEnd::Disconnected);
        };
        match core.invite_wait(invite.id).await {
            Ok(opened) => return Ok(opened),
            // That connection ended too: the next one.
            Err(Error::Disconnected) => old = new,
            Err(e) => return Err(InviteEnd::Said(e.to_string())),
        }
    }
}

/// Until the invitation these confirmations come from is dropped (any
/// still sent meanwhile were for a connection that ended).
async fn dropped(confirms: &mut mpsc::Receiver<Confirm>) {
    while confirms.recv().await.is_some() {}
}

/// How an invite ended, as the client crate's value.
pub(crate) fn invite_end(how: proto::InviteEnd) -> InviteEnd {
    match how {
        proto::InviteEnd::Used { by } => InviteEnd::Used { by },
        proto::InviteEnd::Expired => InviteEnd::Expired,
        proto::InviteEnd::Revoked => InviteEnd::Revoked,
        proto::InviteEnd::Failed => InviteEnd::Failed,
        proto::InviteEnd::SessionEnded => InviteEnd::SessionEnded,
    }
}

/// Run an invitation: what comes on its channel becomes events, and its
/// confirmations go out on it; closed when the invitation is dropped. The
/// invite outlives a connection: when the one it was waited on from ends,
/// it is waited on again (`InviteWait`) once the machine answers again,
/// as `yori invite` does, and only an invite that really
/// ended (it expired meanwhile, was used or taken away) is said to.
pub(crate) async fn run_invitation(
    mut link: Arc<Link>,
    mut opening: InviteOpening,
    events: mpsc::Sender<InviteEvent>,
    mut confirms: mpsc::Receiver<Confirm>,
    core: Arc<Core>,
) {
    let mut channel = opening.channel;
    let key = format!("invite {}", opening.invite.id);
    loop {
        tokio::select! {
            msg = opening.inbox.recv() => {
                let Some(msg) = msg else {
                    // The connection ended: wait on the invite again once
                    // the machine answers, for as long as the invite lasts,
                    // unless the invitation is dropped meanwhile (its
                    // confirmations end; nothing is open to close).
                    let again = tokio::select! {
                        again = wait_again(&core, &link, &opening.invite) => again,
                        () = dropped(&mut confirms) => return,
                    };
                    match again {
                        Ok((again, reopened)) => {
                            link = again;
                            channel = reopened.channel;
                            opening.inbox = reopened.inbox;
                            continue;
                        }
                        Err(why) => {
                            let _ = events.send(InviteEvent::Ended(why)).await;
                            return;
                        }
                    }
                };
                let event = match msg {
                    ServerMsg::JoinAsked { join, name, fingerprint, code, key } => {
                        InviteEvent::JoinRequest { join: JoinId(join), name, fingerprint: Fingerprint(fingerprint.0), code, key }
                    }
                    ServerMsg::JoinEnded { join, outcome: proto::JoinOutcome::LetIn } => InviteEvent::Joined { join: JoinId(join) },
                    ServerMsg::JoinEnded { join, outcome: proto::JoinOutcome::Refused(why) } => {
                        InviteEvent::NotLetIn { join: JoinId(join), why }
                    }
                    ServerMsg::PairNotice { why } => InviteEvent::Notice(why),
                    ServerMsg::InviteEnded { why } => {
                        let _ = events.send(InviteEvent::Ended(InviteEnd::Said(why))).await;
                        link.close(channel, &key).await;
                        return;
                    }
                    ServerMsg::InviteOver { how } => {
                        let _ = events.send(InviteEvent::Ended(invite_end(how))).await;
                        link.close(channel, &key).await;
                        return;
                    }
                    _ => continue,
                };
                if events.send(event).await.is_err() {
                    break;
                }
            }
            confirm = confirms.recv() => match confirm {
                Some(Confirm::Join { join, yes }) => {
                    let id = core.id();
                    let _ = link.send(channel, &ClientMsg::ConfirmJoin { id, join, yes }).await;
                }
                None => break,
            },
        }
    }
    link.close(channel, &key).await;
}
