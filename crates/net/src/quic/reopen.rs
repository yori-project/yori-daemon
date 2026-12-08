//! What a connection's congestion controller shares with those who ask of
//! it: what it grants past its window, when the other end last
//! acknowledged anything, and whether a probe may go.

use super::{Asks, REOPEN_BYTES, REOPEN_FOR, not_answering};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// What a connection's [`Reopening`](super::Reopening) shares with those who ask of it
/// ([`Path::send_again`](super::Path::send_again), [`Path::probe`](super::Path::probe), [`Hearing`](super::Hearing)): what it grants
/// past its window, and when the other end last acknowledged anything.
pub(super) struct Reopen {
    /// What [`Path::send_again`](super::Path::send_again) grants: bytes, and until when.
    grant: Mutex<Option<(u64, Instant)>>,
    /// A probe may go, past the window ([`Path::probe`](super::Path::probe)): until quinn
    /// next asks for the window to make one ([`Reopen::passes`]).
    pub(super) probe: AtomicBool,
    /// A probe is going past the window: how many more times the window
    /// is to be answered with no limit. quinn asks for it twice for each
    /// datagram it makes, first whether it fits, then for its pacing
    /// ([`Reopen::passes`]).
    pub(super) passing: AtomicU8,
    /// Told when this end, in an outage of its own way, sends a packet
    /// that only acknowledges ([`Reopen::only_acknowledged`]): whoever
    /// watches sends one the other end must acknowledge
    /// ([`probes_when_asked`](super::probes_when_asked)). Only the end that accepted has one: a
    /// dialer is polled ([`Hearing`](super::Hearing)).
    asks: Option<Asks>,
    /// When something this end sent was last acknowledged (at first, when
    /// the connection began); after [`not_answering`] without that, only
    /// something that needed an acknowledgement counts, or a loss found
    /// that reopens ([`Reopen::acknowledged`]).
    acked_at: Mutex<Instant>,
    /// When the oldest packet an acknowledgement being read acknowledges
    /// was sent ([`Reopen::acknowledged`]).
    oldest_acked: Mutex<Option<Instant>>,
    /// The round trip as last measured before an acknowledgement
    /// ([`Reopen::waited_long`]).
    rtt: Mutex<Duration>,
    /// When the first packet the other end must acknowledge went after
    /// the last acknowledgement ([`Reopen::sent`]).
    pub(super) waiting_since: Mutex<Option<Instant>>,
    /// When the window was last asked for ([`Reopening::window`](super::Reopening::window)): quinn
    /// asks just before it makes a packet the other end must acknowledge
    /// (and for its counts, [`Path::stats`](super::Path::stats)).
    asked: Mutex<Option<Instant>>,
    /// When an acknowledgement ended [`not_answering`] without one, with
    /// nothing in it that had waited long ([`Reopen::waited_long`]), and
    /// whether what went first since the last one had: until the next
    /// packet sent or acknowledgement, for what quinn finds lost with it
    /// ([`Reopen::lost`]).
    silence_ended: Mutex<Option<(Instant, bool)>>,
    /// Told when the other end is heard again after an outage
    /// ([`Hearing::heard_again`](super::Hearing::heard_again); [`Reopen::lost`]).
    pub(super) heard_again: tokio::sync::Notify,
    /// When the window last let a packet past itself on its own
    /// ([`Reopen::may_probe`]).
    probed_at: Mutex<Instant>,
}

/// How long, at least, something must have waited for its acknowledgement
/// to show an outage (with nothing acknowledged for [`not_answering`]),
/// however short the round trip ([`Reopen::waited_long`]).
pub(super) const WAITED: Duration = Duration::from_secs(2);

/// How many datagrams a probe lets past the window ([`Reopen::passes`]):
/// two, so that one of them lost costs nothing. With one, an end with
/// output waiting whose first datagram after the heal was lost stayed
/// unheard until its client's next look, 2.5 s later, and with two lost
/// until the look after that (64 KiB came 3.2 and 5.7 s after the heal,
/// against 0.7 s). An end with nothing
/// waiting sends one small packet, beside the acknowledgement that asked
/// for it.
pub(super) const PROBE_DATAGRAMS: u8 = 2;

/// How many round trips something must have waited for its
/// acknowledgement to show an outage, when that is more than [`WAITED`]
/// ([`Reopen::waited_long`]). On an idle link a packet that needs an
/// acknowledgement gets one a round trip (and the other end's
/// acknowledgement delay, 25 ms at most) after it went; quinn's own loss
/// probe waits about one round trip and four times its variation, so three
/// round trips are past anything not lost on a link that works, steady or
/// not, while far below the outage on any link whose round trip is under
/// 3 s. (quinn shows the round trip, not its loss probe time.)
const WAITED_ROUND_TRIPS: u32 = 3;

