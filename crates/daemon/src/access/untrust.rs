//! Trust taken away or lowered: `Untrust`, `MemberRole` and
//! `LeaveForGood`, written down first and then applied at once to every
//! connection of the key, while the daemon goes on listening as it was.

use super::apply::loses_everything;
use crate::identity::{Trusted, trusted_in};
use crate::terminal::Terminal;
use crate::{Conn, Daemon, TrustedConn, flush_wait, log};
use anyhow::{Result, bail};
use std::collections::{BTreeMap, BTreeSet};
use tokio::sync::watch;
use yori_net::PublicKey;
use yori_net::trust::TrustRole;
use yori_proto::{self as proto, Role, ServerMsg, Untrusted};

/// How long a connection that left for good, with nothing left here, has
/// to be closed by its client once answered, before the daemon decides
/// again whether to listen anyway ([`Daemon::leave_for_good`]).
const ANSWERED_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// What taking `who`'s trust away does to its open connections.
struct Effect {
    trusted: Option<Trusted>,
    lost: Vec<u64>,
    /// Its connections that are closed (nothing left for them).
    disconnected: Vec<TrustedConn>,
    /// Its other connections, each losing `lost`.
    kept: Vec<TrustedConn>,
}

impl Effect {
    /// The terminals its connections leave, by address: those watched,
    /// and those driven.
    fn terminals_left(&self) -> (BTreeSet<String>, BTreeSet<String>) {
        let (mut watching, mut driving) = (BTreeSet::new(), BTreeSet::new());
        let gone = |t: &Terminal, disconnected: bool| disconnected || self.lost.contains(&t.session());
        let all = self.disconnected.iter().map(|c| (c, true)).chain(self.kept.iter().map(|c| (c, false)));
        for (c, disconnected) in all {
            for t in c.conn.attached().iter().filter(|t| gone(t, disconnected)) {
                watching.insert(t.address());
                if t.is_driven_by(c.conn.id) {
                    driving.insert(t.address());
                }
            }
        }
        (watching, driving)
    }
}

impl Daemon {
    /// `Untrust`: what ending `who`'s trust (in `session`, or entirely)
    /// takes, and, unless `check`, take it: written down, then applied to
    /// every connection with that key, before this answers.
    pub(crate) async fn untrust(
        &self,
        conn: &Conn,
        who: &str,
        session: Option<&str>,
        check: bool,
    ) -> Result<Untrusted> {
        self.machine_owner_only(conn)?;
        let _one = self.trust.changing.lock().await;
        let key = self.store(|t| t.find(who))??;
        let session = match session {
            Some(s) => Some(self.session_named(s)?),
            None => None,
        };
        let (name, effect) = self.untrust_effect(&key, session)?;
        let answer = self.untrust_answer(&key, name, &effect);
        if check {
            return Ok(answer);
        }
        // From here until every connection with the key has been told,
        // none of them is handed driving.
        let _changing = self.changing_key(&key);
        // It goes on listening until those cut off have been told why, then
        // decides again.
        let closing = Closing::begin(self);
        let was = self.roles_of(&key);
        if let Err(e) = self.write_trust(move |t| t.untrust(&key, session).map(|_| ())).await {
            closing.end().await;
            return Err(e);
        }
        self.roles_taken(&key, &answer.name, &was, &effect.lost, Some(conn.told()));
        self.log_untrusted(&key, &answer);
        let Effect { trusted, disconnected, kept, .. } = effect;
        self.close_untrusted(disconnected).await;
        // All at once, so the bound on connections that stop reading holds for the change, not per connection.
        futures_util::future::join_all(kept.into_iter().map(|c| self.apply_trust(c, trusted.as_ref()))).await;
        closing.end().await;
        Ok(answer)
    }

    /// What taking `key`'s trust away, `effect`, tells the asker: `name`
    /// is what this machine calls it.
    fn untrust_answer(&self, key: &PublicKey, name: String, effect: &Effect) -> Untrusted {
        let mut sessions: Vec<String> = effect.lost.iter().map(|s| self.session_label(*s)).collect();
        sessions.sort();
        let (watching, driving) = effect.terminals_left();
        Untrusted {
            name,
            fingerprint: key.fingerprint(),
            key: *key.as_bytes(),
            entirely: effect.trusted.is_none(),
            sessions,
            disconnected: u32::try_from(effect.disconnected.len()).unwrap_or(u32::MAX),
            watching: watching.into_iter().collect(),
            driving: driving.into_iter().collect(),
        }
    }

