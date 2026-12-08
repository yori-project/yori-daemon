//! A terminal's status records (agents.md, Status reporting): what its program
//! last reported about itself and its sub-tasks (`OSC 7501`, read by its screen
//! here), and its **turns**.
//!
//! One record per `id` (empty: the program's own), each report replacing
//! its record whole; `clear` removes a record and every record beneath it
//! (all of them, for an empty id). At most [`MAX_RECORDS`]: a new one past
//! that drops the one updated longest ago. A turn ends each time the
//! program's own state leaves `working`. Of a sub-task's record only the
//! state, what it needs and its program's name are kept; the program's own
//! keeps its `title`, `msg` and `progress` too, bounded ([`agent_text`]), when
//! its state began, and which foreground program wrote it: the records go once
//! that program has.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use yori_proto::{AgentInfo, AgentNeeds, AgentState, AgentStatus, MAX_AGENT_MSG, MAX_AGENT_TITLE, agent_text};
use yori_vt::{BlockedKind, Report, ReportState};

/// The most records a terminal keeps (the protocol asks for at least 64
/// and at most 256).
pub const MAX_RECORDS: usize = 256;

/// One record, as its last report left it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub state: AgentState,
    pub needs: Option<AgentNeeds>,
    pub app: Option<String>,
    /// The program's own record only: its words, bounded.
    pub title: Option<String>,
    pub msg: Option<String>,
    pub progress: Option<u8>,
}

/// The process that leads a foreground process group of a terminal's
/// program, as the system numbers it now, with when it
/// started, so a number used again is never taken for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writer {
    pub pid: u32,
    pub started: Option<u64>,
}

/// What is in a terminal's foreground as a report is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Foreground {
    /// The terminal's own program (a shell, or an agent started as the
    /// terminal's program): its reports stay until it ends.
    Own,
    /// Another program it started, leading a process group of its own.
    Other(Writer),
    /// It can't be told (no such process now, or the system won't say).
    Unknown,
}

/// A terminal's records and turns.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Records {
    /// By id, each with when it was last updated (a count, for the oldest).
    records: BTreeMap<String, (Record, u64)>,
    updates: u64,
    turn: u64,
    /// When the program's own state began, in seconds since 1970 by this
    /// machine's clock: `None` while it has no own record.
    held_from: Option<u64>,
    /// The foreground program that last wrote the own record, if it was
    /// another than the terminal's own.
    writer: Option<Writer>,
    /// Its turns when it was last asked something: a `Send`, `Keys` or a
    /// helper's task delivered to it. A turn ending after
    /// it is the one owed.
    asked_at: Option<u64>,
    /// The own state has changed since then: a `blocked` or `error`
    /// from before it is what the asking answered.
    moved: bool,
}

/// What `restart.state` keeps of a terminal's records (format 11): the
/// next daemon carries them on, with when the own state began and
/// which program wrote it; and (format 13) the turn it was last asked at.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRecords {
    /// Oldest updated first.
    pub records: Vec<(String, Record)>,
    pub turn: u64,
    pub held_from: Option<u64>,
    pub writer: Option<Writer>,
    pub asked_at: Option<u64>,
    pub moved: bool,
}

impl Records {
    /// Apply one report, read `now` (seconds since 1970) with `foreground`
    /// in the terminal's foreground, `runs` saying whether a process still
    /// runs. Returns whether the program's own status ([`Records::status`]:
    /// its state, needs, name or turns) changed: then its watchers are
    /// told. Its words changing changes only what the listing says
    /// ([`Records::info`]).
    ///
    /// Who wrote the own record: the program that last did.
    /// Another program leading the foreground is its writer; the
    /// terminal's own program is none (its reports stay while it runs);
    /// a foreground that can't be told leaves the writer as it was. A
    /// writer that has gone takes every record with it: before a new
    /// program's report (which starts afresh), and after one read with no
    /// other program in the foreground (its last, read late).
    pub fn report(&mut self, report: &Report, now: u64, foreground: Foreground, runs: impl Fn(Writer) -> bool) -> bool {
        let own = report.id.is_empty() && report.state != ReportState::Clear;
        if !own {
            return self.apply(report, now);
        }
        let gone = self.writer.is_some_and(|w| !runs(w));
        match foreground {
            Foreground::Other(w) => {
                let mut changed = false;
                if gone && self.writer != Some(w) {
                    changed |= self.clear(now);
                }
                self.writer = Some(w);
                changed | self.apply(report, now)
            }
            Foreground::Own | Foreground::Unknown => {
                if foreground == Foreground::Own {
                    self.writer = None;
                }
                let mut changed = self.apply(report, now);
                if gone {
                    changed |= self.clear(now);
                }
                changed
            }
        }
    }