/// While nothing has been acknowledged for [`not_answering`], how often
/// at most a connection lets a packet past its window on its own, when it
/// has something to send ([`Reopen::may_probe`]).
pub(super) const PROBE_EVERY: Duration = Duration::from_millis(250);

impl Reopen {
    #[cfg(test)]
    pub(super) fn new(now: Instant) -> Reopen {
        Reopen::asking(now, None)
    }

    pub(super) fn asking(now: Instant, asks: Option<Asks>) -> Reopen {
        Reopen {
            grant: Mutex::new(None),
            probe: AtomicBool::new(false),
            passing: AtomicU8::new(0),
            asks,
            acked_at: Mutex::new(now),
            oldest_acked: Mutex::new(None),
            rtt: Mutex::new(Duration::ZERO),
            waiting_since: Mutex::new(None),
            asked: Mutex::new(None),
            silence_ended: Mutex::new(None),
            heard_again: tokio::sync::Notify::new(),
            probed_at: Mutex::new(now),
        }
    }

    /// Whether the next packet may go past the window, though nobody
    /// asked ([`Path::probe`](super::Path::probe)): once nothing has been acknowledged for
    /// [`not_answering`], at most every [`PROBE_EVERY`]. quinn sends
    /// nothing at all past a full window while data waits, not even the
    /// acknowledgement of what the other end sent: so an end whose window
    /// filled during an outage (a daemon writing output into it) would
    /// stay unheard after the network is back, its peer's probes
    /// unanswered, until its backed-off loss probe fired. Asked when quinn
    /// wants to send something the other end must acknowledge (for
    /// something arriving, a timer, a write), never by a timer of its own;
    /// an end with nothing of the kind to send is never asked
    /// ([`Reopen::only_acknowledged`]).
    pub(super) fn may_probe(&self, now: Instant) -> bool {
        if now.saturating_duration_since(self.acked_at()) < not_answering() {
            return false;
        }
        let mut at = self.probed_at.lock().unwrap_or_else(|e| e.into_inner());
        if now.saturating_duration_since(*at) < PROBE_EVERY {
            return false;
        }
        *at = now;
        true
    }

    /// quinn asks for the window at `now`, to make a datagram the other
    /// end must acknowledge: whether that one goes whatever the window.
    /// [`PROBE_DATAGRAMS`] for each probe asked for ([`Path::probe`](super::Path::probe)) or
    /// let go here ([`Reopen::may_probe`]), never the batch of ten quinn
    /// would fill a limitless window with (14.5 KB each time, which
    /// emptied a daemon's 64 KiB of output into an outage in five of
    /// them). quinn asks twice for each
    /// datagram, whether it fits and then how to pace it, and both are
    /// answered alike; the datagram after the last is asked for anew, and
    /// so is the next once quinn says what it sent
    /// ([`Reopening::on_sent`](super::Reopening::on_sent)).
    pub(super) fn passes(&self, now: Instant) -> bool {
        let left = |n: u8| n.checked_sub(1);
        if self.passing.try_update(Ordering::Relaxed, Ordering::Relaxed, left).is_ok() {
            return true;
        }
        if self.probe.swap(false, Ordering::Relaxed) || self.may_probe(now) {
            self.passing.store(2 * PROBE_DATAGRAMS - 1, Ordering::Relaxed);
            return true;
        }
        false
    }

    /// A packet that only acknowledges went at `now` (or a loss probe:
    /// quinn asks for the window before neither, [`Reopen::asked_since`]).
    /// The other end needn't acknowledge it. An end that has had nothing
    /// acknowledged for [`not_answering`], and whose first packet since
    /// has waited long for it ([`Reopen::waited_long`]), is in an outage
    /// of its own way, and may have nothing more to send: all it wrote is
    /// in flight, lost. Then quinn never asks for its window
    /// ([`Reopen::may_probe`]), so after the heal it answers what it hears
    /// with acknowledgements alone, gets none back, finds nothing lost,
    /// and its output waits for its next keepalive (one after the last
    /// packet it sent or heard) or its backed-off loss probe: 2.5 to 5.6 s
    /// after its client heard it again.
    /// So whoever watches is told to send a packet the other end must
    /// acknowledge ([`probes_when_asked`](super::probes_when_asked)), at most every [`PROBE_EVERY`]:
    /// one for each packet answered, never on a timer, and never on an
    /// idle link, where nothing waits long. Whether one is asked for:
    /// never by a dialer's controller, which has nobody to ask.
    pub(super) fn only_acknowledged(&self, now: Instant) -> bool {
        let Some(asks) = &self.asks else { return false };
        if !self.cut_off(now) {
            return false;
        }
        let mut at = self.probed_at.lock().unwrap_or_else(|e| e.into_inner());
        if now.saturating_duration_since(*at) < PROBE_EVERY {
            return false;
        }
        *at = now;
        asks.notify_one();
        true
    }

