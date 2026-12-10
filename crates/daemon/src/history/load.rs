//! Loading on start: every history the home keeps read back, with its
//! typing entries and the entries still held for a reconnect, and the
//! sessions the daemon no longer has ended.

use super::body;
use super::bounds::set_aside_expire;
use super::on_disk::{Left, Read, Unread, read_file, session_of, typing_of, typing_whole, whole_file};
use super::stored::{Stored, required_by};
use super::writer::write_typing;
use super::{Held, History, Key, Pending, RECONNECT, SessionLog};
use crate::log::log;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use yori_proto::{ControlHow, ControlMove, FileLeftAlone, FileSetAside, Happened, HistoryEntry, Person};

impl History {
    /// Each kind of history file it left alone, and why.
    pub fn left_alone(&self) -> Vec<FileLeftAlone> {
        let left: BTreeSet<FileLeftAlone> = self.left.lock().unwrap().values().cloned().collect();
        left.into_iter().collect()
    }

    /// Each history file it found damaged and set aside, and where its
    /// copy went.
    pub fn set_aside(&self) -> Vec<FileSetAside> {
        self.set_aside.lock().unwrap().clone()
    }

    /// Read every history the home keeps (blocking: call it off the async
    /// threads, as a daemon starts, before any session comes back). A file
    /// that can't be read is moved aside, and a session's files a newer
    /// build wrote, or that need a feature this build lacks, are left as
    /// they are, each said in the log. A file read in a legacy format, or
    /// cut where it tore, is written whole again before this returns.
    pub fn load(&self) {
        let Some(dir) = &self.dir else { return };
        let read = std::fs::read_dir(dir);
        let mut found = Vec::new();
        let mut typing: BTreeMap<u64, PathBuf> = BTreeMap::new();
        if let Ok(entries) = read {
            for e in entries.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Some(id) = typing_of(&name) {
                    typing.insert(id, e.path());
                    continue;
                }
                let Some(id) = session_of(&name) else {
                    continue;
                };
                found.push((id, e.path()));
            }
        }
        let now = (self.clock)();
        set_aside_expire(dir, now);
        let mut inner = self.inner.lock().unwrap();
        for (id, path) in found {
            let Read { name, header, entries, torn, older, refused } = match read_file(&path) {
                Ok(read) => read,
                Err(Unread::Left(left)) => {
                    // Its typing entries are that build's too.
                    typing.remove(&id);
                    self.leave(id, "history", &left);
                    continue;
                }
                Err(Unread::Damaged(why)) => {
                    self.set_aside_history(id, &path, &why);
                    continue;
                }
            };
            let mut log = SessionLog { name, header, ..restore(entries, now, id, &mut inner.pending) };
            if torn {
                log!(self.log, "yori: the history of session #{id:016x} ended in a torn entry: cut there");
            }
            self.say_kept_unseen(id, &refused);
            let typing_torn = typing.remove(&id).is_some_and(|path| self.load_typing(&mut log, id, &path));
            inner.total += log.all_bytes();
            self.write_again(id, &mut log, torn || older, typing_torn);
            inner.sessions.insert(id, SessionLog { whole: false, ..log });
        }
        // Typing entries with no history beside them (it couldn't be read,
        // and a new one starts its numbers again): they go.
        for (id, path) in typing {
            log!(self.log, "yori: session #{id:016x}'s typing entries have no history beside them: deleted");
            let _ = std::fs::remove_file(path);
        }
        self.expire(&mut inner, now);
        self.over_machine_bound(&mut inner);
        self.schedule(&mut inner);
    }

    /// Session `id`'s `what` file is one this build can't read and mustn't
    /// write (`left`): its files are left as they are, and this build
    /// writes none of them.
    fn leave(&self, id: u64, what: &str, left: &Left) {
        self.left.lock().unwrap().insert(id, FileLeftAlone { kind: body::kind(), why: left.why() });
        log!(
            self.log,
            "yori: session #{id:016x}'s {what} file {left}: left as it is, and this release keeps none of that \
             session's history on disk"
        );
    }

    /// Session `id`'s files as load read them into `log`, written again
    /// whole (when `whole`: cut where it tore, or in a legacy format) and
    /// its typing entries' file (when `typing`), now rather than by the
    /// writer thread, so a file read in a legacy format is in this build's
    /// before the daemon answers anyone; `log` notes what its header
    /// requires then. A whole write that fails leaves the session
    /// unwritten: nothing is appended to the file as it is, and the next
    /// entry writes it whole. Never a session whose files are left.
    fn write_again(&self, id: u64, log: &mut SessionLog, whole: bool, typing: bool) {
        log.required = match &log.header {
            Some(kept) if !whole => kept.required().clone(),
            _ => required_by(&log.entries),
        };
        let Some(dir) = &self.dir else { return };
        if self.left.lock().unwrap().contains_key(&id) {
            return;
        }
        if whole {
            self.unwritten.write_whole(dir, id, &whole_file(log), &self.log);
        }
        if typing {
            write_typing(dir, id, typing_whole(log).as_deref(), &self.log);
        }
    }

    /// Session `id`'s entries read as `refused`: each kept as its bytes and
    /// never shown, as what it says is one Yori can't hold, said in the log.
    fn say_kept_unseen(&self, id: u64, refused: &[(u64, String)]) {
        for (number, why) in refused {
            log!(
                self.log,
                "yori: entry {number} of session #{id:016x}'s history says what this release can't hold ({why}): \
                 kept as it is, and never shown"
            );
        }
    }

    /// Session `id`'s history file at `path` can't be read (`why`): it is
    /// moved aside, said in the log, and a new one started.
    fn set_aside_history(&self, id: u64, path: &Path, why: &anyhow::Error) {
        match self.set_damaged_aside(path) {
            Ok(aside) => log!(
                self.log,
                "yori: the history of session #{id:016x} couldn't be read ({why:#}): moved aside to {}, a new one \
                 started",
                aside.display()
            ),
            Err(e) => {
                log!(
                    self.log,
                    "yori: the history of session #{id:016x} couldn't be read ({why:#}) nor moved aside: {e:#}"
                )
            }
        }
    }

    /// Move the damaged file at `path` aside, noted for the status with
    /// where its copy went: that copy, or why it couldn't be moved.
    fn set_damaged_aside(&self, path: &Path) -> anyhow::Result<PathBuf> {
        let aside = crate::state::set_aside(path);
        let copy = aside.as_ref().ok().map(|aside| aside.display().to_string());
        self.set_aside.lock().unwrap().push(FileSetAside { kind: body::kind(), copy });
        aside
    }

    /// Read session `id`'s typing entries from `path` into `log`: whether
    /// its file needs writing whole again (its last entry was torn, or it
    /// is in an older format). One that can't be read is moved aside, and
    /// one left as it is (a later release's, or needing a feature this build
    /// lacks) is said in the log.
    fn load_typing(&self, log: &mut SessionLog, id: u64, path: &Path) -> bool {
        match read_file(path) {
            Ok(Read { header, entries, torn, older, refused, .. }) => {
                if torn {
                    log!(self.log, "yori: the typing entries of session #{id:016x} ended in a torn entry: cut there");
                }
                self.say_kept_unseen(id, &refused);
                log.typing_header = header;
                for e in entries {
                    log.typing_bytes += e.size();
                    log.next = log.next.max(e.number() + 1);
                    log.typing.push_back(e);
                }
                torn || older
            }
            Err(Unread::Left(left)) => {
                self.leave(id, "typing", &left);
                false
            }
            Err(Unread::Damaged(why)) => {
                match self.set_damaged_aside(path) {
                    Ok(aside) => log!(
                        self.log,
                        "yori: the typing entries of session #{id:016x} couldn't be read ({why:#}): moved aside to {}",
                        aside.display()
                    ),
                    Err(e) => log!(
                        self.log,
                        "yori: the typing entries of session #{id:016x} couldn't be read ({why:#}) nor moved aside: \
                         {e:#}"
                    ),
                }
                false
            }
        }
    }

    /// Every session the daemon has, now that it has brought back what it
    /// could (`live`): any other whose history doesn't say it ended ended
    /// while no daemon ran, and does now.
    pub fn settle(&self, live: &std::collections::BTreeSet<u64>) {
        let gone: Vec<u64> = {
            let inner = self.inner.lock().unwrap();
            inner.sessions.iter().filter(|(id, s)| s.ended.is_none() && !live.contains(id)).map(|(id, _)| *id).collect()
        };
        for id in gone {
            self.session_ended(id);
        }
    }
}