    fn log_untrusted(&self, key: &PublicKey, answer: &Untrusted) {
        let what = match answer.entirely {
            true => "is no longer trusted".to_string(),
            false => format!("lost {}", answer.sessions.join(", ")),
        };
        log!(self.config.log, "yori: {} ({}) {what}", answer.name, key.fingerprint().short());
    }

    /// `MemberRole`: member `who` has `role` in `session` from now on, where
    /// they have a role already: written down first, then taken by every
    /// connection with that key (a driver lowered to Viewer stops driving, its
    /// terminals' watchers told), before this answers. Owner of the machine
    /// only, over the network too; never an Owner.
    pub(crate) async fn member_role(&self, conn: &Conn, who: &str, session: &str, role: Role) -> Result<()> {
        self.machine_owner_only(conn)?;
        let role = member_role_of(role)?;
        let _one = self.trust.changing.lock().await;
        let key = self.store(|t| t.find(who))??;
        let session = self.session_named(session)?;
        let label = self.session_label(session);
        // Refused here, saying so, with nothing written.
        let changes = self.store(|t| t.clone().set_role(&key, session, role))?.map_err(|e| in_session(e, &label))?;
        if !changes {
            return Ok(());
        }
        // Until every connection with the key has taken it, none of them is
        // handed driving.
        let _changing = self.changing_key(&key);
        let was = self.roles_of(&key).get(&session).copied();
        self.write_trust(move |t| t.set_role(&key, session, role).map(drop)).await?;
        let name = self.store(|t| t.name_of(&key).unwrap_or_default().to_string()).unwrap_or_default();
        // Its history says who changed it, from what.
        let who =
            proto::Person { name: name.clone(), fingerprint: Some(key.fingerprint()), you: false, this_device: false };
        let changed = proto::Happened::Role { who, was, now: Some(role.into()), by: Some(conn.told()) };
        self.record_in(session, changed);
        let word = crate::invites::role_word(role);
        log!(self.config.log, "yori: {name} ({}) is {word} of {label} now", key.fingerprint().short());
        let now = self.identity.trusted(&key);
        let live: Vec<TrustedConn> =
            self.trust.let_in.lock().unwrap().values().filter(|c| c.key == key).cloned().collect();
        // Who lowered them, for what control news says.
        let by = conn.who(Role::Owner);
        futures_util::future::join_all(live.into_iter().map(|c| self.apply_trust_by(c, now.as_ref(), Some(&by)))).await;
        Ok(())
    }

    /// `LeaveForGood`: a member gives up the role its own key has in
    /// `session` (Leave gives up access).
    /// Only the asking key's own role goes, written down first, then
    /// applied as an Owner's `Untrust` of it in that session would be: the
    /// key's other connections are detached from it (or closed, saying
    /// why, left with nothing); this connection leaves it and stays open,
    /// to be answered: `Done` is sent, and written, before the daemon
    /// decides again whether to listen (with nobody left to let in it stops,
    /// which closes every network connection at once, and with them what
    /// they were still sending). So if this connection's key is left with
    /// nothing here, the daemon goes on listening as it was until the
    /// client has closed it, answered, or [`ANSWERED_WAIT`] has passed:
    /// its answer always arrives before the close. An Owner of the machine
    /// has nothing to give up.
    pub(crate) async fn leave_for_good(&self, conn: &Conn, id: u64, session: &str) -> Result<()> {
        let (key, session, label) = self.may_leave(conn, session)?;
        let _one = self.trust.changing.lock().await;
        let (name, effect) = self.untrust_effect(&key, Some(session))?;
        let _changing = self.changing_key(&key);
        // It goes on listening until those cut off have been told why.
        let listening = Closing::begin(self);
        let was = self.roles_of(&key);
        if let Err(e) = self.write_trust(move |t| t.untrust(&key, Some(session)).map(|_| ())).await {
            listening.end().await;
            return Err(e);
        }
        self.roles_taken(&key, &name, &was, &effect.lost, Some(conn.told()));
        log!(self.config.log, "yori: {name} ({}) left {label} for good", key.fingerprint().short());
        let Effect { trusted, disconnected, kept, .. } = effect;
        let me = |c: &TrustedConn| c.conn.id == conn.id;
        let (mine, closing): (Vec<TrustedConn>, Vec<TrustedConn>) = disconnected.into_iter().partition(me);
        let (mine_too, kept): (Vec<TrustedConn>, Vec<TrustedConn>) = kept.into_iter().partition(me);
        // Left with nothing here: its client ends it once answered.
        let ending = mine.first().map(|c| c.ended.clone());
        self.close_untrusted(closing).await;
        futures_util::future::join_all(kept.into_iter().map(|c| self.apply_trust(c, trusted.as_ref()))).await;
        for c in mine.into_iter().chain(mine_too) {
            self.revoke(&c.conn, session).await;
        }
        // Answered with the trust store free for every other change: a
        // member that doesn't read holds up nothing but its own answer,
        // which waits a bounded while (flush_wait()) and no longer.
        drop(_changing);
        drop(_one);
        self.answer_leaving(conn, id, ending, listening).await;
        Ok(())
    }

