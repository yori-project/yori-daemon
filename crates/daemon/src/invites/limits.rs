//! The limits on `yori-pair`: the connections read before they say what
//! they are for, the wait an address has after a wrong key code, the wrong
//! codes the machine takes a minute from everyone together, and the salt
//! given for a tag no live invite's code has.

use super::{Invites, MAX_ADDRESSES, READING, WRONG_PER_MINUTE, Waiter, address_wait, stall_wait, turned_away_every};
use crate::{Daemon, log};
use anyhow::Result;
use std::collections::{BTreeMap, VecDeque};
use std::net::IpAddr;
use std::time::{Duration, Instant};
use yori_net::quic::Source;
use yori_proto::ServerMsg;

/// Who is being read on `yori-pair` before saying what they are for, by
/// [`address_group`].
#[derive(Default)]
pub(super) struct Readers {
    reading: std::collections::BTreeSet<Source>,
    /// Addresses whose last connection didn't say `Hello` in time, and when
    /// each may be read again.
    stalled: BTreeMap<Source, Instant>,
    /// Addresses turned away since they were last told of, and whether a
    /// telling is due.
    turned_away: std::collections::BTreeSet<Source>,
    telling: bool,
}

/// What an address is counted as, for the limits on `yori-pair` and on
/// guessing: an IPv4 address itself; an IPv6 one by its /64 (a host is
/// given a /64 and can take any address in it); an IPv4 one written as
/// IPv6 as the IPv4 one.
pub(crate) fn address_group(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
    }
}

/// A `yori-pair` connection being read ([`Invites::start_reading`]):
/// its place goes when this is dropped; unless [`Reading::heard`] was
/// called first, its address then waits [`stall_wait`].
pub(crate) struct Reading<'d> {
    invites: &'d Invites,
    from: Source,
    heard: bool,
}

impl Reading<'_> {
    /// It said something, `Hello` or a first message it is told can't be
    /// read: its address needn't wait.
    pub(super) fn heard(&mut self) {
        self.heard = true;
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        let mut r = self.invites.readers.lock().unwrap();
        r.reading.remove(&self.from);
        if !self.heard && r.stalled.len() < MAX_ADDRESSES {
            r.stalled.insert(self.from, Instant::now() + stall_wait());
        }
    }
}

impl Invites {
    /// A place to read a `yori-pair` connection from `from` (an
    /// [`address_group`]), or why not: at most [`READING`], one from each
    /// address, none from one that stalled just now. A refusal is noted,
    /// and `true` says a telling of those turned away is due (the caller
    /// schedules it).
    pub(super) fn start_reading(&self, from: Source, now: Instant) -> Result<Reading<'_>, (String, bool)> {
        let mut r = self.readers.lock().unwrap();
        r.stalled.retain(|_, at| *at > now);
        let why = if let Some(at) = r.stalled.get(&from) {
            let secs = at.saturating_duration_since(now).as_secs_f64().ceil().max(1.0);
            format!("a connection from your address didn't say what it was for in time: try again in {secs} s")
        } else if r.reading.contains(&from) {
            "another connection from your address is saying what it is for: try again shortly".to_string()
        } else if r.reading.len() >= READING {
            "too many connections to this machine are saying what they are for: try again shortly".to_string()
        } else {
            r.reading.insert(from);
            return Ok(Reading { invites: self, from, heard: false });
        };
        if r.turned_away.len() < MAX_ADDRESSES {
            r.turned_away.insert(from);
        }
        let due = !std::mem::replace(&mut r.telling, true);
        Err((why, due))
    }

    /// The addresses turned away since the last telling, the telling done.
    pub(super) fn take_turned_away(&self) -> std::collections::BTreeSet<Source> {
        let mut r = self.readers.lock().unwrap();
        r.telling = false;
        std::mem::take(&mut r.turned_away)
    }

    /// The salt given for `tag` when no live invite's code has it, from
    /// `kept` (the secret in `trust.json`) if there is one.
    pub(super) fn decoy(&self, tag: u16, kept: Option<yori_net::code::Decoys>) -> [u8; 16] {
        // The kept secret's, so a tag's answer is the same after a restart.
        if let Some(d) = kept {
            return d.salt(tag).0;
        }
        self.decoys.get_or_init(yori_net::code::Decoys::new).salt(tag).0
    }
}