    /// The program that wrote the own record has gone (`runs` says it no
    /// longer runs): every record goes with it. Returns
    /// whether its own status changed.
    pub fn writer_gone(&mut self, now: u64, runs: impl Fn(Writer) -> bool) -> bool {
        match self.writer {
            Some(w) if !runs(w) => self.clear(now),
            _ => false,
        }
    }

    /// One report applied to its record: [`Records::report`]'s rules
    /// without the writer's.
    fn apply(&mut self, report: &Report, now: u64) -> bool {
        let before = self.own().cloned();
        let state = match report.state {
            ReportState::Idle => AgentState::Idle,
            ReportState::Working => AgentState::Working,
            ReportState::Done => AgentState::Done,
            ReportState::Blocked => AgentState::Blocked,
            ReportState::Error => AgentState::Error,
            ReportState::Clear => {
                self.remove(&report.id);
                return self.settle(before, now);
            }
        };
        let needs = match (state, report.kind) {
            (AgentState::Blocked, Some(BlockedKind::Permission)) => Some(AgentNeeds::Permission),
            (AgentState::Blocked, Some(BlockedKind::Question)) => Some(AgentNeeds::Question),
            (AgentState::Blocked, Some(BlockedKind::Auth)) => Some(AgentNeeds::Auth),
            _ => None,
        };
        let app = Some(report.app.clone()).filter(|a| !a.is_empty());
        let own = report.id.is_empty();
        let record = Record {
            state,
            needs,
            app,
            title: own.then(|| agent_text(&report.title, MAX_AGENT_TITLE)).flatten(),
            msg: own.then(|| agent_text(&report.msg, MAX_AGENT_MSG)).flatten(),
            progress: own.then_some(report.progress).flatten().filter(|p| *p <= 100),
        };
        if !self.records.contains_key(&report.id) && self.records.len() >= MAX_RECORDS {
            let oldest = self.records.iter().min_by_key(|(_, (_, at))| *at).map(|(id, _)| id.clone());
            if let Some(id) = oldest {
                self.records.remove(&id);
            }
        }
        self.updates += 1;
        self.records.insert(report.id.clone(), (record, self.updates));
        self.settle(before, now)
    }

    /// The program ended, or the one that wrote the own record left the
    /// foreground: no records any more (its turns stay counted). Returns
    /// whether its own status changed.
    pub fn clear(&mut self, now: u64) -> bool {
        let before = self.own().cloned();
        self.records.clear();
        self.writer = None;
        self.settle(before, now)
    }

    /// The foreground program that wrote the own record, if another than
    /// the terminal's own.
    #[cfg(test)]
    pub fn writer(&self) -> Option<Writer> {
        self.writer
    }

    /// The program's own status now, `live` or as of a channel opening.
    pub fn status(&self, live: bool) -> AgentStatus {
        let own = self.own();
        AgentStatus {
            state: own.map(|r| r.state),
            needs: own.and_then(|r| r.needs),
            app: own.and_then(|r| r.app.clone()),
            turn: self.turn,
            live,
        }
    }

    /// The program's own record as the listing says it,
    /// if it has one: its `since` the second its state began (seconds since
    /// 1970), which each subscriber is sent as how long it has held, by the
    /// clock as it is sent ([`held`]).
    pub fn info(&self) -> Option<AgentInfo> {
        let own = self.own()?;
        Some(AgentInfo {
            state: own.state,
            needs: own.needs,
            app: own.app.clone(),
            title: own.title.clone(),
            msg: own.msg.clone(),
            progress: own.progress,
            turn: self.turn,
            since: self.held_from.unwrap_or_default(),
            // Each subscriber's own (`events`).
            seen: 0,
            asked_at: self.asked_at,
            moved_since_asked: self.moved,
        })
    }

