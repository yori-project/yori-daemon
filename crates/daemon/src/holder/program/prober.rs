//! The prober thread: one per holder, woken by output or a start, reading
//! each terminal at most once per `PROGRAM_EVERY` and once more after the
//! last read output asked for, and never while nothing happens.

use super::slow::Slow;
use super::{PROGRAM_EVERY, Seen, folder_of, read};
use crate::holder::Held;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak, mpsc};
use std::time::Instant;

/// Wakes a holder's prober thread: output reached a terminal.
#[derive(Clone)]
pub(in crate::holder) struct Prober {
    tx: Option<mpsc::Sender<Wake>>,
}

/// Why a terminal is to be read.
struct Wake {
    held: Weak<Held>,
    /// It has just started: read it once [`PROGRAM_EVERY`] from now, by
    /// when it runs its program (until it has executed it, the child of
    /// the holder still has the holder's name), unless output comes first.
    started: bool,
}

impl Prober {
    /// Start the prober thread of a holder. If it can't start, programs
    /// are never told (logged by the caller).
    pub(in crate::holder) fn start() -> std::io::Result<Prober> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("yori holder programs".into()).spawn(move || run(&rx))?;
        Ok(Prober { tx: Some(tx) })
    }

    /// One that never reads.
    pub(in crate::holder) fn none() -> Prober {
        Prober { tx: None }
    }

    /// `held` had output: read what it runs soon. Cheap: only the first
    /// call since its last read sends anything.
    pub(in crate::holder) fn wake(&self, held: &Arc<Held>) {
        if let Some(tx) = &self.tx
            && !held.program_wanted.swap(true, Ordering::AcqRel)
        {
            let _ = tx.send(Wake { held: Arc::downgrade(held), started: false });
        }
    }

    /// `held` has just started: read it in a moment even if it never prints.
    pub(in crate::holder) fn started(&self, held: &Arc<Held>) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(Wake { held: Arc::downgrade(held), started: true });
        }
    }
}

/// What the prober keeps of one terminal.
struct Entry {
    held: Weak<Held>,
    /// When it was last read.
    last: Option<Instant>,
    /// When it is read next, if it is.
    due: Option<Instant>,
    /// The foreground process group at the last read.
    group: Option<u32>,
    /// What the last read saw, kept for the next one when a slow read is
    /// skipped ([`read`]).
    seen: Option<Seen>,
}

impl Entry {
    fn observe_chat(&self, held: &Held, group: Option<u32>, seen: Option<&Seen>, slow: &Slow) {
        let Some(files) = &held.chat_files else { return };
        if group == self.group && seen.is_none_or(|s| Some(s) == self.seen.as_ref()) {
            return;
        }
        if super::kept_chat::changed(files, group, self.seen.as_ref(), seen, slow).is_err() {
            crate::log::log!(held.log, "yori holder: could not update chat recovery for terminal {}", held.id);
        }
    }
}

/// The prober thread: until every sender (the holder and its terminals)
/// has gone.
fn run(rx: &mpsc::Receiver<Wake>) {
    let mut entries: BTreeMap<u64, Entry> = BTreeMap::new();
    let slow = Slow::start();
    loop {
        let next = entries.values().filter_map(|e| e.due).min();
        let woken = match next {
            None => rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected),
            Some(due) => rx.recv_timeout(due.saturating_duration_since(Instant::now())),
        };
        let now = Instant::now();
        match woken {
            Ok(Wake { held: weak, started }) => {
                if let Some(held) = weak.upgrade() {
                    let entry = entries.entry(held.id).or_insert_with(|| Entry {
                        held: weak.clone(),
                        last: None,
                        due: None,
                        group: None,
                        seen: None,
                    });
                    if !Weak::ptr_eq(&entry.held, &weak) {
                        // The id was forgotten and given to a new terminal.
                        *entry = Entry { held: weak, last: None, due: None, group: None, seen: None };
                    }
                    // As soon as allowed, or (just started) in a moment;
                    // never later than a read already due.
                    let allowed = match started {
                        true => now + PROGRAM_EVERY,
                        false => entry.last.map_or(now, |last| (last + PROGRAM_EVERY).max(now)),
                    };
                    entry.due = Some(entry.due.map_or(allowed, |due| due.min(allowed)));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        entries.retain(|_, entry| {
            let Some(held) = entry.held.upgrade() else { return false };
            if entry.due.is_none_or(|due| due > now) {
                return true;
            }
            // Output since the last read: read once more after this one.
            let asked = held.program_wanted.swap(false, Ordering::AcqRel);
            let running = probe(&held, entry, &slow);
            entry.last = Some(now);
            entry.due = asked.then(|| now + PROGRAM_EVERY);
            running
        });
    }
}

/// Read what `held` runs now, and keep it (telling its pumps) if it
/// changed. False once its program has ended: it is read no more.
fn probe(held: &Held, entry: &mut Entry, slow: &Slow) -> bool {
    let group = {
        let master = held.master.lock().unwrap();
        let Some(master) = master.as_ref() else { return false };
        master.process_group_leader().and_then(|g| u32::try_from(g).ok())
    };
    let seen = group.and_then(|g| read(held.pid, g, slow, entry.seen.as_ref()));
    let read = seen.as_ref().map(|s| s.program.clone());
    entry.observe_chat(held, group, seen.as_ref(), slow);
    if seen.is_some() || group != entry.group {
        entry.seen = seen;
    }
    // Its folder, on the slow thread as a script's stat is (the path is the
    // kernel's to build); one that can't be read now leaves the last one.
    let session = held.pid;
    let folder = group.and_then(|g| slow.run(move || folder_of(session, g)).flatten());
    let mut changed = false;
    if let Some(folder) = folder {
        let mut last = held.folder.lock().unwrap();
        if last.as_ref() != Some(&folder) {
            *last = Some(folder);
            changed = true;
        }
    }
    let mut program = held.program.lock().unwrap();
    // A group whose leader can't be read now (it exited, leaving the rest
    // of a pipeline; or it executed something else mid-read) still runs
    // what it ran.
    let keep = read.is_none() && group.is_some() && group == entry.group;
    entry.group = group;
    if !keep && *program != read {
        *program = read;
        changed = true;
    }
    drop(program);
    if changed {
        held.changed.send_replace(());
    }
    true
}
