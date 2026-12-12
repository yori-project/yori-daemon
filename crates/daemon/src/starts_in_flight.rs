//! Starts in flight. A terminal's program runs, and may call the daemon,
//! as soon as its holder starts it, a moment before the daemon lists the
//! terminal. So the terminal's record, with its token and who started it,
//! is kept and written down before its holder is asked
//! ([`Daemon::record_start`]): a call its program makes meanwhile waits
//! for the start to settle (at most [`CALLER_WAITS`], then it is refused)
//! and acts as its starter, and a daemon that crashes or hands over
//! meanwhile leaves the next one the record, which then adopts the
//! terminal as its starter's.

use crate::grant::RecordedStarter;
use crate::link::Link;
use crate::state::{InSession, TerminalRecord};
use crate::terminal::Place;
use crate::{Daemon, test_hooks};
use anyhow::{Context as _, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::timeout;
use yori_proto::holder::ToHolder;

/// How long a call from inside a terminal waits for the terminal's start
/// to settle before it is refused at its greeting.
const CALLER_WAITS: Duration = Duration::from_secs(30);

/// How long a hand-over waits for the starts in flight to settle before
/// it seals the records anyway: each start's record, written before its
/// program started, covers it.
const HAND_OVER_WAITS: Duration = Duration::from_secs(5);

/// The starts in flight, by their terminals' tokens.
#[derive(Default)]
pub(crate) struct StartsInFlight(watch::Sender<BTreeSet<String>>);

/// Whose a token is: its terminal (its id, listed or not) and who started
/// it, as its record (or, once its program ended, the daemon) keeps them.
pub(crate) struct TokenOwner {
    pub(crate) terminal: Option<u64>,
    pub(crate) starter: RecordedStarter,
}

/// The terminal at `address` whose start didn't settle within the bound.
pub(crate) struct StillStarting {
    pub(crate) address: String,
}

impl Daemon {
    /// Terminal `place`'s start as `id` of `link`'s holder, with `token` in
    /// its program's environment, started by `starter`: its record kept and
    /// written down before its holder is asked, and in flight until the
    /// returned start settles or is dropped. One whose record can't be
    /// written (the disk refuses, or this daemon has handed over) isn't
    /// started: after a crash or a restart, a program running with no
    /// record would be found by no one, and a call from it would act as
    /// the owner. `None`: a terminal of that holder is still recorded as
    /// `id` (one a crash left), so the start takes the next id. A `token`
    /// another record or an ended terminal has is never taken (two
    /// terminals sharing one would act as each other's starters): the start
    /// gets a fresh one, its own ([`StartInFlight::token`]).
    pub(crate) async fn record_start(
        &self,
        link: &Arc<Link>,
        id: u64,
        place: &Place,
        token: &str,
        starter: RecordedStarter,
    ) -> Result<Option<StartInFlight>> {
        let key = (link.hello.instance, id);
        let record = TerminalRecord {
            socket: link.socket_name(),
            instance: link.hello.instance,
            terminal: id,
            name: place.address(),
            token: String::new(),
            program_session: None,
            cgroup: None,
            session: Some(InSession {
                session: place.session,
                id: place.id,
                number: place.number,
                name: place.name.clone(),
            }),
            seen: Vec::new(),
            turns: 0,
            conversation: None,
            holder_major: link.speaks.major(),
            starter,
            ending_by: None,
        };
        let token = {
            let mut records = self.records.lock().unwrap();
            if records.contains_key(&key) {
                return Ok(None);
            }
            let token = self.unused_token(&records, token)?;
            records.insert(key, TerminalRecord { token: token.clone(), ..record });
            token
        };
        self.starts_in_flight.0.send_modify(|starts| {
            starts.insert(token.clone());
        });
        let (daemon, link) = (self.me.clone(), link.clone());
        let start = StartInFlight { daemon, link, key, token, flight: Flight::NeverRan };
        self.records_written().await.context("it wasn't started: its record couldn't be written")?;
        Ok(Some(start))
    }

    /// `proposed`, or, if a record in `records` or an ended terminal has
    /// it, a fresh token no one has.
    fn unused_token(&self, records: &BTreeMap<(u64, u64), TerminalRecord>, proposed: &str) -> Result<String> {
        let taken = |token: &str| {
            records.values().any(|r| r.token == token)
                || self.ended_tokens.lock().unwrap().iter().any(|e| e.token == token)
        };
        let mut token = proposed.to_string();
        while taken(&token) {
            token = self.token_key.new_token()?;
        }
        Ok(token)
    }

    /// Whose `token` is, once its terminal's start has settled: a call
    /// made while it is in flight waits, at most [`CALLER_WAITS`]. The
    /// records are looked at first, then the ended terminals' tokens (a
    /// record's token is kept as ended before the record goes), so a token
    /// the daemon knows is always found. `None`: none of its terminals'.
    pub(crate) async fn owner_of_token(&self, token: &str) -> Result<Option<TokenOwner>, StillStarting> {
        let mut starts = self.starts_in_flight.0.subscribe();
        if let Some(address) = self.in_flight(token, &starts) {
            self.stops.caller_waits_for_start();
            let within = test_hooks::settings::starts_settle_within(&self.config, CALLER_WAITS);
            if timeout(within, starts.wait_for(|starts| !starts.contains(token))).await.is_err() {
                self.stops.caller_refused_mid_start();
                return Err(StillStarting { address });
            }
        }
        Ok(self.recorded_owner(token).or_else(|| self.ended_owner(token)))
    }

    /// Wait, at most [`HAND_OVER_WAITS`], for every start in flight to
    /// settle. False if one hadn't.
    pub(crate) async fn starts_settled(&self) -> bool {
        let within = test_hooks::settings::starts_settle_within(&self.config, HAND_OVER_WAITS);
        let mut starts = self.starts_in_flight.0.subscribe();
        timeout(within, starts.wait_for(BTreeSet::is_empty)).await.is_ok()
    }

    /// The address of the terminal whose start, carrying `token`, is in
    /// flight, if one is.
    fn in_flight(&self, token: &str, starts: &watch::Receiver<BTreeSet<String>>) -> Option<String> {
        if !starts.borrow().contains(token) {
            return None;
        }
        let records = self.records.lock().unwrap();
        records.values().find(|r| r.token == token).map(|r| r.name.clone())
    }

    /// The record of a start whose program never ran goes, if it is still
    /// the one at `key` carrying `token`.
    fn forget_start(&self, key: (u64, u64), token: &str) {
        let mut records = self.records.lock().unwrap();
        if records.get(&key).is_some_and(|r| r.token == token) {
            records.remove(&key);
            drop(records);
            self.save_records();
        }
    }

    /// The record of a start given up once its program may have run goes,
    /// if it is still the one at `key` carrying `token`: its token is kept
    /// as an ended terminal's first, so a call looking at both in turn
    /// always finds it.
    fn unrecord_start(&self, key: (u64, u64), token: &str) {
        let mut records = self.records.lock().unwrap();
        let Some(r) = records.get(&key).filter(|r| r.token == token) else { return };
        self.ended_token(r);
        records.remove(&key);
        drop(records);
        self.save_records();
    }

    fn recorded_owner(&self, token: &str) -> Option<TokenOwner> {
        let records = self.records.lock().unwrap();
        let r = records.values().find(|r| r.token == token)?;
        Some(TokenOwner { terminal: r.session.as_ref().map(|s| s.id), starter: r.starter })
    }

    fn ended_owner(&self, token: &str) -> Option<TokenOwner> {
        let ended = self.ended_tokens.lock().unwrap();
        let e = ended.iter().find(|e| e.token == token)?;
        Some(TokenOwner { terminal: Some(e.terminal), starter: e.starter })
    }
}

/// A start in flight ([`Daemon::record_start`]) until it settles or is
/// dropped. Dropped before its holder was asked, or refused by it, its
/// record goes: its program never ran. Dropped once its holder was asked
/// (given up, or the request waiting for it cancelled), its program may
/// run: its holder is told to end it, since no record will name it, and
/// its token is kept as an ended terminal's, naming its starter, as its
/// record goes.
pub(crate) struct StartInFlight {
    daemon: Weak<Daemon>,
    link: Arc<Link>,
    key: (u64, u64),
    /// Its terminal's token: its record is the one at `key` only while
    /// that carries it.
    token: String,
    flight: Flight,
}

/// How far a start in flight got.
#[derive(Clone, Copy)]
enum Flight {
    /// Its holder wasn't asked, or refused: its program never ran.
    NeverRan,
    /// Its holder was asked: its program may run.
    MayHaveRun,
    /// Listed and recorded, or left to its holder's sweep.
    Settled,
}

impl StartInFlight {
    /// Its terminal's token.
    pub(crate) fn token(&self) -> &str {
        &self.token
    }

    /// Its holder is asked to start its program.
    pub(crate) fn sent(&mut self) {
        self.flight = Flight::MayHaveRun;
    }

    /// Its holder refused: its program never ran.
    pub(crate) fn refused(mut self) {
        self.flight = Flight::NeverRan;
    }

    /// Its holder went before answering: whatever its program started is
    /// ended, and its token kept as an ended terminal's, as for any
    /// terminal whose holder is gone.
    pub(crate) fn holder_gone(mut self) {
        self.flight = Flight::Settled;
        if let Some(d) = self.daemon.upgrade() {
            let (key, token) = (self.key, &self.token);
            d.sweep_records(|r| (r.instance, r.terminal) == key && r.token == *token);
        }
    }

    /// Its terminal is listed and its record complete.
    pub(crate) fn settled(mut self) {
        self.flight = Flight::Settled;
    }
}

impl Drop for StartInFlight {
    fn drop(&mut self) {
        let Some(d) = self.daemon.upgrade() else { return };
        match self.flight {
            Flight::NeverRan => d.forget_start(self.key, &self.token),
            Flight::MayHaveRun => {
                self.link.send(ToHolder::Kill { id: self.key.1 });
                d.unrecord_start(self.key, &self.token);
            }
            Flight::Settled => {}
        }
        // Last: a call waiting for it then finds its record, or its token
        // kept as ended.
        d.starts_in_flight.0.send_modify(|starts| {
            starts.remove(&self.token);
        });
    }
}

#[cfg(test)]
mod tests;
