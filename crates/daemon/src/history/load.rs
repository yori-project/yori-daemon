//! Loading on start: every history the home keeps read back, with its
//! typing entries and the entries still held for a reconnect, and the
//! sessions the daemon no longer has ended.

use super::bounds::set_aside_expire;
use super::on_disk::{Read, TYPING_SUFFIX, Unread, encode, read_file, typing_whole, whole_file};
use super::writer::Op;
use super::{Held, History, Key, Pending, RECONNECT, SessionLog};
use crate::log::log;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use yori_proto::{ControlHow, ControlMove, Happened, HistoryEntry, Person};

impl History {
    /// Read every history the home keeps (blocking: call it off the async
    /// threads, as a daemon starts, before any session comes back). A file
    /// that can't be read is moved aside, and a session's files a newer
    /// build wrote are left as they are, each said in the log.
    pub fn load(&self) {
        let Some(dir) = &self.dir else { return };
        let read = std::fs::read_dir(dir);
        let mut found = Vec::new();
        let mut typing: BTreeMap<u64, PathBuf> = BTreeMap::new();
        if let Ok(entries) = read {
            for e in entries.filter_map(|e| e.ok()) {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Some(id) = name.strip_suffix(TYPING_SUFFIX).and_then(|h| u64::from_str_radix(h, 16).ok()) {
                    typing.insert(id, e.path());
                    continue;
                }
                let Some(id) = name.strip_suffix(".log").and_then(|h| u64::from_str_radix(h, 16).ok()) else {
                    continue;
                };
                found.push((id, e.path()));
            }
        }
        let now = (self.clock)();
        set_aside_expire(dir, now);
        let mut inner = self.inner.lock().unwrap();
        for (id, path) in found {
            let Read { name, entries, torn, older } = match read_file(&path) {
                Ok(read) => read,
                Err(Unread::Newer(format)) => {
                    // Its typing entries are that build's too.
                    typing.remove(&id);
                    self.leave(id, "history", format);
                    continue;
                }
                Err(Unread::Damaged(why)) => {
                    self.set_aside(id, &path, &why);
                    continue;
                }
            };
            let mut log = SessionLog { name, ..restore(&entries, now, id, &mut inner.pending) };
            if torn {
                log!(self.log, "yori: the history of session {id:016x} ended in a torn entry: cut there");
            }
            let typing_torn = typing.remove(&id).is_some_and(|path| self.load_typing(&mut log, id, &path));
            inner.total += log.all_bytes();
            let whole = (torn || older).then(|| whole_file(&log));
            let typing_whole = typing_torn.then(|| typing_whole(&log));
            inner.sessions.insert(id, SessionLog { whole: false, ..log });
            if let Some(bytes) = whole {
                self.send(Op::Whole { id, bytes });
            }
            if let Some(bytes) = typing_whole {
                self.send(Op::Typing { id, bytes });
            }
        }
        // Typing entries with no history beside them (it couldn't be read,
        // and a new one starts its numbers again): they go.
        for (id, path) in typing {
            log!(self.log, "yori: session {id:016x}'s typing entries have no history beside them: deleted");
            let _ = std::fs::remove_file(path);
        }
        self.expire(&mut inner, now);
        self.over_machine_bound(&mut inner);
        self.schedule(&mut inner);
    }

    /// Session `id`'s `what` was written by a newer build, in `format`: its
    /// files are left as they are, and this build writes none of them.
    fn leave(&self, id: u64, what: &str, format: u32) {
        self.left.lock().unwrap().insert(id);
        log!(
            self.log,
            "yori: session {id:016x}'s {what} file is a newer yori's (format {format}): left as it is, and this \
             build keeps none of that session's history on disk"
        );
    }

    /// Session `id`'s history file at `path` can't be read (`why`): it is
    /// moved aside, said in the log, and a new one started.
    fn set_aside(&self, id: u64, path: &Path, why: &anyhow::Error) {
        match crate::state::set_aside(path) {
            Ok(aside) => log!(
                self.log,
                "yori: the history of session {id:016x} couldn't be read ({why:#}): moved aside to {}, a new one started",
                aside.display()
            ),
            Err(e) => {
                log!(
                    self.log,
                    "yori: the history of session {id:016x} couldn't be read ({why:#}) nor moved aside: {e:#}"
                )
            }
        }
    }

    /// Read session `id`'s typing entries from `path` into `log`: whether
    /// its file needs writing whole again (its last entry was torn, or it
    /// is in an older format). One that can't be read is moved aside, and
    /// one a newer build wrote left as it is, each said in the log.
    fn load_typing(&self, log: &mut SessionLog, id: u64, path: &Path) -> bool {
        match read_file(path) {
            Ok(Read { entries, torn, older, .. }) => {
                if torn {
                    log!(self.log, "yori: the typing entries of session {id:016x} ended in a torn entry: cut there");
                }
                for e in entries {
                    let len = encode(&e).len();
                    log.typing_bytes += len;
                    log.next = log.next.max(e.number + 1);
                    log.typing.push_back((e, len));
                }
                torn || older
            }
            Err(Unread::Newer(format)) => {
                self.leave(id, "typing", format);
                false
            }
            Err(Unread::Damaged(why)) => {
                match crate::state::set_aside(path) {
                    Ok(aside) => log!(
                        self.log,
                        "yori: the typing entries of session {id:016x} couldn't be read ({why:#}): moved aside to {}",
                        aside.display()
                    ),
                    Err(e) => log!(
                        self.log,
                        "yori: the typing entries of session {id:016x} couldn't be read ({why:#}) nor moved aside: {e:#}"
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
/// (`pending` gets those).
fn restore(entries: &[HistoryEntry], now: u64, id: u64, pending: &mut Vec<Pending>) -> SessionLog {
    let mut log = SessionLog::new("");
    let mut present: BTreeMap<Key, Person> = BTreeMap::new();
    let mut drivers: BTreeMap<u64, (String, Person)> = BTreeMap::new();
    for e in entries {
        match &e.what {
            Happened::Joined { who, .. } => drop(present.insert(who.fingerprint, who.clone())),
            Happened::Left { who } => drop(present.remove(&who.fingerprint)),
            Happened::Control { terminal, address, moved } => match &moved.to {
                Some(to) => drop(drivers.insert(*terminal, (address.clone(), to.clone()))),
                None => drop(drivers.remove(terminal)),
            },
            Happened::TerminalEnded { terminal, .. }
            | Happened::TerminalLost { terminal, .. }
            | Happened::TerminalRemoved { terminal, .. } => drop(drivers.remove(terminal)),
            Happened::SessionEnded => {
                log.ended = Some(e.at);
                present.clear();
                drivers.clear();
            }
            _ => {}
        }
        let len = encode(e).len();
        log.bytes += len;
        log.entries.push_back((e.clone(), len));
        log.next = e.number + 1;
    }
    if log.ended.is_none() {
        for who in present.into_values() {
            pending.push(Pending { session: id, held: Held::Left { who, at: now }, due: now + RECONNECT });
        }
        for (terminal, (address, from)) in drivers {
            let moved = ControlMove { from: Some(from), to: None, how: ControlHow::DriverLeft };
            let held = Held::DriverLeft { terminal, address, moved, at: now };
            pending.push(Pending { session: id, held, due: now + RECONNECT });
        }
    }
    log
}
