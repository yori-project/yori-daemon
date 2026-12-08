//! Who has access to a machine: inviting people to a session and
//! confirming who joins ([`Invitation`]), joining a session elsewhere
//! with a key code ([`Joining`]), the devices and members it trusts,
//! their roles, and the news that any of it changed ([`AccessChanges`]).

use crate::{
    Client, Error, Fingerprint, Invite, InviteEvent, InviteId, JoinFrom, JoinId, Joined, Machine, Role, Runtime,
    SessionId, Trusted, Untrusting, session_chat, v17,
};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

impl Client {
    /// Who has access to this machine changing, on a
    /// client of an Owner of it whose daemon offers
    /// [`Feature::AccessNews`](crate::Feature::AccessNews): each time its daemon says its trust store
    /// or its invites changed (a device or member added, removed,
    /// renamed, a role changed; an invite made, taken away, used or
    /// expired), by this client or any other, and after every snapshot and
    /// resume (a reconnect), when it may have meanwhile. Nothing of it comes with the news: read
    /// [`Client::trust`] and [`Client::invites`] again. Nothing is polled.
    pub fn access_changes(&self) -> AccessChanges {
        AccessChanges { changes: self.core.subscribe_access(), _runtime: self.runtime.clone() }
    }

    /// Invite someone to `session` as a [`Role::Viewer`] or an
    /// [`Role::Editor`], for `expires` (1 s to an hour; 10 minutes is the
    /// default people expect) and one join, joining
    /// `from` a network the machine is on or anywhere, through its home
    /// relay (its [`Invite::anywhere`] is then the
    /// `y1:` address they join at; refused by a machine that uses no
    /// relay, and never asked of a daemon from before relays). An owner
    /// of the machine only. The [`Invitation`] has the key code (shown
    /// once: the daemon keeps only its hash) and confirms, from this
    /// client, everyone who joins with it: nobody is let in unasked, and
    /// once it is dropped nobody can join with it.
    pub async fn invite(
        &self,
        session: &SessionId,
        role: Role,
        expires: std::time::Duration,
        from: JoinFrom,
    ) -> Result<Invitation, Error> {
        let (core, session) = (self.core.clone(), session.as_str().to_string());
        let (link, opening) =
            self.runtime.run(async move { core.invite(&session, role, expires, from).await }).await??;
        let invite = v17::sharing::invite(&opening.invite);
        let code = opening.code.clone().unwrap_or_default();
        let (events_tx, events) = mpsc::channel(64);
        let rt = self.runtime.rt.as_ref().ok_or(Error::Closed)?;
        let events_tx =
            session_chat::invitations::remembering_let_ins(rt, &self.core, invite.session.clone(), events_tx);
        let (confirms, confirms_rx) = mpsc::channel(64);
        let core = self.core.clone();
        // Not aborted when the invitation is dropped: it then sees its
        // confirmations end and closes the invite's channel first, so a
        // connection's channels never run out (at most 256 open).
        rt.spawn(v17::sharing::run_invitation(link, opening, events_tx, confirms_rx, core));
        Ok(Invitation { invite, code, events, confirms, _runtime: self.runtime.clone() })
    }

    /// The live invites (never their key codes).
    pub async fn invites(&self) -> Result<Vec<Invite>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.invites().await }).await?
    }

    /// Take an invite away: its key code lets nobody in from now on, and a
    /// join with it in progress is refused.
    pub async fn revoke(&self, invite: &InviteId) -> Result<(), Error> {
        let (core, invite) = (self.core.clone(), *invite);
        self.runtime.run(async move { core.revoke(invite).await }).await?
    }

    /// Who may connect to this machine: its devices and members.
    pub async fn trust(&self) -> Result<Trusted, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.trust().await }).await?
    }

    /// What stopping trusting `who` (a name, or at least 8 hex digits of a
    /// fingerprint) would end, entirely or only in `session`, without
    /// changing anything: say it, ask, then [`Client::untrust`] it.
    pub async fn untrust_preview(&self, who: &str, session: Option<&SessionId>) -> Result<Untrusting, Error> {
        let (core, who, session) = (self.core.clone(), who.to_string(), session.map(|s| s.as_str().to_string()));
        self.runtime.run(async move { core.untrust(&who, session.as_deref(), true).await }).await?
    }

    /// Give member `who` (their name here, or at least 8 hex digits of
    /// their fingerprint) `role` in `session`, where they have a role
    /// already: a [`Role::Viewer`] or an [`Role::Editor`].
    /// An owner of the machine only, over the network too. Answered once
    /// every connection of theirs has it: a driver lowered to Viewer
    /// stops driving there and then. Needs [`Feature::Roles`](crate::Feature::Roles).
    pub async fn set_role(&self, who: &str, session: &SessionId, role: Role) -> Result<(), Error> {
        let (core, who, session) = (self.core.clone(), who.to_string(), session.as_str().to_string());
        self.runtime.run(async move { core.set_role(&who, &session, role).await }).await?
    }

    /// Join a session on another machine with the key code someone gave
    /// you there, on a client of this machine's daemon:
    /// dial `at` (a host name or an address, with a port if it isn't 4710)
    /// with this home's key, offering `name` (this machine's name if
    /// `None`), and prove the code. The [`Joining`] then has the six digits
    /// to compare with the inviter's screen; once both people say yes, the
    /// machine is recorded in this home's machines, giving this home the
    /// invite's role in that session.
    pub async fn join(&self, code: &str, at: &str, name: Option<&str>) -> Result<Joining, Error> {
        let core = self.core.clone();
        let (code, at, name) = (code.to_string(), at.to_string(), name.map(str::to_string));
        let at_too = at.clone();
        let (inner, digits) =
            self.runtime.run(async move { core.begin_join(&code, &at_too, name.as_deref()).await }).await??;
        Ok(Joining { inner: Some(inner), digits, at, core: self.core.clone(), runtime: self.runtime.clone() })
    }

    /// Record in this home the machine a join made outside
    /// [`Client::join`] reached at `at` (`yori join`'s own, which also
    /// tries the machines nearby), as [`Joining::confirm`] records one: at
    /// a `y1:` address it is dialed through its relay from now on; at an
    /// address it is dialed there, and its home relay is kept for its
    /// owner to turn on. On a client of this machine's daemon.
    pub async fn record_joined(&self, joined: &yori_net::join::Joined, at: &str) -> Result<Machine, Error> {
        let (core, joined, at) = (self.core.clone(), joined.clone(), at.to_string());
        self.runtime.run(async move { core.record_joined(&joined, &at).await }).await?
    }

    /// Stop trusting exactly whom `preview` named, as it said: their
    /// connections lose it at once, and the answer comes only once they
    /// have.
    pub async fn untrust(&self, preview: &Untrusting) -> Result<Untrusting, Error> {
        let core = self.core.clone();
        let key = yori_net::PublicKey::from_bytes(preview.key).map_err(|e| Error::NotAnswered(format!("{e:#}")))?;
        let (who, session) = (key.to_string(), preview.session.clone());
        self.runtime.run(async move { core.untrust(&who, session.as_deref(), false).await }).await?
    }
}