    /// Whether `conn` may give its role in `session` up: only a key's
    /// connection that isn't an owner of this machine, and has a role
    /// there. Its key, the session and the session's label.
    fn may_leave(&self, conn: &Conn, session: &str) -> Result<(PublicKey, u64, String)> {
        let crate::Peer::Key { key, .. } = &conn.peer else {
            bail!("this machine's own socket owns every session: there's no access to give up (Leave stops watching)");
        };
        if conn.grant.owns_machine() {
            bail!("you're an owner of this machine: there's no access to give up (Leave stops watching)");
        }
        let session = self.session_named(session)?;
        let label = self.session_label(session);
        if !conn.grant.roles().unwrap_or_default().contains_key(&session) {
            bail!("you have no role in {label} to give up");
        }
        Ok((*key, session, label))
    }

    /// Answer `conn`'s `LeaveForGood` `id`, then let `listening` go: once
    /// the connection has `ending`, when it was left with nothing here.
    async fn answer_leaving(&self, conn: &Conn, id: u64, ending: Option<watch::Receiver<bool>>, listening: Closing) {
        let answering = async {
            if conn.out.send((0, ServerMsg::Done { id })).await.is_ok() {
                conn.flushed().await;
            }
        };
        let _ = tokio::time::timeout(flush_wait(), answering).await;
        // Written isn't sent: what the transport hasn't sent yet goes with
        // the connection when it is closed. So, with nothing left for this
        // connection here, the daemon decides again whether to listen only
        // once it has ended, on a task of its own (this one answers its
        // requests, which it waits for as it ends).
        let Some(mut ended) = ending else { return listening.end().await };
        let after = Closing::begin(self);
        drop(listening);
        tokio::spawn(async move {
            let _ = tokio::time::timeout(ANSWERED_WAIT, ended.wait_for(|e| *e)).await;
            after.end().await;
        });
    }

    /// Who `key` is here, and what untrusting it (in `session`, or
    /// entirely) would do, worked out on a copy of the store.
    fn untrust_effect(&self, key: &PublicKey, session: Option<u64>) -> Result<(String, Effect)> {
        let (name, mut copy) = self.store(|t| (t.name_of(key).unwrap_or_default().to_string(), t.clone()))?;
        let taken = copy.untrust(key, session)?;
        let trusted = trusted_in(&copy, key);
        let (mut disconnected, mut kept) = (Vec::new(), Vec::new());
        for c in self.trust.let_in.lock().unwrap().values().filter(|c| c.key == *key) {
            if loses_everything(&c.conn.grant, trusted.as_ref()) {
                disconnected.push(c.clone());
            } else {
                kept.push(c.clone());
            }
        }
        Ok((name, Effect { trusted, lost: taken.sessions, disconnected, kept }))
    }

