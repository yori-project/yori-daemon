//! A pairing window (`PairOpen`): opened by an Owner on a channel of its
//! own, each `yori-pair` connection that arrives taken through the window's
//! limits one attempt at a time, and the window's end.

use super::accept::{Arrived, Reached};
use super::unfinished::Unfinished;
use super::{
    Arrival, Arriving, FAILURES, MAX_RECENT, Telling, WINDOW, Window, WindowGuard, close_wait, pairing_owner_only,
};
use crate::{Conn, Credit, Daemon, Lane, log};
use anyhow::{Result, bail};
use std::sync::Weak;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::Instant;
use yori_net::pair::{Hello, NO_WINDOW, Wire};
use yori_net::quic::{Connection, Source};
use yori_net::relay::KeyAddress;
use yori_proto::{PairEnd, ServerMsg};

/// What a dialer is told while another pairing is under way here, in its
/// words: it shows them as they are.
const BUSY: &str = "another pairing is in progress on that machine: try again once it is done";

impl Daemon {
    /// `PairOpen`: open a pairing window here, on a channel of its own,
    /// answered once the daemon listens for it. With `anywhere`, this
    /// machine's `y1:` address, the window is for a machine outside its
    /// networks.
    pub(crate) async fn pair_open(&self, conn: &Conn, id: u64, anywhere: Option<KeyAddress>) -> Result<()> {
        pairing_owner_only(conn)?;
        self.not_handing_over()?;
        let opened_by = conn.peer.letter_device(conn.caller, self.pairing_key()?.public());
        conn.free_channel()?;
        let (arrivals, arriving) = mpsc::channel(1);
        let (notices, noticed) = mpsc::channel(8);
        let serial = {
            let mut p = self.pairings.lock().unwrap();
            if p.window.is_some() {
                bail!("a pairing window is already open on this machine: pair with it, or wait until it closes");
            }
            p.serials += 1;
            let serial = p.serials;
            let until = std::time::Instant::now() + WINDOW;
            p.window = Some(Window {
                serial,
                until,
                busy: false,
                anywhere: anywhere.is_some(),
                arrivals,
                notices,
                opened_by,
                unfinished: Unfinished::of(self.config.pair_unfinished),
            });
            serial
        };
        let guard = WindowGuard { daemon: self.me.clone(), serial };
        // It listens now, or says why it can't.
        self.trust_changed().await;
        let listening = self.listening.lock().unwrap().addresses.clone();
        if listening.is_empty() && self.listening.lock().unwrap().supervised {
            drop(guard);
            let why = self.listening.lock().unwrap().why_not.clone().unwrap_or_else(|| self.not_listening_why());
            bail!("nobody could dial this machine: it doesn't listen on the network ({why})");
        }
        let (answers, answered) = mpsc::channel(4);
        let me = self.me.clone();
        let out = conn.out.clone();
        let first = ServerMsg::Pairing { id, pairing: self.pairing_info(Some(WINDOW), anywhere)? };
        let task = move |channel| -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
            Box::pin(run_window(me, Telling { out, channel }, guard, arriving, answered, noticed))
        };
        self.open_lane(conn, Credit::new(), Lane::Pairing(answers), first, task).await?;
        log!(self.config.log, "yori: a pairing window is open for {} minutes", WINDOW.as_secs() / 60);
        Ok(())
    }

    /// The window `serial` has ended: nothing more is taken for it, and
    /// whether to listen is decided again.
    pub(super) fn end_window(&self, serial: u64) {
        let ended = {
            let mut p = self.pairings.lock().unwrap();
            match &p.window {
                Some(w) if w.serial == serial => {
                    p.window = None;
                    true
                }
                _ => false,
            }
        };
        if ended {
            self.decide_listening_again();
        }
    }

    /// A `yori-pair` connection that completed its handshake: taken by the
    /// open window, within the limits, or refused saying why
    /// before anything is read from it.
    pub(crate) fn pair_arrived(&self, conn: Connection) {
        self.pair_arrived_with(conn, None, Instant::now());
    }

    /// As [`Daemon::pair_arrived`], for a connection whose stream and
    /// `Hello` were read already (`read`), by the one that routes
    /// `yori-pair` connections by what they are for.
    pub(crate) fn pair_arrived_with(&self, conn: Connection, read: Option<(Wire, Hello)>, since: Instant) {
        let from = conn.remote().source();
        let mine = self.identity.device_key().map(|k| k.public()).ok();
        let spacing = self.config.pair_spacing;
        let arrival = {
            let mut p = self.pairings.lock().unwrap();
            let now = std::time::Instant::now();
            p.recent.retain(|_, at| now.duration_since(*at) < spacing);
            let recent = p.recent.contains_key(&from);
            let full = p.recent.len() >= MAX_RECENT;
            match p.window.as_mut() {
                None => Arrival::Refuse(NO_WINDOW.into()),
                Some(w) if w.until <= now => Arrival::Refuse(NO_WINDOW.into()),
                Some(_) if Some(conn.peer()) == mine => {
                    Arrival::Refuse("that is this machine's own key: a machine never pairs with itself".into())
                }
                Some(w) if w.busy => Arrival::Busy,
                Some(w) if let Some(why) = past_its_limits(w, &from, recent.then_some(spacing), full) => {
                    Arrival::TurnAway(why)
                }
                Some(w) => {
                    w.busy = true;
                    match w.arrivals.try_send(Arriving { conn, read, since, source: from }) {
                        Ok(()) => {
                            p.recent.insert(from, now);
                            return;
                        }
                        Err(e) => {
                            w.busy = false;
                            let conn = e.into_inner().conn;
                            drop(p);
                            conn.turn_away(BUSY);
                            return;
                        }
                    }
                }
            }
        };
        // The window's client hears of each one turned away: one that
        // keeps the window busy, or knocks again and again, shows.
        let noticed = match &arrival {
            Arrival::Refuse(_) => None,
            Arrival::TurnAway(why) => Some(why.as_str()),
            Arrival::Busy => Some("another pairing is in progress here"),
        };
        if let Some(why) = noticed
            && let Some(w) = self.pairings.lock().unwrap().window.as_ref()
        {
            let _ = w.notices.try_send(format!("an attempt from {from} was turned away: {why}"));
        }
        match arrival {
            Arrival::Refuse(why) => conn.refuse(&why),
            Arrival::TurnAway(why) => conn.turn_away(&why),
            Arrival::Busy => conn.turn_away(BUSY),
        }
    }

    /// The window `serial` has finished an attempt from `from`: it may take
    /// another, and `from`'s spacing runs from now (an attempt held open
    /// long is followed by the full spacing, not none). Whether the window
    /// closes, the attempt having `reached` the exchange and no further:
    /// counted before the window may take another.
    fn attempt_done(&self, serial: u64, from: Source, reached: Option<Reached>) -> bool {
        let mut p = self.pairings.lock().unwrap();
        p.recent.insert(from, std::time::Instant::now());
        if let Some(w) = p.window.as_mut().filter(|w| w.serial == serial) {
            w.busy = false;
            return reached == Some(Reached::Exchange) && w.unfinished.made(from);
        }
        false
    }
}

