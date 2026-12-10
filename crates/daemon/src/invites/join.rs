//! A connection on `yori-pair` and a join with a key code:
//! the guessing check, the invite held and one of its joins taken, and the
//! code exchange. Then it is asked about (`asking.rs`).

use super::joining::{Hold, JoinGuard};
use super::limits::{Reading, Tries, address_group};
use super::{Waiter, close_wait, tell, turned_away_every};
use crate::Daemon;
use crate::identity;
use anyhow::Result;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use yori_net::code::proves;
use yori_net::join::WRONG_CODE;
use yori_net::pair::{self, Hello, Msg, Purpose, Session, Side, Welcome, Wire};
use yori_net::quic::{Connection, Remote, Source};
use yori_net::trust::{Invite, Trust};
use yori_proto::ServerMsg;

/// A try reserved ([`Tries::reserve`]): settled as not wrong when dropped,
/// unless [`Reserved::wrong`] settled it first.
struct Reserved<'d> {
    tries: &'d Mutex<Tries>,
    from: Source,
    settled: bool,
}

impl Reserved<'_> {
    fn wrong(mut self) {
        self.tries.lock().unwrap().settle(self.from, true, Instant::now());
        self.settled = true;
    }
}

impl Drop for Reserved<'_> {
    fn drop(&mut self) {
        if !self.settled {
            self.tries.lock().unwrap().settle(self.from, false, Instant::now());
        }
    }
}

/// A join whose key code was proved, holding its invite.
pub(super) struct Proved {
    pub(super) invite: Invite,
    pub(super) waiter: Waiter,
    pub(super) join: u64,
    /// The name it offers, made safe.
    pub(super) name: String,
}

/// The invite `proof` opens, if it opens `tagged`. Checked in constant time,
/// against a stand-in when no invite has the tag, so how long it takes says
/// nothing of whether one has.
fn opened_by(tagged: Option<Invite>, proof: &[u8; 32], exported: &[u8; 32]) -> Result<Option<Invite>, String> {
    let stand_in = yori_net::code::CodeHash::from_hex(&"0".repeat(64)).map_err(|e| format!("{e:#}"))?;
    let verifier = tagged.as_ref().and_then(Invite::verifier);
    let matched = proves(proof, exported, verifier.as_ref().unwrap_or(&stand_in));
    // Still live now (it may have expired, or been used, meanwhile).
    Ok(tagged.filter(|i| matched && verifier.is_some() && i.lets_in(identity::now()).is_some()))
}

fn too_long() -> String {
    format!("it didn't reach a code within {} s", pair::message_time().as_secs())
}

impl Daemon {
    /// A connection on `yori-pair`: pairing or a join
    /// with a key code. While no invite is live only a pairing can
    /// be for it, and the pairing window takes it (or it is refused, before
    /// anything is read). Otherwise its stream and `Hello` are read here,
    /// within the one budget before it ([`pair::message_time`], from the
    /// stream opening: a pairing's to the exchange's end, a join's to its
    /// being taken, its exchange having its own), and it goes where it says
    /// it is for: a join here, a pairing to the window with what was read.
    pub(crate) async fn yori_pair(self: Arc<Self>, conn: Connection) {
        let now = identity::now();
        let invited = self.identity.networking_off().is_none()
            && self.identity.read(|t| t.live_invites(now).next().is_some()).unwrap_or(false);
        if !invited {
            self.pair_arrived(conn);
            return;
        }
        let started = Instant::now();
        let Some(mut reading) = self.reading_from(&conn) else { return };
        let Some((wire, hello)) = self.hello_on(&conn, &mut reading).await else { return };
        drop(reading);
        match hello.purpose {
            Purpose::Join { tag } => self.join_on(conn, wire, tag, &hello.name, started).await,
            // What is left of the one budget before the code goes with it.
            Purpose::Pair { .. } => {
                self.pair_arrived_with(conn, Some((wire, hello)), tokio::time::Instant::from_std(started))
            }
        }
    }