/// A join with a key code under way ([`Client::join`]): the code to
/// compare, then the people's answer.
pub struct Joining {
    inner: Option<yori_net::join::Joining>,
    digits: String,
    at: String,
    core: Arc<v17::Core>,
    runtime: Arc<Runtime>,
}

impl Joining {
    /// The six digits to compare with the inviter's screen: the same on
    /// both, unless a machine is in the middle.
    pub fn code(&self) -> &str {
        &self.digits
    }

    /// The fingerprint of the key the machine joined proved it holds.
    pub fn fingerprint(&self) -> Fingerprint {
        let key = self.inner.as_ref().map(|j| j.machine_key().fingerprint().0).unwrap_or_default();
        Fingerprint(key)
    }

    /// Say whether this screen shows the same code as the inviter's
    /// (`yes`), and wait for the inviter's answer: joined (the machine is
    /// recorded in this home), or refused, saying why (nothing recorded).
    pub async fn confirm(mut self, yes: bool) -> Result<Joined, Error> {
        let inner = self.inner.take().ok_or(Error::Closed)?;
        let (core, at) = (self.core.clone(), self.at.clone());
        self.runtime
            .run(async move {
                let joined = inner.confirm(yes).await.map_err(|e| Error::Refused(format!("{e:#}")))?;
                let machine = core.record_joined(&joined, &at).await?;
                Ok(Joined {
                    machine,
                    session: SessionId::new(yori_proto::id_address(joined.session)),
                    session_name: joined.session_name,
                    role: match joined.role {
                        yori_net::trust::TrustRole::Viewer => Role::Viewer,
                        yori_net::trust::TrustRole::Editor => Role::Editor,
                    },
                })
            })
            .await?
    }
}

/// An invite this client waits on ([`Client::invite`]): its key code, what
/// happens to it, and the confirmations of who joins. Dropping it stops
/// waiting (its channel is closed): the code then lets nobody in until it
/// expires.
pub struct Invitation {
    invite: Invite,
    code: String,
    events: mpsc::Receiver<InviteEvent>,
    confirms: mpsc::Sender<v17::sharing::Confirm>,
    _runtime: Arc<Runtime>,
}

impl Invitation {
    /// The invite.
    pub fn invite(&self) -> &Invite {
        &self.invite
    }

    /// Its key code, to show the person who invites (and nobody else):
    /// `otter-lamp-49-river`.
    pub fn code(&self) -> &str {
        &self.code
    }

    /// What happens next; `None` once nothing more comes.
    pub async fn next(&mut self) -> Option<InviteEvent> {
        self.events.recv().await
    }

    /// Let the joiner of `join` in (`yes`: their screen shows the same
    /// code as the [`InviteEvent::JoinRequest`] said), or not.
    pub fn confirm(&self, join: JoinId, yes: bool) -> Result<(), Error> {
        self.confirms.try_send(v17::sharing::Confirm::Join { join: join.0, yes }).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => Error::Busy,
            mpsc::error::TrySendError::Closed(_) => Error::Closed,
        })
    }
}

/// Who has access to a machine changing: [`Client::access_changes`].
pub struct AccessChanges {
    changes: watch::Receiver<u64>,
    _runtime: Arc<Runtime>,
}

impl AccessChanges {
    /// Once who has access has changed (once, however many times it
    /// changed meanwhile); `None` once the client has shut down.
    pub async fn next(&mut self) -> Option<()> {
        self.changes.changed().await.ok()
    }
}