    /// Whether this end's own way looks cut, as of `now`: nothing it sent
    /// has been acknowledged for [`not_answering`], and the first packet
    /// since that needed an acknowledgement has waited long for one
    /// ([`Reopen::waited_long`]). Whether it hears the other end says
    /// nothing of this: with only its own way cut it hears it all along.
    /// Never on an idle link that works: there an end may go
    /// [`not_answering`] and a round trip between acknowledgements, but
    /// nothing it sent waits longer than a round trip. What waits needn't
    /// be anything written: an end's own keepalive, lost in the outage,
    /// waits too (it goes once the other end's packets come more than a
    /// keepalive apart, as they do when that end's loss probes back off).
    pub(super) fn cut_off(&self, now: Instant) -> bool {
        if now.saturating_duration_since(self.acked_at()) < not_answering() {
            return false;
        }
        let waiting = *self.waiting_since.lock().unwrap_or_else(|e| e.into_inner());
        waiting.is_some_and(|sent| self.waited_long(now.saturating_duration_since(sent)))
    }

    /// Something was sent at `now`, `eliciting` when the other end must
    /// acknowledge it: whatever the last acknowledgement found lost, it
    /// found already ([`Reopen::lost`]); and the first such packet after
    /// the last acknowledgement is what has waited longest for the next
    /// one, acknowledged or found lost with it.
    pub(super) fn sent(&self, now: Instant, eliciting: bool) {
        *self.silence_ended.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if eliciting {
            self.waiting_since.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(now);
        }
    }

    /// The window was asked for: now.
    pub(super) fn asked(&self) {
        *self.asked.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
    }

