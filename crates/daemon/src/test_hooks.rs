//! Places a test stops the daemon at, to see what goes on meanwhile (a
//! session ending as a `Leave` looks for it, a removal as a `Welcome` is
//! written). Only a build with the `test-hooks` feature has them: the
//! daemon's own tests, and the scenario harness's build, so the workspace
//! builds one way (docs/engineering/testing.md, "One build"). In any other
//! build nothing is kept here, and every stop passes at once. So are what
//! tests see of the daemon that nothing else may (how many ended
//! terminals' last screens have settled) and the settings only a test
//! gives it (`Config::no_screens`, `Config::before_pruning`).

use crate::Config;
#[cfg(feature = "test-hooks")]
use crate::Daemon;
#[cfg(feature = "test-hooks")]
use holds::{HoldEnded, Pause};
#[cfg(feature = "test-hooks")]
use std::sync::{Arc, Mutex};

#[cfg(feature = "test-hooks")]
pub mod holds;

/// Where the daemon stops, as a test asked.
#[derive(Default)]
pub(crate) struct Stops {
    #[cfg(feature = "test-hooks")]
    asked: Asked,
    /// How many ended terminals' last screens were written down or left
    /// out ([`Daemon::last_screens_settled`]).
    #[cfg(feature = "test-hooks")]
    last_screens: tokio::sync::watch::Sender<u64>,
}

/// Whether no screen may be made for any terminal the daemon adopts
/// (`Config::no_screens`).
#[cfg(feature = "test-hooks")]
pub(crate) fn no_screens(config: &Config) -> bool {
    config.no_screens
}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn no_screens(_: &Config) -> bool {
    false
}

/// A starting daemon, once every holder has been tried and before it
/// prunes the exited screens (`Config::before_pruning`).
#[cfg(feature = "test-hooks")]
pub(crate) fn before_pruning(config: &Config) {
    if let Some(hold) = &config.before_pruning {
        hold.hold();
    }
}

#[cfg(not(feature = "test-hooks"))]
pub(crate) fn before_pruning(_: &Config) {}

/// What a test asked for, each slot set by its `Daemon::pause_*`.
#[cfg(feature = "test-hooks")]
#[derive(Default)]
struct Asked {
    after_join: Mutex<Option<Arc<tokio::sync::Notify>>>,
    in_leave: Mutex<Option<Arc<Pause>>>,
    before_cut_off: Mutex<Option<Arc<Pause>>>,
    after_requests_stopped: Mutex<Option<Arc<Pause>>>,
    after_admit: Mutex<Option<Arc<Pause>>>,
    before_welcome: Mutex<Option<Arc<Pause>>>,
    before_letting_go: Mutex<Option<Arc<Pause>>>,
    in_pinning: Mutex<Option<Arc<Pause>>>,
    when_behind: Mutex<Option<Arc<Pause>>>,
    before_removing: Mutex<Option<Arc<HoldEnded>>>,
    before_applying: Mutex<Option<Arc<HoldEnded>>>,
    before_writing: Mutex<Option<Arc<HoldEnded>>>,
    before_writing_records: Mutex<Option<Arc<HoldEnded>>>,
    before_recording_start: Mutex<Option<Arc<HoldEnded>>>,
    before_listing_start: Mutex<Option<Arc<HoldEnded>>>,
    after_sealing: Mutex<Option<Arc<HoldEnded>>>,
    while_changing_key: Mutex<Option<Arc<HoldEnded>>>,
}

/// Where a channel attached stops, should it find its credit short
/// (`Daemon::pause_when_behind`).
#[derive(Clone)]
pub(crate) struct WhenBehind {
    #[cfg(feature = "test-hooks")]
    pause: Option<Arc<Pause>>,
}

impl WhenBehind {
    pub(crate) async fn stop(&self) {
        #[cfg(feature = "test-hooks")]
        if let Some(pause) = &self.pause {
            pause.hold().await;
        }
    }
}

impl Stops {
    /// An ended terminal's last screen was written down or left out.
    pub(crate) fn last_screen_settled(&self) {
        #[cfg(feature = "test-hooks")]
        self.last_screens.send_modify(|n| *n += 1);
    }

    /// Each `Attach`, between joining its terminal and sending `Attached`.
    pub(crate) async fn after_join(&self) {
        #[cfg(feature = "test-hooks")]
        {
            let pause = self.asked.after_join.lock().unwrap().clone();
            if let Some(pause) = pause {
                pause.notified().await;
            }
        }
    }

    /// The next `Leave`, before it looks for its session.
    pub(crate) async fn in_leave(&self) {
        #[cfg(feature = "test-hooks")]
        stop(&self.asked.in_leave).await;
    }

    /// The next connection let in by its key over the network, before its
    /// stream and hello are read.
    pub(crate) async fn after_admit(&self) {
        #[cfg(feature = "test-hooks")]
        stop(&self.asked.after_admit).await;
    }

    /// The next connection hung up on, once what it asked for is stopped.
    pub(crate) async fn after_requests_stopped(&self) {
        #[cfg(feature = "test-hooks")]
        stop(&self.asked.after_requests_stopped).await;
    }