    /// It was asked something just now: the turn owed from
    /// here is the next to end, and its state hasn't moved since. Whether
    /// that changed what the listing says.
    pub fn asked(&mut self) -> bool {
        let before = (self.asked_at.replace(self.turn), std::mem::take(&mut self.moved));
        before != (self.asked_at, false) && self.reports()
    }

    /// Its turns count on from `turns` if it had counted fewer: a crash
    /// keeps no records, but the turns its people had seen up to were
    /// written down, and a turn seen before is never
    /// counted again.
    pub fn count_on_from(&mut self, turns: u64) {
        self.turn = self.turn.max(turns);
    }

    /// Whether the program has a record of its own: it reports.
    pub fn reports(&self) -> bool {
        self.own().is_some()
    }

    /// Whether it has any record at all.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// For `restart.state`.
    pub fn saved(&self) -> SavedRecords {
        let mut records: Vec<_> = self.records.iter().map(|(id, (r, at))| (*at, id.clone(), r.clone())).collect();
        records.sort_by_key(|(at, _, _)| *at);
        SavedRecords {
            records: records.into_iter().map(|(_, id, r)| (id, r)).collect(),
            turn: self.turn,
            held_from: self.held_from,
            writer: self.writer,
            asked_at: self.asked_at,
            moved: self.moved,
        }
    }

    /// As a daemon before this one saved them (at most [`MAX_RECORDS`]:
    /// the newest).
    pub fn restored(saved: SavedRecords) -> Records {
        let mut records = Records {
            turn: saved.turn,
            writer: saved.writer,
            asked_at: saved.asked_at,
            moved: saved.moved,
            ..Records::default()
        };
        let skip = saved.records.len().saturating_sub(MAX_RECORDS);
        for (id, record) in saved.records.into_iter().skip(skip) {
            records.updates += 1;
            records.records.insert(id, (record, records.updates));
        }
        if records.own().is_some() {
            // A file from before when it began was kept: from now.
            records.held_from = Some(saved.held_from.unwrap_or_else(crate::identity::now));
        } else {
            records.writer = None;
        }
        records
    }

    fn own(&self) -> Option<&Record> {
        self.records.get("").map(|(r, _)| r)
    }

    /// Remove `id` and every record beneath it (`id/…`); an empty id
    /// removes them all.
    fn remove(&mut self, id: &str) {
        if id.is_empty() {
            self.records.clear();
            self.writer = None;
            return;
        }
        let beneath = format!("{id}/");
        self.records.retain(|k, _| k != id && !k.starts_with(&beneath));
    }

    /// Count a turn if the own state left `working`, and note when a new
    /// own state began; whether the own status ([`Records::status`])
    /// changed since `before`.
    fn settle(&mut self, before: Option<Record>, now: u64) -> bool {
        let turn = self.turn;
        let now_record = self.own().cloned();
        let was_working = before.as_ref().is_some_and(|r| r.state == AgentState::Working);
        let is_working = now_record.as_ref().is_some_and(|r| r.state == AgentState::Working);
        if was_working && !is_working {
            self.turn += 1;
        }
        match (&before, &now_record) {
            (_, None) => self.held_from = None,
            (Some(b), Some(n)) if b.state == n.state && self.held_from.is_some() => {}
            (_, Some(_)) => self.held_from = Some(now),
        }
        if now_record.is_none() {
            self.writer = None;
        }
        let told = |r: &Option<Record>| r.as_ref().map(|r| (r.state, r.needs, r.app.clone()));
        // Asked something earlier: its state moving is news since.
        if before.as_ref().map(|r| (r.state, r.needs)) != now_record.as_ref().map(|r| (r.state, r.needs)) {
            self.moved = true;
        }
        told(&before) != told(&now_record) || self.turn != turn
    }
}

/// How long a state that began at `began` (seconds since 1970) has held
/// at `now`, by this machine's clock: never less than nothing, if the
/// clock went back.
pub fn held(began: u64, now: u64) -> u64 {
    now.saturating_sub(began)
}

#[cfg(test)]
mod tests;