    /// Whether what quinn sends at `now` needs an acknowledgement: it
    /// asked for the window since `now`, which it takes before making the
    /// packets it sends then (a look at its counts is no asking,
    /// [`looking`](super::looking)), and asks only before a packet
    /// the other end must acknowledge, never before one that only
    /// acknowledges. A loss probe goes without asking, but only while
    /// something sent before it still waits.
    pub(super) fn asked_since(&self, now: Instant) -> bool {
        self.asked.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|at| at >= now)
    }

    /// A packet sent at `sent` is acknowledged by the acknowledgement being
    /// read, the round trip measured until then being `rtt`.
    pub(super) fn acknowledges(&self, sent: Instant, rtt: Duration) {
        *self.rtt.lock().unwrap_or_else(|e| e.into_inner()) = rtt;
        let mut oldest = self.oldest_acked.lock().unwrap_or_else(|e| e.into_inner());
        *oldest = Some(oldest.map_or(sent, |o| o.min(sent)));
    }

    /// An acknowledgement was read at `now`. After [`not_answering`] with
    /// none, the other end is heard again after an outage when something
    /// that waited long for one is in it ([`Reopen::waited_long`]), or is found lost
    /// with it ([`Reopen::lost`]): what waits may go at once past the
    /// window, as [`Path::send_again`](super::Path::send_again) grants, and whoever hears the
    /// connection is told. The acknowledgement is of something sent after
    /// what went into the outage, so what was lost is found lost now and
    /// sent again: this is how the end that
    /// doesn't poll (the daemon) reopens, with no timer of its own.
    ///
    /// The 10 s are counted from the last acknowledgement, whatever was
    /// sent since, so an outage counts
    /// wherever it falls among the keepalives. Something that waited is
    /// what tells an outage from an idle link: there one end's keepalives
    /// may be acknowledged only some 10 s and a round trip apart (each
    /// end's keepalive is put off by what it hears and what it sends), but
    /// each within a round trip of being sent, and nothing is lost. Only
    /// packets that need an acknowledgement count: quinn tells the
    /// controller of every packet sent, and the acknowledgements this end
    /// sends meanwhile need none and get none.
    ///
    /// Nor does an acknowledgement of nothing but such packets end the
    /// silence (quinn tells the controller only of the packets acknowledged
    /// that needed it, [`Reopen::acknowledges`]): the other end
    /// acknowledges what only acknowledged in passing, with the next thing
    /// it sends, so after an outage its first packet may acknowledge one
    /// this end sent just before the cut, older than anything sent into
    /// the outage, and find none of that lost. Ending the silence then
    /// left the acknowledgement that did find it lost a round trip later
    /// with no silence before it: no allowance, and the output went at the
    /// pace of a window shrunk by the losses, some 3 s late. Such an
    /// acknowledgement may still reopen, should quinn find a loss with it
    /// ([`Reopen::lost`]); otherwise the silence lasts until something that
    /// needed an acknowledgement is acknowledged.
    pub(super) fn acknowledged(&self, now: Instant) {
        let mut acked = self.acked_at.lock().unwrap_or_else(|e| e.into_inner());
        let silent = now.saturating_duration_since(*acked) >= not_answering();
        let oldest = self.oldest_acked.lock().unwrap_or_else(|e| e.into_inner()).take();
        let waited = oldest.is_some_and(|sent| self.waited_long(now.saturating_duration_since(sent)));
        let mut waiting = self.waiting_since.lock().unwrap_or_else(|e| e.into_inner());
        let first_waited = waiting.is_some_and(|sent| self.waited_long(now.saturating_duration_since(sent)));
        if silent && oldest.is_none() {
            *self.silence_ended.lock().unwrap_or_else(|e| e.into_inner()) = Some((now, first_waited));
            return;
        }
        *waiting = None;
        drop(waiting);
        if silent && waited {
            self.reopens(now);
        }
        *self.silence_ended.lock().unwrap_or_else(|e| e.into_inner()) =
            (silent && !waited).then_some((now, first_waited));
        *acked = now;
    }

    /// quinn found packets lost at `now`, with an acknowledgement:
    /// `persistent` when two that the other end had to acknowledge went
    /// unacknowledged more than three loss-probe times apart (some 1 s at
    /// 150 ms each way), nothing acknowledged between them. After an
    /// acknowledgement that ended [`not_answering`] without one, that is an
    /// outage too: what went into it was lost, not delivered late
    /// ([`Reopen::acknowledged`]). So is any loss then, when the first
    /// packet that needed an acknowledgement after the last one had waited
    /// long ([`Reopen::waited_long`]): it is lost (or it would be in the
    /// acknowledgement, which would have reopened). An end that hears the
    /// other all along (only its own way cut) sends no keepalive into the
    /// outage, so what it lost may be only what it wrote shortly before
    /// the heal and the loss probes after it, less than three loss-probe
    /// times apart.
    pub(super) fn lost(&self, now: Instant, persistent: bool) {
        let ended = self.silence_ended.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some((at, first_waited)) = ended
            && at == now
            && (persistent || first_waited)
        {
            self.reopens(now);
            // Heard again: the silence has ended, if the acknowledgement
            // was of nothing that needed one and left it.
            let mut acked = self.acked_at.lock().unwrap_or_else(|e| e.into_inner());
            *acked = (*acked).max(now);
            *self.waiting_since.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    fn reopens(&self, now: Instant) {
        self.grant(REOPEN_BYTES, now + REOPEN_FOR);
        self.heard_again.notify_one();
    }

    /// Whether a packet acknowledged `waited` after it went waited long: an
    /// outage, not a round trip ([`WAITED`], [`WAITED_ROUND_TRIPS`]).
    fn waited_long(&self, waited: Duration) -> bool {
        let rtt = *self.rtt.lock().unwrap_or_else(|e| e.into_inner());
        waited >= WAITED.max(rtt * WAITED_ROUND_TRIPS)
    }

    pub(super) fn acked_at(&self) -> Instant {
        *self.acked_at.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The bytes granted, as of `now`: none once spent or past its time.
    pub(super) fn left(&self, now: Instant) -> u64 {
        let mut grant = self.grant.lock().unwrap_or_else(|e| e.into_inner());
        match *grant {
            Some((bytes, until)) if now < until && bytes > 0 => bytes,
            Some(_) => {
                *grant = None;
                0
            }
            None => 0,
        }
    }

    pub(super) fn grant(&self, bytes: u64, until: Instant) {
        *self.grant.lock().unwrap_or_else(|e| e.into_inner()) = Some((bytes, until));
    }

    pub(super) fn acked(&self, now: Instant, bytes: u64) {
        let mut grant = self.grant.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((left, until)) = grant.as_mut() {
            *left = left.saturating_sub(bytes);
            if *left == 0 || now >= *until {
                *grant = None;
            }
        }
    }

    /// The bytes granted, without asking the time (quinn asks for the
    /// window without one): [`Reopen::left`], called on every send and
    /// acknowledgement, ends a grant past its time.
    pub(super) fn bytes(&self) -> u64 {
        self.grant.lock().unwrap_or_else(|e| e.into_inner()).map_or(0, |(bytes, _)| bytes)
    }
}
