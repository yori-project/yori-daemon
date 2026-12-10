//! Invites and joining with a key code.
//!
//! An invite is a record in the trust store (`trust.json`'s `invites`):
//! its session, the role it grants (Viewer or Editor), when it expires, the
//! joins it has left (one) and the hash of its key code, never the code
//! itself. `Invite` makes one, written down before it is answered, and
//! opens a channel on the inviting connection that **waits** for joins with
//! it: each join asks there (`JoinAsked`), and only a yes from there
//! (`ConfirmJoin`) lets anyone in. Without a connection waiting, a join is
//! refused (`nobody is there to let you in`).
//!
//! A join arrives on `yori-pair` ([`Daemon::joining`]), while an invite is
//! live. Its proof of the key code is checked against every live invite in
//! constant time; a code that is wrong, expired or used up is refused the
//! same way ([`WRONG_CODE`]), and guessing is limited: after a wrong code an
//! address waits [`address_wait`] before its next try, and the machine
//! takes at most [`WRONG_PER_MINUTE`] wrong codes a minute from everyone
//! together. Then the code exchange shows both people
//! the same six digits, both say yes, and the joiner is recorded
//! as a member with the invite's role, the invite used up. An invite takes
//! three joins, however they end.
//!
//! Invites expire by the wall clock and are kept across restarts (`expiry.rs`).
//!
//! No lock is held while anything is written to a peer: what a waiting
//! connection is sent goes through its queue with a bound, outside every
//! lock, and a joiner's stream is written only by its own task.

mod asking;
mod expiry;
mod join;
mod joining;
mod limits;
mod tries;

use crate::identity;
use crate::{Channel, Conn, Credit, Daemon, Lane, flush_wait, log};
use anyhow::{Context as _, Result, anyhow, bail};
use limits::{Readers, Tries};
use std::collections::BTreeMap;
use std::sync::{Mutex, Weak};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use yori_net::trust::{Invite, NewInvite, TrustRole, show_id};
use yori_proto::{Happened, InviteEnd, InviteInfo, MAX_INVITE_SECONDS, Role, ServerMsg};

/// How long an address waits, after a wrong key code, before it may try
/// another (the per-address limit, for joins): 10 s
/// (`address_wait` in [`yori_proto::timers`]).
pub fn address_wait() -> Duration {
    yori_proto::timers::get().address_wait
}

/// The most wrong key codes the machine takes in a minute, from everyone
/// together: past it, every join waits.
pub const WRONG_PER_MINUTE: usize = 10;

/// The most addresses remembered as having to wait.
const MAX_ADDRESSES: usize = 1024;

/// The most `yori-pair` connections whose stream and `Hello` are being
/// read at once, while an invite is live (one from each address): the
/// rest are turned away before anything is read.
pub const READING: usize = 4;

// How long a `yori-pair` connection has to open its stream and say
// `Hello` before it is closed, while an invite is live: the daemon's
// `pair_hello_wait` (3 s, from [`yori_proto::timers`]).

/// How long an address whose `yori-pair` connection didn't say `Hello` in
/// time (or said something else) waits before one from it is read again,
/// so a few addresses that stall can't hold every place:
/// 10 s (`stall_wait` in [`yori_proto::timers`]).
pub fn stall_wait() -> Duration {
    yori_proto::timers::get().stall_wait
}

/// How often, at most, connections turned away before they said what they
/// were for are logged and told to whoever waits at `yori invite` and an
/// open pairing window's owner: 10 s (`turned_away_every` in
/// [`yori_proto::timers`]).
pub fn turned_away_every() -> Duration {
    yori_proto::timers::get().turned_away_every
}

/// How long a connection that has been answered has, to close by itself,
/// before it is closed here: 2 s (`served_close_wait` in
/// [`yori_proto::timers`]).
fn close_wait() -> Duration {
    yori_proto::timers::get().served_close_wait
}

/// An invite as it is asked for: to `session` as `role`, for `expires`
/// seconds, and for whom.
pub(crate) struct Invited<'a> {
    pub session: &'a str,
    pub role: Role,
    pub expires: u32,
    /// For someone outside this machine's networks.
    pub anywhere: bool,
}

