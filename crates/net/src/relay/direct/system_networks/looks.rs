//! The process's looks at its networks: a look reads them in one go, off the
//! async threads, takes what it read ([`Networks::look`]) and publishes a
//! snapshot when anything changed. One starts at once when the looks begin, and
//! after it when the system says something (gathered for [`GATHER`]), when a
//! look is asked for, when `direct_addresses_every` passes, or when an
//! interface is due to settle or an address to have left; and never sooner than
//! `network_look_least` after the last began, however often the system
//! speaks. An asker waits for a look begun after it asked.
//! Each look evaluates the send rule for every pair the sockets' pair
//! filters hold or queued ([`PairFilter`]) before it publishes, so a
//! failing pair is silenced before anything acts on the look. A look that
//! can't read the networks publishes that, and the process goes through
//! its relays alone until one can (the owner's answer of 2026-11-24).

use super::epochs::Networks;
use super::hearing::Hearing;
use super::nat64::Advertised;
use super::reading::Reading;
use super::routes::{ListedRoutes, Routes, SystemRoutes};
use super::settle::Waits;
use super::snapshot::Snapshot;
use super::{Shared, Source};
use crate::relay::direct::pair_filter::PairFilter;
use crate::relay::direct::pair_filter::looking::evaluate_asked;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

/// How long what the system says is gathered, from its first word, before
/// a look: the parts of one change come within it.
const GATHER: Duration = Duration::from_millis(50);

/// The looks under way, for as long as anything holds them.
pub(crate) struct Looks {
    snapshot: watch::Receiver<Option<Arc<Snapshot>>>,
    /// The number of the last look asked for that a look begun after it
    /// has done.
    done: watch::Receiver<u64>,
    asking: Arc<Asking>,
    /// The pair filters each look evaluates, while they last.
    filters: Filters,
    task: OnceLock<tokio::task::JoinHandle<()>>,
}

/// The pair filters a look evaluates: one for each socket that has asked.
type Filters = Arc<Mutex<Vec<Weak<PairFilter>>>>;

impl Drop for Looks {
    fn drop(&mut self) {
        if let Some(task) = self.task.get() {
            task.abort();
        }
    }
}

/// How the looks hear they are asked to look now.
struct Asking {
    asked: AtomicU64,
    wake: Notify,
}

/// What the looks tell.
struct Telling {
    snapshot: watch::Sender<Option<Arc<Snapshot>>>,
    done: watch::Sender<u64>,
}

/// A look asked for ([`Looks::look_now`]).
pub(crate) struct LookAsked {
    done: watch::Receiver<u64>,
    number: u64,
}

impl LookAsked {
    /// Once the look asked for is done.
    pub(crate) async fn done(&mut self) {
        let number = self.number;
        let _ = self.done.wait_for(|done| *done >= number).await;
    }
}

impl Looks {
    /// The looks at `shared`'s networks, begun now. Must be called in a
    /// tokio runtime.
    pub(super) fn begin(shared: Arc<Shared>, hearing: Hearing) -> Arc<Looks> {
        let (snapshot_tell, snapshot) = watch::channel(None);
        let (done_tell, done) = watch::channel(0);
        let asking = Arc::new(Asking { asked: AtomicU64::new(0), wake: Notify::new() });
        let telling = Telling { snapshot: snapshot_tell, done: done_tell };
        let filters = Filters::default();
        let looks =
            Arc::new(Looks { snapshot, done, asking: asking.clone(), filters: filters.clone(), task: OnceLock::new() });
        let _ = looks.task.set(tokio::spawn(run(shared, hearing, telling, asking, filters)));
        looks
    }

    /// Evaluate `filter` at every look from now on, while it lasts.
    pub(crate) fn register(&self, filter: Weak<PairFilter>) {
        let mut filters = self.filters.lock().unwrap();
        filters.retain(|held| held.strong_count() > 0);
        filters.push(filter);
    }