    /// The next connection cut off, before anything of it is torn down.
    pub(crate) async fn before_cut_off(&self) {
        #[cfg(feature = "test-hooks")]
        stop(&self.asked.before_cut_off).await;
    }

    /// The next connection let in, before its `Welcome` is written.
    pub(crate) async fn before_welcome(&self) {
        #[cfg(feature = "test-hooks")]
        stop(&self.asked.before_welcome).await;
    }

    /// The next join that failed, before its invite is free.
    pub(crate) async fn before_letting_go(&self) {
        #[cfg(feature = "test-hooks")]
        stop(&self.asked.before_letting_go).await;
    }

    /// The next `EditPins`, its folder resolved, before it is applied.
    pub(crate) async fn in_pinning(&self) {
        #[cfg(feature = "test-hooks")]
        stop(&self.asked.in_pinning).await;
    }

    /// For a channel attached now.
    pub(crate) fn when_behind(&self) -> WhenBehind {
        WhenBehind {
            #[cfg(feature = "test-hooks")]
            pause: self.asked.when_behind.lock().unwrap().clone(),
        }
    }

    /// The next terminal that ends, between saying so and leaving its
    /// session (blocking the thread it runs on).
    pub(crate) fn before_removing(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.asked.before_removing, HoldEnded::hold);
    }

    /// The next change written down first, between its write and its
    /// change in memory (on a blocking thread).
    pub(crate) fn before_applying(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.asked.before_applying, HoldEnded::wait);
    }

    /// The next change written down first, holding the sessions file's
    /// lock, before it writes (on a blocking thread).
    pub(crate) fn before_writing(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.asked.before_writing, HoldEnded::wait);
    }

    /// The next write of the terminals' records, before it writes.
    pub(crate) fn before_writing_records(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.asked.before_writing_records, HoldEnded::wait);
    }

    /// The next terminal's start, its program started by its holder,
    /// before it is listed or recorded (blocking the thread it runs on).
    pub(crate) fn before_recording_start(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.asked.before_recording_start, HoldEnded::hold);
    }

    /// The next terminal's start, its history saying it started, before
    /// it is listed (blocking the thread it runs on).
    pub(crate) fn before_listing_start(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.asked.before_listing_start, HoldEnded::hold);
    }

    /// The next handover, its last write done, before it lets go of the
    /// holders (blocking the thread it runs on).
    pub(crate) fn after_sealing(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.asked.after_sealing, HoldEnded::hold);
    }

    /// The next change to a key's trust, the key marked as changing
    /// (blocking the thread it runs on).
    pub(crate) fn while_changing_key(&self) {
        #[cfg(feature = "test-hooks")]
        held(&self.asked.while_changing_key, HoldEnded::hold);
    }
}

#[cfg(feature = "test-hooks")]
async fn stop(slot: &Mutex<Option<Arc<Pause>>>) {
    let pause = slot.lock().unwrap().clone();
    if let Some(pause) = pause {
        pause.hold().await;
    }
}

/// The hold in `slot`, taken (it holds once), held as `how` says.
#[cfg(feature = "test-hooks")]
fn held(slot: &Mutex<Option<Arc<HoldEnded>>>, how: fn(&HoldEnded)) {
    let hold = slot.lock().unwrap().take();
    if let Some(hold) = hold {
        how(&hold);
    }
}

/// A hold, set in `slot`.
#[cfg(feature = "test-hooks")]
fn set<T: Default>(slot: &Mutex<Option<Arc<T>>>) -> Arc<T> {
    let hold = Arc::new(T::default());
    *slot.lock().unwrap() = Some(hold.clone());
    hold
}

/// A pause, set in `slot`.
#[cfg(feature = "test-hooks")]
fn set_pause(slot: &Mutex<Option<Arc<Pause>>>) -> Arc<Pause> {
    let pause = Arc::new(Pause::armed());
    *slot.lock().unwrap() = Some(pause.clone());
    pause
}

#[cfg(feature = "test-hooks")]
impl Daemon {
    /// From now on, every `Attach` stops between joining the terminal and
    /// sending `Attached`, until the returned handle is notified (once per
    /// attach). For tests of what others see in that gap; not in any protocol.
    pub fn pause_after_join(&self) -> Arc<tokio::sync::Notify> {
        set(&self.stops.asked.after_join)
    }

    /// The next `Leave` stops before it looks for its session, until the
    /// returned handle's `go` is notified (its `reached` says it has
    /// stopped). For tests of a session ending just then; not in any protocol.
    pub fn pause_in_leave(&self) -> Arc<Pause> {
        set_pause(&self.stops.asked.in_leave)
    }

    /// The next connection the daemon cuts off (its key let in no more)
    /// stops before anything of it is torn down, nothing more sent on it,
    /// until the returned handle's `go` is notified (its `reached` says it
    /// has stopped). For tests of what the daemon does meanwhile (it goes
    /// on listening, #231); not in any protocol.
    pub fn pause_before_cut_off(&self) -> Arc<Pause> {
        set_pause(&self.stops.asked.before_cut_off)
    }