/// A history read back as `entries`, as a daemon starting at `now` keeps
/// it: who its entries say is in it and drives each terminal are held as
/// leaving now, so whoever doesn't come back within [`RECONNECT`] has left
/// (`pending` gets those). An entry this build doesn't understand is kept,
/// and says nothing.
fn restore(entries: Vec<Stored>, now: u64, id: u64, pending: &mut Vec<Pending>) -> SessionLog {
    let mut log = SessionLog::new("");
    let mut people = InAndDriving::default();
    for stored in entries {
        if let Some(e) = stored.understood() {
            people.follow(e, &mut log);
        }
        log.bytes += stored.size();
        log.next = stored.number() + 1;
        log.entries.push_back(stored);
    }
    if log.ended.is_none() {
        people.hold_as_leaving(now, id, pending);
    }
    log
}

/// Who a history's entries say is in its session, and who drives each
/// terminal (with its address), as far as they are read.
#[derive(Default)]
struct InAndDriving {
    present: BTreeMap<Key, Person>,
    drivers: BTreeMap<u64, (String, Person)>,
}

impl InAndDriving {
    /// What entry `e` changes of who is in and drives, and of whether
    /// `log`'s session ended.
    fn follow(&mut self, e: &HistoryEntry, log: &mut SessionLog) {
        match &e.what {
            Happened::Joined { who, .. } => drop(self.present.insert(who.fingerprint, who.clone())),
            Happened::Left { who } => drop(self.present.remove(&who.fingerprint)),
            Happened::Control { terminal, address, moved } => match &moved.to {
                Some(to) => drop(self.drivers.insert(*terminal, (address.clone(), to.clone()))),
                None => drop(self.drivers.remove(terminal)),
            },
            Happened::TerminalEnded { terminal, .. }
            | Happened::TerminalLost { terminal, .. }
            | Happened::TerminalRemoved { terminal, .. } => drop(self.drivers.remove(terminal)),
            Happened::SessionEnded => {
                log.ended = Some(e.at);
                self.present.clear();
                self.drivers.clear();
            }
            _ => {}
        }
    }

    /// Everyone in, and every driver, held as leaving at `now`.
    fn hold_as_leaving(self, now: u64, id: u64, pending: &mut Vec<Pending>) {
        for who in self.present.into_values() {
            pending.push(Pending { session: id, held: Held::Left { who, at: now }, due: now + RECONNECT });
        }
        for (terminal, (address, from)) in self.drivers {
            let moved = ControlMove { from: Some(from), to: None, how: ControlHow::DriverLeft };
            let held = Held::DriverLeft { terminal, address, moved, at: now };
            pending.push(Pending { session: id, held, due: now + RECONNECT });
        }
    }
}