    /// What tells of each snapshot: `None` until a look has read the
    /// networks.
    pub(crate) fn snapshot(&self) -> watch::Receiver<Option<Arc<Snapshot>>> {
        self.snapshot.clone()
    }

    /// What tells of each look done: the number of the last look asked
    /// for that it answers.
    pub(crate) fn done(&self) -> watch::Receiver<u64> {
        self.done.clone()
    }

    /// Look again now, in a look begun after this is asked: what says
    /// when it is done, whatever it found. A look already under way
    /// doesn't count: it may have read the networks before they changed.
    /// `done` says when what acts on the looks has acted on it.
    pub(crate) fn look_now_for(&self, done: watch::Receiver<u64>) -> LookAsked {
        let number = self.asking.asked.fetch_add(1, Ordering::AcqRel) + 1;
        self.asking.wake.notify_one();
        LookAsked { done, number }
    }
}

/// Look, then again each time one is due, until aborted.
async fn run(shared: Arc<Shared>, mut hearing: Hearing, telling: Telling, asking: Arc<Asking>, filters: Filters) {
    let timers = yori_proto::timers::get();
    let mut networks = Networks::new(Waits { quiet: timers.network_quiet, settle: timers.network_settle });
    loop {
        let began = Instant::now();
        // Every look asked for by now is answered by this one.
        let asked = asking.asked.load(Ordering::Acquire);
        hearing.again(&shared).await;
        let looking = Looking { networks: &mut networks, telling: &telling, filters: &filters };
        let due = look(&shared, looking, &hearing.advertised()).await;
        telling.done.send_replace(asked);
        let heard = tokio::select! {
            () = tokio::time::sleep(timers.direct_addresses_every) => false,
            () = asking.wake.notified() => false,
            () = hearing.word() => true,
            () = until(due) => false,
        };
        if heard {
            tokio::time::sleep(GATHER).await;
        }
        tokio::time::sleep_until(began + timers.network_look_least).await;
    }
}

/// Once `due`; never, with nothing due.
async fn until(due: Option<Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}

/// What a look works with.
struct Looking<'a> {
    networks: &'a mut Networks,
    telling: &'a Telling,
    filters: &'a Filters,
}

/// One look: read the networks, take what was read and the NAT64 prefixes
/// `advertised`, say what the log should, evaluate the pair filters, and
/// publish a snapshot if anything changed. When the next is due for a
/// settle or a leave. Networks that can't be read publish that instead,
/// and judge nothing ([`unreadable`]).
async fn look(shared: &Arc<Shared>, looking: Looking<'_>, advertised: &[(Advertised, Instant)]) -> Option<Instant> {
    let Looking { networks, telling, filters } = looking;
    let reading = match read(shared).await {
        Ok(reading) => reading,
        Err(why) => {
            unreadable(shared, filters, telling, &why);
            return None;
        }
    };
    if shared.unreadable.send_replace(false) {
        (shared.say)("yori: this machine's networks can be read again: direct paths are on".into());
    }
    // Waits are on the runtime's clock, so the look is judged by it.
    let looked = networks.look(&reading, Instant::now().into_std());
    looked.said.into_iter().for_each(|line| (shared.say)(line));
    let interfaces = networks.tracked();
    let epoch_of = |index: u32| interfaces.iter().find(|tracked| tracked.index == index).map(|tracked| tracked.epoch);
    shared.nat64.lock().unwrap().looked(advertised, epoch_of);
    evaluate(shared, filters, Snapshot { interfaces: interfaces.clone(), ..Snapshot::default() }).await;
    publish(shared, telling, Snapshot { interfaces, ..Snapshot::default() });
    looked.due.map(Instant::from_std)
}