    /// The next connection the daemon hangs up on stops once what it asked
    /// for is stopped (a request that cut it off, its own removal among
    /// them, ends there), until the returned handle's `go` is notified. For
    /// tests of the daemon going on listening meanwhile (#231); not in any
    /// protocol.
    pub fn pause_after_requests_stopped(&self) -> Arc<Pause> {
        set_pause(&self.stops.asked.after_requests_stopped)
    }

    /// The next connection let in by its key over the network stops before
    /// its stream and hello are read, until the returned handle's `go` is
    /// notified. For tests of a removal just then (#231); not in any
    /// protocol.
    pub fn pause_after_admit(&self) -> Arc<Pause> {
        set_pause(&self.stops.asked.after_admit)
    }

    /// The next connection let in stops once it is registered for changes
    /// to its trust, before its `Welcome` is written, until the returned
    /// handle's `go` is notified (its `reached` says it has stopped). For
    /// tests of a removal just then (#231); not in any protocol.
    pub fn pause_before_welcome(&self) -> Arc<Pause> {
        set_pause(&self.stops.asked.before_welcome)
    }

    /// The next `EditPins` stops once it has been let through and its
    /// folder resolved, before it is applied, until the returned handle's
    /// `go` is notified. For tests of a handover sealing the structure just
    /// then; not in any protocol.
    pub fn pause_while_pinning(&self) -> Arc<Pause> {
        set_pause(&self.stops.asked.in_pinning)
    }

    /// From now on, the first channel attached that finds its credit short
    /// stops right there, before it counts itself behind, until the
    /// returned handle's `go` is notified (its `reached` says it has
    /// stopped). For tests of a grant that lands just then; not in any
    /// protocol.
    pub fn pause_when_behind(&self) -> Arc<Pause> {
        set_pause(&self.stops.asked.when_behind)
    }

    /// The next terminal whose program exits stops between saying so and
    /// leaving its session (blocking the thread its holder's messages are
    /// read on: use a multi-threaded runtime), until the returned handle is
    /// let go. For tests of attaching it just then; not in any protocol.
    pub fn pause_before_removing_ended(&self) -> Arc<HoldEnded> {
        set(&self.stops.asked.before_removing)
    }

    /// The next request whose change is written down first (`Keep`,
    /// `Remove`) stops between the write and its change in memory, holding
    /// the sessions file's lock, until the returned handle is let go. For
    /// tests of a terminal that changes just then; not in any protocol.
    pub fn pause_before_applying(&self) -> Arc<HoldEnded> {
        set(&self.stops.asked.before_applying)
    }

    /// The next request whose change is written down first stops once it
    /// holds the sessions file's lock, before it writes, until the returned
    /// handle is let go: no other write of the file lands meanwhile. For
    /// tests; not in any protocol.
    pub fn pause_before_writing(&self) -> Arc<HoldEnded> {
        set(&self.stops.asked.before_writing)
    }

    /// The next write of the terminals' records (`terminals.state`) stops
    /// before it writes, as on a slow disk, until the returned handle is
    /// let go. For tests of what a crash meanwhile finds; not in any
    /// protocol.
    pub fn pause_before_writing_records(&self) -> Arc<HoldEnded> {
        set(&self.stops.asked.before_writing_records)
    }

    /// The next terminal's start stops once its holder has started its
    /// program, before the daemon lists it or records it anywhere (blocking
    /// a runtime thread: use a multi-threaded runtime), until the returned
    /// handle is let go. For tests of a planned restart that overtakes a
    /// start; not in any protocol.
    pub fn pause_before_recording_start(&self) -> Arc<HoldEnded> {
        set(&self.stops.asked.before_recording_start)
    }

    /// The next terminal's start stops once its session's history says it
    /// started, before it is listed (blocking a runtime thread: use a
    /// multi-threaded runtime), until the returned handle is let go. For
    /// tests of a planned restart between the two; not in any protocol.
    pub fn pause_before_listing_start(&self) -> Arc<HoldEnded> {
        set(&self.stops.asked.before_listing_start)
    }

    /// The next handover stops once its last write for the next daemon is
    /// done, before it lets go of the holders (blocking a runtime thread:
    /// use a multi-threaded runtime), until the returned handle is let go.
    /// For tests of a program that exits just then; not in any protocol.
    pub fn pause_after_sealing(&self) -> Arc<HoldEnded> {
        set(&self.stops.asked.after_sealing)
    }

    /// The next change to a key's trust stops once the key is marked as
    /// changing, before it is written, until the returned handle is let
    /// go. For tests of a connection that drops just then; not in any
    /// protocol.
    pub fn pause_while_changing_key(&self) -> Arc<HoldEnded> {
        set(&self.stops.asked.while_changing_key)
    }

    /// How many ended terminals' last screens have been written down, or
    /// left out (a terminal removed first, a screen too big), since the
    /// daemon started: what follows an exit happens in the background, and
    /// a test waits for this rather than for a while. Not in any protocol.
    pub fn last_screens_settled(&self) -> tokio::sync::watch::Receiver<u64> {
        self.stops.last_screens.subscribe()
    }
}