impl<'a> Invited<'a> {
    /// An invite for someone on a network this machine is on.
    pub(crate) fn nearby(session: &'a str, role: Role, expires: u32) -> Invited<'a> {
        Invited { session, role, expires, anywhere: false }
    }
}

/// The invites waited on, the joins in progress, and the guessing limits.
#[derive(Default)]
pub(crate) struct Invites {
    /// The connection that confirms joins with each invite, by invite id.
    waiting: Mutex<BTreeMap<u64, Waiter>>,
    /// Joins asked of a waiting connection, by join id: where its answer goes.
    asked: Mutex<BTreeMap<u64, Asked>>,
    /// Invites with a join in progress: one at a time each.
    joining: Mutex<BTreeMap<u64, joining::Joining>>,
    tries: Mutex<Tries>,
    /// The `yori-pair` connections being read before they say what they
    /// are for, the addresses that must wait, and those turned away.
    readers: Mutex<Readers>,
    /// The salts that stand in for no invite: random for each daemon, so a
    /// tag no live invite has gets the same answer each time, as one that
    /// has does.
    decoys: std::sync::OnceLock<yori_net::code::Decoys>,
}

/// A connection that confirms joins with an invite, on one of its channels.
#[derive(Clone)]
struct Waiter {
    /// Which registration this is (a channel closed after another took
    /// over removes only its own).
    token: u64,
    conn: u64,
    channel: u16,
    out: mpsc::Sender<(u16, yori_proto::ServerMsg)>,
    /// The version its connection said hello in: told how the invite ended
    /// as a value from 20, in words before.
    version: u32,
    /// Its connection's device key (this machine's own on its own socket
    /// or from inside a terminal here): whose yes lets a joiner in, named
    /// to the joiner (the letter).
    key: yori_net::PublicKey,
}

/// A join asked of a waiting connection.
struct Asked {
    invite: u64,
    /// The waiter's token: only its connection answers.
    token: u64,
    conn: u64,
    answer: oneshot::Sender<bool>,
}

/// Removes its waiter when the invite's channel closes (the client closed
/// it, or the connection ended).
pub(crate) struct WaitGuard {
    daemon: Weak<Daemon>,
    invite: u64,
    token: u64,
}

impl WaitGuard {
    /// The invite it waits on.
    pub(crate) fn invite(&self) -> u64 {
        self.invite
    }
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        let Some(d) = self.daemon.upgrade() else { return };
        let mut waiting = d.invites.waiting.lock().unwrap();
        if waiting.get(&self.invite).is_some_and(|w| w.token == self.token) {
            waiting.remove(&self.invite);
        }
        drop(waiting);
        // Joins it was asked about are refused: nobody is there any more.
        d.invites.asked.lock().unwrap().retain(|_, a| a.token != self.token);
        d.waiting_changed();
    }
}

impl Daemon {
    /// The tag announced on the LAN: the code's of the live
    /// invite someone waits on (the latest to expire, if several), so
    /// `yori join` without an address finds this machine. Never one nobody
    /// waits on: a join with it would be refused anyway.
    pub(crate) fn waited_tag(&self) -> Option<u16> {
        let waited: Vec<u64> = self.invites.waiting.lock().unwrap().keys().copied().collect();
        let now = identity::now();
        self.identity
            .read(|t| t.live_invites(now).filter(|i| waited.contains(&i.id)).max_by_key(|i| i.expires).map(|i| i.tag))
            .flatten()
    }

    /// Who waits on which invite changed: what is announced is decided
    /// again (with whether and where to listen).
    fn waiting_changed(&self) {
        self.decide_listening_again();
    }

    /// The invite's listing, never its code: none for a role this release can't read.
    fn invite_info(&self, i: &Invite) -> Option<InviteInfo> {
        let anywhere = i.anywhere.then(|| self.key_address().ok()).flatten().map(|address| address.to_string());
        let session_name = self.sessions.lock().unwrap().get(i.session).map(|s| s.name().to_string());
        Some(InviteInfo {
            id: i.id,
            session: i.session,
            session_name,
            role: (*i.role.known()?).into(),
            expires: i.expires,
            uses: i.uses,
            failures: i.failures,
            waiting: self.invites.waiting.lock().unwrap().contains_key(&i.id),
            // By this machine's clock, so a client counts down without its
            // own.
            expires_in: Some(u32::try_from(i.expires.saturating_sub(identity::now())).unwrap_or(u32::MAX)),
            anywhere,
        })
    }