/// A look couldn't read the networks, for `why` (the owner's answer of
/// 2026-11-24): said once until they can be; every pair filter
/// goes relay-only, and a snapshot that tracks nothing is published, so
/// the process's sockets on the networks' addresses close, nothing is told
/// or pinged, direct paths are left, and the relay is reached from a
/// socket whose source the system chooses. Nothing is judged: the epochs
/// stand as the last reading left them, and the look that reads the
/// networks again judges from there.
fn unreadable(shared: &Arc<Shared>, filters: &Filters, telling: &Telling, why: &std::io::Error) {
    if !shared.unreadable.send_replace(true) {
        (shared.say)(format!(
            "yori: direct paths are off: this machine's networks can't be read ({why}); a move is noticed only \
             when the relay stops answering"
        ));
    }
    live(filters).iter().for_each(|filter| filter.unreadable());
    publish(shared, telling, Snapshot::unreadable(0));
}

/// Publish `seen` as the next snapshot, numbered after the last, unless it
/// is what the last one said.
fn publish(shared: &Arc<Shared>, telling: &Telling, seen: Snapshot) {
    let changed = telling.snapshot.send_if_modified(|snapshot| {
        let same = |last: &Arc<Snapshot>| last.interfaces == seen.interfaces && last.unreadable == seen.unreadable;
        if snapshot.as_ref().is_some_and(same) {
            return false;
        }
        let number = snapshot.as_ref().map_or(1, |snapshot| snapshot.number + 1);
        *snapshot = Some(Arc::new(Snapshot { number, ..seen }));
        true
    });
    if changed {
        shared.changes.send_modify(|n| *n += 1);
    }
}

/// Evaluate the send rule for what every live filter holds or queued, on
/// the networks `snapshot` has, asking the routes off the async threads.
/// A panic while asking judges nothing: the filters keep their answers.
async fn evaluate(shared: &Arc<Shared>, filters: &Filters, snapshot: Snapshot) {
    let live = live(filters);
    if live.is_empty() {
        return;
    }
    let asked: Vec<_> = live.iter().map(|filter| filter.asked()).collect();
    let routes = shared.source.routes();
    let answered = tokio::task::spawn_blocking(move || {
        asked.into_iter().map(|asked| evaluate_asked(asked, &snapshot, routes.as_ref())).collect::<Vec<_>>()
    });
    let Ok(found) = answered.await else { return };
    let now = Instant::now();
    live.iter().zip(found).for_each(|(filter, found)| filter.found(found, now));
}

/// The filters still held, the others forgotten.
fn live(filters: &Filters) -> Vec<Arc<PairFilter>> {
    let mut filters = filters.lock().unwrap();
    filters.retain(|held| held.strong_count() > 0);
    filters.iter().filter_map(Weak::upgrade).collect()
}

/// What `shared`'s source reads now, off the async threads.
async fn read(shared: &Arc<Shared>) -> std::io::Result<Reading> {
    let reading = shared.clone();
    let read = tokio::task::spawn_blocking(move || reading.source.read()).await;
    read.unwrap_or_else(|_| Err(std::io::Error::other("the look panicked")))
}

impl Source {
    /// The networks as this source has them now. Blocks.
    pub(super) fn read(&self) -> std::io::Result<Reading> {
        match self {
            Source::System => crate::platform::network_state::read(),
            Source::Listed(file) => listed(file),
            #[cfg(test)]
            Source::Given { read, .. } => read(),
        }
    }

    /// The routes the send rule asks, on this source's networks.
    fn routes(&self) -> Arc<dyn Routes> {
        match self {
            Source::System => Arc::new(SystemRoutes),
            Source::Listed(file) => Arc::new(ListedRoutes(file.clone())),
            #[cfg(test)]
            Source::Given { routes, .. } => routes.clone(),
        }
    }
}

/// What a test's file says, as one interface ([`Reading::listed`]).
fn listed(file: &std::path::Path) -> std::io::Result<Reading> {
    let listed = crate::relay::direct::own::listed(file)?;
    Ok(Reading::listed(&listed.addresses, listed.network))
}

#[cfg(test)]
mod tests;