/// Why the window `w` takes no attempt from `from` now, if it is past a
/// limit: it made one within `spacing`, too many of its broke off, or too
/// many addresses (`full`) made one lately.
fn past_its_limits(w: &Window, from: &Source, spacing: Option<Duration>, full: bool) -> Option<String> {
    if let Some(spacing) = spacing {
        let seconds = spacing.as_secs().max(1);
        return Some(format!("one pairing attempt from an address per {seconds} s: try again shortly"));
    }
    if w.unfinished.all_made(from) {
        return Some("too many pairing attempts from this address broke off: it must wait for another window".into());
    }
    full.then(|| "too many pairing attempts: try again shortly".into())
}

fn too_many_broke_off(in_all: u32) -> String {
    format!(
        "{in_all} pairing attempts broke off before a code was shown, as someone between the two machines would: \
         the pairing window is closed (run `yori pair` to open another)"
    )
}

/// Aborts its task when dropped.
struct Abort(tokio::task::JoinHandle<()>);

impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What is turned away, told as it happens, attempt or not.
fn tell_notices(telling: Telling, mut noticed: mpsc::Receiver<String>) -> Abort {
    Abort(tokio::spawn(async move {
        while let Some(why) = noticed.recv().await {
            telling.tell_now(ServerMsg::PairNotice { why });
        }
    }))
}