/// Who may guess next.
#[derive(Default)]
pub(super) struct Tries {
    /// Addresses that gave a wrong code, and when each may try again.
    wait_until: BTreeMap<Source, Instant>,
    /// When each of the last minute's wrong codes came, oldest first.
    wrong: VecDeque<Instant>,
    /// Addresses whose try is being checked now: one at a time each, and
    /// each counted against the minute's budget until it is settled.
    checking: std::collections::BTreeSet<Source>,
}

impl Tries {
    /// Take a try for `from`, checked and reserved in one step (so joins
    /// at once from one address get one try between them), or why not.
    /// Settled with [`Tries::settle`].
    pub(super) fn reserve(&mut self, from: Source, now: Instant) -> std::result::Result<(), String> {
        self.forget(now);
        if let Some(at) = self.wait_until.get(&from) {
            let secs = at.saturating_duration_since(now).as_secs_f64().ceil().max(1.0);
            return Err(format!("a wrong key code was tried from your address just now: try again in {secs} s"));
        }
        if self.checking.contains(&from) {
            return Err("another join from your address is being checked: try again in a moment".into());
        }
        if self.wrong.len() + self.checking.len() >= WRONG_PER_MINUTE || self.checking.len() >= MAX_ADDRESSES {
            return Err("too many wrong key codes were tried on this machine: try again in a minute".into());
        }
        self.checking.insert(from);
        Ok(())
    }

    /// The try `from` reserved is checked: `wrong`, it gave a code that
    /// opens nothing (the address waits, and the minute's budget is spent).
    pub(super) fn settle(&mut self, from: Source, wrong: bool, now: Instant) {
        self.checking.remove(&from);
        if !wrong {
            return;
        }
        self.forget(now);
        self.wrong.push_back(now);
        if self.wait_until.len() < MAX_ADDRESSES {
            self.wait_until.insert(from, now + address_wait());
        }
    }

    fn forget(&mut self, now: Instant) {
        self.wait_until.retain(|_, at| *at > now);
        while self.wrong.front().is_some_and(|at| now.duration_since(*at) >= Duration::from_secs(60)) {
            self.wrong.pop_front();
        }
    }
}

impl Daemon {
    /// Say who was turned away on `yori-pair` before saying what they were
    /// for, since the last time: in the log, and to whoever waits at `yori
    /// invite` and the open pairing window's owner (`PairNotice`), so a
    /// port kept busy shows. At most once each
    /// [`turned_away_every`].
    pub(super) fn tell_turned_away(&self) {
        let turned = self.invites.take_turned_away();
        if turned.is_empty() {
            return;
        }
        let n = turned.len();
        let addresses = if n == 1 { "1 address".to_string() } else { format!("{n} addresses") };
        let why = format!(
            "attempts from {addresses} were turned away in the last {} s before saying what they were for (too \
             many at once, or not saying it in time): joins and pairing may have to try again",
            turned_away_every().as_secs()
        );
        let shown: Vec<String> = turned.iter().take(4).map(|a| a.to_string()).collect();
        let more = if n > shown.len() { format!(" and {} more", n - shown.len()) } else { String::new() };
        log!(self.config.log, "yori: {why} ({}{more})", shown.join(", "));
        // Sent without waiting, outside every lock: a full queue drops it.
        let waiters: Vec<Waiter> = self.invites.waiting.lock().unwrap().values().cloned().collect();
        for w in waiters {
            let _ = w.out.try_send((w.channel, ServerMsg::PairNotice { why: why.clone() }));
        }
        self.tell_window(why);
    }
}