    /// The role `key` has in each session, as the trust store says now.
    fn roles_of(&self, key: &PublicKey) -> BTreeMap<u64, proto::Role> {
        self.store(|t| {
            t.member(key).map(|m| m.roles().map(|(session, role)| (session, proto::Role::from(role))).collect())
        })
        .ok()
        .flatten()
        .unwrap_or_default()
    }

    /// `key` (called `name`), which had the roles `was`, has none any more
    /// in `lost`, taken by `by`: each session's history says so.
    fn roles_taken(
        &self,
        key: &PublicKey,
        name: &str,
        was: &BTreeMap<u64, proto::Role>,
        lost: &[u64],
        by: Option<proto::Person>,
    ) {
        for session in lost {
            let who = proto::Person {
                name: name.to_string(),
                fingerprint: Some(key.fingerprint()),
                you: false,
                this_device: false,
            };
            let taken = proto::Happened::Role { who, was: was.get(session).copied(), now: None, by: by.clone() };
            self.record_in(*session, taken);
        }
    }
}

/// While held, the daemon goes on listening as it was, though nobody may
/// be left to let in ([`crate::network::Listening::closing`]). However it
/// is let go, dropped by a request that ended with its own connection
/// included, the daemon decides again whether to listen (#231).
pub(crate) struct Closing {
    daemon: std::sync::Weak<Daemon>,
    holds: Holds,
}

/// What a [`Closing`] keeps as it was.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holds {
    /// The addresses listened on.
    Addresses,
    /// The addresses, and the place at the relay
    /// ([`crate::network::Listening::telling`]).
    AddressesAndRelay,
}

impl Closing {
    /// A change to the trust store that closes connections: their closes
    /// may go through the addresses or the relay, so both stay.
    pub(crate) fn begin(d: &Daemon) -> Closing {
        Closing::hold(d, Holds::AddressesAndRelay)
    }

    /// A connection let in over the network, until it has been closed:
    /// whatever it is told last reaches it at the address it came to.
    pub(crate) fn serving(d: &Daemon) -> Closing {
        Closing::hold(d, Holds::Addresses)
    }

    /// A join with a key code, from its hello until its connection is
    /// closed: whatever it is told last as its invite stops letting anyone
    /// in reaches it the way it came, through the relay's place too when
    /// it came through it (#232).
    pub(crate) fn joining(d: &Daemon, through_relay: bool) -> Closing {
        match through_relay {
            true => Closing::hold(d, Holds::AddressesAndRelay),
            false => Closing::hold(d, Holds::Addresses),
        }
    }

    fn hold(d: &Daemon, holds: Holds) -> Closing {
        let mut l = d.listening.lock().unwrap();
        l.closing += 1;
        if holds == Holds::AddressesAndRelay {
            l.telling += 1;
        }
        Closing { daemon: d.me.clone(), holds }
    }

    /// Let go, and wait until the daemon has decided again whether to
    /// listen: so a request is answered listening as it now should.
    pub(crate) async fn end(self) {
        let Some(d) = self.daemon.upgrade() else { return };
        drop(self);
        let n = *d.trust.changed.borrow();
        d.until_listening_decided(n).await;
    }
}

impl Drop for Closing {
    fn drop(&mut self) {
        let Some(d) = self.daemon.upgrade() else { return };
        {
            let mut l = d.listening.lock().unwrap();
            l.closing = l.closing.saturating_sub(1);
            if self.holds == Holds::AddressesAndRelay {
                l.telling = l.telling.saturating_sub(1);
            }
        }
        d.decide_listening_again();
    }
}

/// The role a member is given as the trust store keeps it: never an
/// Owner.
fn member_role_of(role: Role) -> Result<TrustRole> {
    match role {
        Role::Viewer => Ok(TrustRole::Viewer),
        Role::Editor => Ok(TrustRole::Editor),
        Role::Owner => bail!("a member is a viewer or an editor: an owner of this machine is a device paired with it"),
    }
}

/// Refusal `e` of a change in a session, naming the session as `label`.
fn in_session(e: anyhow::Error, label: &str) -> anyhow::Error {
    match e.to_string().strip_suffix("has no role in that session") {
        Some(name) => anyhow::anyhow!("{name}has no role in {label}"),
        None => e,
    }
}