/// A window's task: each attempt that arrives, one at a time, until one
/// pairs, [`FAILURES`] fail, [`WINDOW`] passes, or its channel or
/// connection closes (`guard` ends it then).
async fn run_window(
    daemon: Weak<Daemon>,
    telling: Telling,
    guard: WindowGuard,
    mut arriving: mpsc::Receiver<Arriving>,
    mut answers: mpsc::Receiver<(u64, bool)>,
    noticed: mpsc::Receiver<String>,
) {
    let _telling_notices = tell_notices(telling.clone(), noticed);
    let deadline = Instant::now() + WINDOW;
    let mut failures = 0;
    let why = loop {
        let Arriving { conn, read, since, source } = tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                break format!("nobody paired within {} minutes: the pairing window is closed", WINDOW.as_secs() / 60);
            }
            _ = telling.out.closed() => return,
            conn = arriving.recv() => match conn {
                Some(conn) => conn,
                None => return,
            },
        };
        let Some(d) = daemon.upgrade() else { return };
        let from = conn.remote();
        let attempt = d.accept_attempt(&conn, Arrived { read, since }, &telling, &mut answers).await;
        let reached = attempt.as_ref().err().map(|(reached, _)| *reached);
        let closes = d.attempt_done(guard.serial, source, reached);
        // The connection is closed once the other end has read the last
        // word, or soon after, in the background: the window goes on.
        tokio::spawn(async move { conn.close_within(close_wait()).await });
        match attempt {
            // One that ended before its code was shown doesn't count towards
            // the failures; its owner is told. One
            // that reached the exchange is bounded apart (`unfinished.rs`).
            Err((Reached::Nothing | Reached::Exchange, e)) => {
                log!(d.config.log, "yori: a pairing attempt from {from} ended before its code was shown: {e:#}");
                telling.tell_now(ServerMsg::PairNotice {
                    why: format!("an attempt from {} ended before a code was shown: {e:#}", from.source()),
                });
                if closes {
                    break too_many_broke_off(d.config.pair_unfinished.in_all);
                }
            }
            Ok((device, letter)) => {
                d.end_window(guard.serial);
                let let_in_by = letter.map(|by| *by.as_bytes());
                let end =
                    PairEnd::Paired { name: device.name.clone(), fingerprint: device.key.fingerprint(), let_in_by };
                if telling.tell(ServerMsg::PairEnded(end)).await.is_err() {
                    return;
                }
                break format!("paired with {}: the pairing window is closed", device.name);
            }
            Err((Reached::Code, e)) => {
                failures += 1;
                let why = format!("{e:#}");
                log!(d.config.log, "yori: a pairing attempt from {from} failed: {why}");
                drop(d);
                if telling.tell(ServerMsg::PairEnded(PairEnd::Refused(why))).await.is_err() {
                    return;
                }
                if failures >= FAILURES {
                    break format!(
                        "{FAILURES} pairing attempts failed: the pairing window is closed (run `yori pair` to open \
                         another)"
                    );
                }
            }
        }
    };
    drop(guard);
    let _ = telling.tell(ServerMsg::PairClosed { why }).await;
}