    /// Room to read `conn`'s hello, or none: it was turned away. At most a
    /// few are read at once, one from each address, each for a short
    /// while: the rest are turned away at once, before anything is read,
    /// so strangers that open no stream can't hold the port's pairing
    /// places for long. A staller's address waits before it is read again
    /// (counted by its /64 for IPv6), and those turned away are told of, so
    /// a few addresses that stall can't keep joins out unseen.
    fn reading_from(self: &Arc<Self>, conn: &Connection) -> Option<Reading<'_>> {
        let from = conn.remote().source().grouped(address_group);
        let (why, due) = match self.invites.start_reading(from, Instant::now()) {
            Ok(reading) => return Some(reading),
            Err(turned) => turned,
        };
        conn.turn_away(&why);
        if due {
            let me = Arc::downgrade(self);
            tokio::spawn(async move {
                tokio::time::sleep(turned_away_every()).await;
                if let Some(d) = me.upgrade() {
                    d.tell_turned_away();
                }
            });
        }
        None
    }

    /// The `Hello` `conn`'s dialer says first, on the stream it opens,
    /// within `pair_hello_wait`; or none, anything else refused and the
    /// connection closed. One that said something, a hello or a first
    /// message it is told it can't be read (a dialer from before 0.1.1, at
    /// another pairing version, told to update), is no staller.
    async fn hello_on(&self, conn: &Connection, reading: &mut Reading<'_>) -> Option<(Wire, Hello)> {
        let hello_wait = self.config.pair_hello_wait;
        let read = async {
            let (send, recv) = conn.accept_stream(hello_wait).await.ok()?;
            // The stream is written by one task at a time, never under a lock.
            let mut wire = Wire::new(conn.major()?, recv, send);
            let msg = wire.recv_within(hello_wait).await;
            Some((wire, msg))
        };
        let Ok(Some((mut wire, msg))) = tokio::time::timeout(hello_wait, read).await else {
            conn.close();
            return None;
        };
        match msg {
            Ok(Msg::Hello(hello)) => {
                reading.heard();
                return Some((wire, hello));
            }
            // Refused already, in its words.
            Err(e) if e.is::<pair::Unreadable>() => reading.heard(),
            _ => wire.refuse("a yori-pair connection starts with Hello").await,
        }
        conn.close_within(close_wait()).await;
        None
    }

    /// A join with a key code on `conn`, its hello read, `started` when
    /// its stream opened: let in, or refused saying why, then closed. It
    /// goes on listening until the connection is closed, so the joiner's
    /// last word reaches it however its invite ends meanwhile (#232).
    async fn join_on(&self, conn: Connection, mut wire: Wire, tag: u16, name: &str, started: Instant) {
        let through_relay = matches!(conn.remote(), Remote::Relayed { .. });
        let _listening = crate::access::Closing::joining(self, through_relay);
        let left = pair::message_time().saturating_sub(started.elapsed());
        if let Err(why) = self.join_with(&conn, &mut wire, tag, name, left).await {
            wire.refuse(&why).await;
        }
        conn.close_within(close_wait()).await;
    }

    /// Everything a join does once it has said hello: `Ok` once the joiner
    /// is recorded and told so, or why it was refused (nothing recorded),
    /// which the caller tells it. Its key code is proved within `left` (what
    /// is left of the one budget before it). Then one of the invite's joins
    /// is taken, which nothing gives back (`tries.rs`): from there on
    /// nothing here may run inside what can be dropped but the exchange.
    async fn join_with(
        &self,
        conn: &Connection,
        wire: &mut Wire,
        tag: u16,
        name: &str,
        left: Duration,
    ) -> Result<(), String> {
        let by = Instant::now() + left;
        let (proved, guard) = match tokio::time::timeout(left, self.proves_the_key_code(conn, wire, tag, name)).await {
            Ok(proved) => proved?,
            Err(_) => return Err(too_long()),
        };
        let last = self.take_a_join(proved.invite.id, by).await?;
        let hold = Hold::of(guard);
        let done = self.join_taken(conn, wire, &proved, &hold).await;
        if let Err(why) = &done
            && !hold.told()
        {
            self.tell_it_ended(conn, proved.invite.id, why).await;
        }
        hold.let_go();
        if last && done.is_err() {
            self.last_join_failed(&proved.invite).await;
        }
        done
    }

    /// A join that was taken: its code, then both people.
    async fn join_taken(
        &self,
        conn: &Connection,
        wire: &mut Wire,
        proved: &Proved,
        hold: &Hold<'_>,
    ) -> Result<(), String> {
        let exchanged = tokio::time::timeout(pair::message_time(), self.the_join_code(conn, wire)).await;
        let digits = exchanged.unwrap_or_else(|_| Err(too_long()))?;
        self.ask_and_record(proved, conn, &digits, wire, hold).await
    }

    /// Whoever waits on `invite` now, which may not be who was asked, is told
    /// of a join that counts against it.
    async fn tell_it_ended(&self, conn: &Connection, invite: u64, why: &str) {
        let waiter = self.invites.waiting.lock().unwrap().get(&invite).cloned();
        let Some(waiter) = waiter else { return };
        let from = conn.remote().source();
        let why = yori_net::name::peer_text(why);
        let why = format!("a join from {from} ended before you answered, and counts against the key code: {why}");
        tell(&waiter, ServerMsg::PairNotice { why }).await;
    }

    /// Say `Welcome` to a joiner whose proof opened an invite, and this
    /// machine's home relay. No user's name before both
    /// people have confirmed: the machine's name only.
    async fn welcomes_a_joiner(&self, wire: &mut Wire) -> Result<()> {
        let (name, capabilities) = (self.identity.name().to_string(), pair::own_capabilities());
        let welcome = Welcome { name, user: String::new(), addresses: Vec::new(), capabilities };
        wire.send(&Msg::Welcome(welcome)).await?;
        wire.send_home_relay(self.home_relay()).await
    }

    /// A join's steps before it is taken: the guessing check, the salt, the
    /// proof, and the invite held. Holding it is the last, with nothing
    /// awaited after it, so running out of time never drops the hold.
    async fn proves_the_key_code(
        &self,
        conn: &Connection,
        wire: &mut Wire,
        tag: u16,
        name: &str,
    ) -> Result<(Proved, JoinGuard<'_>), String> {
        let peer = conn.peer();
        let from = conn.remote().source().grouped(address_group);
        // The try is checked and taken in one step, before anything is
        // looked at: joins at once from one address get one between them.
        self.invites.tries.lock().unwrap().reserve(from, Instant::now())?;
        let reserved = Reserved { tries: &self.invites.tries, from, settled: false };
        let me = self.identity.key_info().map_err(|e| format!("{e:#}"))?;
        if me.key == *peer.as_bytes() {
            return Err("that is this machine's own key".into());
        }
        let exported = conn.export(yori_net::code::EXPORTER_LABEL).map_err(|e| format!("{e:#}"))?;
        // The salt of the invite whose code has that tag, or a stand-in the
        // same each time: the answer looks alike either way.
        let now = identity::now();
        let tagged = self.identity.read(|t| t.invite_tagged(tag, now).cloned()).flatten();
        wire.send(&Msg::Salt(self.salt_of(tagged.as_ref(), tag))).await.map_err(|e| format!("{e:#}"))?;
        let proof = match wire.recv().await {
            Ok(Msg::Proof(p)) => p,
            // A salt asked for and no proof sent counts as a wrong try: no
            // lookups for free.
            _ => {
                reserved.wrong();
                return Err("a join proves its key code next".into());
            }
        };
        let invite = opened_by(tagged, &proof, exported.expose())?;
        let Some(invite) = invite else {
            reserved.wrong();
            self.join_refusals.note("wrong", || format!("yori: a join from {from} gave a key code that opens nothing"));
            return Err(WRONG_CODE.into());
        };
        drop(reserved);
        // As a name here is made (no control characters, bidi overrides or
        // isolates; never one that reads as a key), as pairing makes one.
        let name = yori_net::name::usable_name(name).unwrap_or_else(|| "unnamed".into());
        let join = crate::session::random_id();
        let (waiter, held) = self.holds_the_invite(invite.id, join)?;
        Ok((Proved { invite, waiter, join, name }, held))
    }

    /// The salt of the invite a tag names, or the one that stands in for none.
    fn salt_of(&self, tagged: Option<&Invite>, tag: u16) -> [u8; 16] {
        if let Some(salt) = tagged.and_then(Invite::salt) {
            return salt.0;
        }
        // Read straight from the store into what wipes it once used.
        let secret = |t: &Trust| t.decoys.as_ref().and_then(|d| yori_net::code::Decoys::from_secret(d.expose()));
        self.invites.decoy(tag, self.identity.read(secret).flatten())
    }

    /// Hold `invite` for `join`, someone waiting to be asked about it.
    fn holds_the_invite(&self, invite: u64, join: u64) -> Result<(Waiter, JoinGuard<'_>), String> {
        let waiting = self.invites.waiting.lock().unwrap();
        let Some(waiter) = waiting.get(&invite).cloned() else {
            return Err("nobody is there to let you in: whoever invited you must be waiting at `yori invite`, so \
                        ask them to run it again"
                .into());
        };
        let Some(held) = JoinGuard::hold(self, invite, join) else {
            return Err("someone else is joining with this key code now: try again in a minute".into());
        };
        Ok((waiter, held))
    }

    /// `Welcome` and the code exchange: both screens show the
    /// same six digits unless a machine is in the middle.
    async fn the_join_code(&self, conn: &Connection, wire: &mut Wire) -> Result<String, String> {
        let me = self.identity.key_info().map_err(|e| format!("{e:#}"))?;
        self.welcomes_a_joiner(wire).await.map_err(|e| format!("{e:#}"))?;
        let peer_key = yori_net::PublicKey::from_bytes(me.key).map_err(|e| format!("{e:#}"))?;
        let session = Session::of(conn, Side::Accepter, peer_key).map_err(|e| format!("{e:#}"))?;
        let code = pair::exchange(Side::Accepter, &session, wire).await.map_err(|e| format!("{e:#}"))?;
        Ok(code.digits())
    }
}