    pub(crate) fn invites_owner_only(&self, conn: &Conn) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can invite people to it");
        }
        Ok(())
    }

    /// `Invite`: a new invite to `session` as `role`, for `expires` seconds,
    /// written down, then answered on a channel of its own with its key
    /// code; that channel then confirms who joins with it.
    pub(crate) async fn invite(&self, conn: &Conn, id: u64, invited: Invited<'_>) -> Result<()> {
        let Invited { session, role, expires, anywhere } = invited;
        self.invites_owner_only(conn)?;
        let role = match role {
            Role::Viewer => TrustRole::Viewer,
            Role::Editor => TrustRole::Editor,
            Role::Owner => bail!("an invite makes a viewer or an editor, never an owner"),
        };
        if expires == 0 || expires > MAX_INVITE_SECONDS {
            bail!("an invite works for 1 s to {} minutes, not {expires} s", MAX_INVITE_SECONDS / 60);
        }
        let (session, label) = {
            let sessions = self.sessions.lock().unwrap();
            let s = sessions.find(session, |_| true)?;
            (s.id, s.name().to_string())
        };
        if let Some(why) = self.identity.networking_off() {
            bail!("nobody can join this machine now: {why}");
        }
        conn.free_channel()?;
        // Those expired go first, each one's waiter told, so they leave
        // room and none is taken away unsaid.
        self.take_expired_away().await?;
        let _one = self.changing_trust.lock().await;
        let until = identity::now() + u64::from(expires);
        let (invite, code) = self
            .write_trust(move |t| {
                let (invite, code) = t.add_invite_for(NewInvite { session, role, expires: until, anywhere })?;
                Ok((invite.clone(), code))
            })
            .await?;
        // Never held while anything is written to a peer, the inviter too.
        drop(_one);
        log!(
            self.config.log,
            "yori: invite {} to {label} as {} until {} s from now",
            show_id(invite.id),
            role_word(role),
            expires
        );
        let made = Happened::InviteMade { invite: invite.id, by: conn.told(), role: role.into(), seconds: expires };
        self.record_in(session, made);
        // It waits from the moment it is answered.
        let info = InviteInfo { waiting: true, ..self.invite_info(&invite).context("a new invite grants nothing")? };
        let msg = ServerMsg::Inviting { id, invite: info, code: Some(code.expose().to_string()) };
        self.open_invite_channel(conn, invite.id, msg).await
    }

    /// `InviteWait`: confirm joins with a live invite from this connection.
    pub(crate) async fn invite_wait(&self, conn: &Conn, id: u64, invite: u64) -> Result<()> {
        self.invites_owner_only(conn)?;
        let now = identity::now();
        let found = self.store_read(|t| t.live_invites(now).find(|i| i.id == invite).cloned())?;
        let Some(found) = found.and_then(|i| self.invite_info(&i)) else {
            bail!("there is no live invite {}", show_id(invite))
        };
        if self.invites.waiting.lock().unwrap().contains_key(&invite) {
            bail!("another connection already confirms who joins with invite {}", show_id(invite));
        }
        let msg = ServerMsg::Inviting { id, invite: InviteInfo { waiting: true, ..found }, code: None };
        self.open_invite_channel(conn, invite, msg).await
    }

    /// Open the channel that confirms joins with `invite` on `conn`, its
    /// first message `first`.
    async fn open_invite_channel(&self, conn: &Conn, invite: u64, first: ServerMsg) -> Result<()> {
        let channel = conn.free_channel()?;
        let token = crate::session::random_id();
        let key =
            conn.peer.letter_device(conn.caller, self.identity.device_key().map_err(|why| anyhow!("{why}"))?.public());
        {
            let mut waiting = self.invites.waiting.lock().unwrap();
            if waiting.contains_key(&invite) {
                bail!("another connection already confirms who joins with invite {}", show_id(invite));
            }
            let (out, version) = (conn.out.clone(), conn.version);
            waiting.insert(invite, Waiter { token, conn: conn.id, channel, out, version, key });
        }
        // Made first: if this is dropped while it waits, nobody waits.
        let guard = WaitGuard { daemon: self.me.clone(), invite, token };
        // Announced with the key code's tag before it is answered, so a
        // `yori join` typed as soon as the code is shown finds this machine
        // on the LAN (S-054's flake: its one browse came first).
        self.trust_changed().await;
        let open = Channel { lane: Lane::Invite(guard), credit: Credit::new(), _task: None };
        conn.channels.lock().unwrap().insert(channel, open);
        if conn.out.send((channel, first)).await.is_err() {
            conn.close(channel);
            bail!("the connection closed");
        }
        Ok(())
    }

    /// `Invites`: the live invites.
    pub(crate) fn invites_info(&self, conn: &Conn) -> Result<Vec<InviteInfo>> {
        self.invites_owner_only(conn)?;
        let now = identity::now();
        let live = self.store_read(|t| t.live_invites(now).cloned().collect::<Vec<_>>())?;
        Ok(live.iter().filter_map(|i| self.invite_info(i)).collect())
    }

    /// `InviteRemove`: take a live invite away; a join with it in progress
    /// is refused.
    pub(crate) async fn invite_remove(&self, conn: &Conn, invite: u64) -> Result<()> {
        self.invites_owner_only(conn)?;
        let _one = self.changing_trust.lock().await;
        let gone = self.write_trust(move |t| t.remove_invite(invite)).await?;
        drop(_one);
        log!(self.config.log, "yori: invite {} was taken away", show_id(gone.id));
        let revoked = Happened::InviteEnded { invite: gone.id, how: InviteEnd::Revoked, by: Some(conn.told()) };
        self.record_in(gone.session, revoked);
        self.invite_ended(invite, InviteEnd::Revoked, "it was taken away (`yori invite rm`)").await;
        Ok(())
    }

    /// `ConfirmJoin` on an invite's channel: the waiting connection says
    /// whether join `join` may go ahead.
    pub(crate) fn confirm_join(&self, conn: &Conn, invite: u64, join: u64, yes: bool) -> Result<()> {
        let mut asked = self.invites.asked.lock().unwrap();
        match asked.get(&join) {
            Some(a) if a.invite == invite && a.conn == conn.id => {}
            _ => bail!("nobody is waiting to join with that: it ended, or was never asked here"),
        }
        let a = asked.remove(&join).expect("just found");
        let _ = a.answer.send(yes);
        Ok(())
    }

    /// Invite `invite` lets nobody in any more, `how`: its waiting
    /// connection is told (and stops waiting), as a value from version 20, else
    /// in `words`; and so is any join asked meanwhile.
    async fn invite_ended(&self, invite: u64, how: InviteEnd, words: &str) {
        // A joiner meanwhile is told how it ended, not that nobody waits.
        self.join_ends_with(invite, &how);
        let waiter = self.invites.waiting.lock().unwrap().remove(&invite);
        self.invites.asked.lock().unwrap().retain(|_, a| a.invite != invite);
        self.waiting_changed();
        if let Some(w) = waiter {
            let msg = match w.version >= yori_proto::TELLS_SINCE {
                true => ServerMsg::InviteOver { how },
                false => ServerMsg::InviteEnded { why: words.to_string() },
            };
            tell(&w, msg).await;
        }
    }

    /// The store, read, or why this build can't read it.
    fn store_read<R>(&self, look: impl FnOnce(&yori_net::Trust) -> R) -> Result<R> {
        self.identity.read(look).context("the trust store can't be read by this build")
    }
}

/// Send `msg` to a waiting connection, on its invite's channel, for at most
/// [`flush_wait`]: whether it was queued.
async fn tell(w: &Waiter, msg: ServerMsg) -> bool {
    matches!(tokio::time::timeout(flush_wait(), w.out.send((w.channel, msg))).await, Ok(Ok(())))
}

fn role_word(r: TrustRole) -> &'static str {
    match r {
        TrustRole::Viewer => "a viewer",
        TrustRole::Editor => "an editor",
    }
}

#[cfg(test)]
mod tests;
