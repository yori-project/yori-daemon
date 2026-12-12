//! Ending a terminal's program as someone: noted in its record and its
//! state before its holder is told, refused once a hand-over is claimed;
//! and who ended it, as an earlier daemon kept it, taken back.

use crate::Daemon;
use crate::conn::Conn;
use crate::grant::{Ender, RecordedStarter};
use crate::state::TerminalRecord;
use crate::terminal::{CannotEnd, Check, CheckedRefusal, EndedBy, Terminal};
use std::collections::BTreeMap;

/// The terminals' records, by holder instance and terminal id, as the
/// daemon holds them while an end is noted.
type Records = BTreeMap<(u64, u64), TerminalRecord>;

impl Daemon {
    /// End `t`'s program as `by`'s end ([`Terminal::end`]). Whoever it will
    /// be listed as ended by is written into its record before its holder
    /// is told, so a restart after names them; refused, nothing sent, once
    /// a hand-over is claimed (the next daemon has the terminals).
    pub(crate) fn end_as(&self, t: &Terminal, by: Option<&EndedBy>) -> Result<(), CannotEnd> {
        let sent = {
            let mut records = self.records_to_end_with()?;
            self.end_noted(&mut records, t, |note| t.end(by, note))
        };
        self.saved_after(&sent, by.is_some());
        sent
    }

    /// As [`Daemon::end_as`], only if nobody is on it but those `check`
    /// names ([`Terminal::end_checked`]).
    pub(crate) fn end_checked_as(&self, t: &Terminal, by: &EndedBy, check: Check<'_>) -> Result<(), CheckedRefusal> {
        let sent = {
            let mut records = self.records_to_end_with()?;
            self.end_noted(&mut records, t, |note| t.end_checked(by, check, note))
        };
        self.saved_after(&sent, true);
        sent
    }

    /// End every one of `all` as `by`'s end, as [`Daemon::end_as`] each,
    /// under one hold of the records: a hand-over claimed meanwhile seals
    /// them only once every end is sent, so all are ended or, refused
    /// before the first, none. Stops at the first that can't be told.
    pub(crate) fn end_all_as(&self, all: &[std::sync::Arc<Terminal>], by: &EndedBy) -> Result<(), CannotEnd> {
        let sent = {
            let mut records = self.records_to_end_with()?;
            all.iter().try_for_each(|t| self.end_noted(&mut records, t, |note| t.end(Some(by), note)))
        };
        self.saved_after(&sent, true);
        sent
    }

    /// The records' lock, taken before any terminal's (as `keep_seen`),
    /// once no hand-over is claimed. A hand-over claimed after this seals
    /// the records only once it is let go, so an end sent while it is held
    /// is in what it seals.
    fn records_to_end_with(&self) -> Result<std::sync::MutexGuard<'_, Records>, CannotEnd> {
        let records = self.records.lock().unwrap();
        self.not_handing_over().map_err(|e| CannotEnd::Unreachable(e.to_string()))?;
        Ok(records)
    }

    /// `end` `t`, given what notes its ender in its record just before it
    /// is sent; refused, its record says who ended it as `t` does still.
    fn end_noted<E>(
        &self,
        records: &mut Records,
        t: &Terminal,
        end: impl FnOnce(&mut dyn FnMut(Option<&EndedBy>)) -> Result<(), E>,
    ) -> Result<(), E> {
        let key = (t.link().hello.instance, t.holder_id());
        let sent = end(&mut |kept| {
            if let Some(r) = records.get_mut(&key) {
                r.ending_by = kept.map(|k| k.ender.clone());
            }
            self.stops.ending.before_sending();
        });
        if sent.is_err()
            && let Some(r) = records.get_mut(&key)
        {
            r.ending_by = t.ended_by().map(|b| b.ender);
        }
        sent
    }

    /// The records written soon, once an end naming someone was sent.
    fn saved_after<E>(&self, sent: &Result<(), E>, names_someone: bool) {
        if sent.is_ok() && names_someone {
            self.save_records();
        }
    }

    /// `t`'s record says who ended its program as `t` does now (nobody,
    /// once its holder was reached on another link while it ran).
    pub(crate) fn keep_ending(&self, t: &Terminal) {
        let key = (t.link().hello.instance, t.holder_id());
        let mut records = self.records.lock().unwrap();
        if let Some(r) = records.get_mut(&key) {
            r.ending_by = t.ended_by().map(|b| b.ender);
        }
    }

    /// `ender`, as an earlier daemon kept them, shown as a starter is
    /// ([`Daemon::starter_shown`]).
    pub(crate) fn ended_by_of(&self, ender: Ender) -> Option<EndedBy> {
        let shown = self.starter_shown(RecordedStarter::Named(ender.device), Some(ender.name.clone()))?;
        Some(EndedBy { ender, shown: shown.as_logged() })
    }

    /// Who ended `t`'s program, as its record kept it while it ran
    /// (terminal `id` of holder `instance`).
    pub(crate) fn restore_ending_of(&self, t: &Terminal, instance: u64, id: u64) {
        let recorded = self.records.lock().unwrap().get(&(instance, id)).and_then(|r| r.ending_by.clone());
        if let Some(by) = recorded.and_then(|ender| self.ended_by_of(ender)) {
            t.restore_ended_by(by);
        }
    }
}

/// Who `conn` ends a terminal as: its device and name here now, shown as
/// the event log keeps people (`you` for the machine's owners).
pub(crate) fn ended_by(conn: &Conn) -> EndedBy {
    let shown = conn.told();
    EndedBy { ender: Ender { device: conn.starter(), name: shown.name.clone() }, shown }
}
