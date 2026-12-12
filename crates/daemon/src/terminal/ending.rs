//! Ending its program: at a person's ask, checked or not, noted as theirs
//! before its holder is told; and that note forgotten if its holder is
//! reached on another link while the program still runs, since the end
//! may never have reached it.

use super::people::EndedBy;
use super::{REACHING_AGAIN, State, Terminal, unreachable_why};
use crate::checked_end::{Asker, Connection, counted_on};
use crate::link::Link;
use std::sync::{Arc, Weak};
use yori_proto::holder::ToHolder;
use yori_proto::{PersonId, Watcher};

/// Who ended its program, and the holder link their end was sent on.
pub(super) struct EndSent {
    by: EndedBy,
    link: Weak<Link>,
}

impl EndSent {
    pub(super) fn new(by: EndedBy, link: &Arc<Link>) -> EndSent {
        EndSent { by, link: Arc::downgrade(link) }
    }

    pub(super) fn by(&self) -> &EndedBy {
        &self.by
    }
}

/// A checked end: who asks, and everyone they named.
pub struct Check<'a> {
    pub asker: Asker<'a>,
    pub others: &'a [PersonId],
}

/// Why an end was refused: its program can't be told now, so nothing was
/// sent to its holder.
#[derive(Debug)]
pub enum CannotEnd {
    /// Its program has already ended, or its holder is saying how it
    /// ended while no daemon ran.
    Ended(String),
    /// Its program can't be told now, saying why.
    Unreachable(String),
}

impl CannotEnd {
    /// As words, for an end answered in words (`Kill`, `KillAll`).
    pub fn words(self) -> anyhow::Error {
        match self {
            CannotEnd::Ended(why) | CannotEnd::Unreachable(why) => anyhow::anyhow!(why),
        }
    }
}

/// Why a checked end was refused: nothing was sent to its holder.
#[derive(Debug)]
pub enum CheckedRefusal {
    /// As any end ([`CannotEnd`]).
    CannotEnd(CannotEnd),
    /// Someone on it wasn't named: everyone on it as the asker counts them
    /// ([`counted_on`]).
    Watched(Vec<Watcher>),
}

impl From<CannotEnd> for CheckedRefusal {
    fn from(cannot: CannotEnd) -> CheckedRefusal {
        CheckedRefusal::CannotEnd(cannot)
    }
}

impl Terminal {
    /// End its program (its holder hangs it up; its exit arrives as an
    /// event), as `by`'s end, decided and sent under its lock.
    /// `before_sending` is given whoever it will be listed as ended by (the
    /// first person whose end was sent, else `by`) just before the end is
    /// sent, for its record. Refused, nothing sent, while the program
    /// can't be told: ended, unreachable, or while the daemon reaches its
    /// holder again (its connection broke, or a restart in place failed).
    pub fn end(&self, by: Option<&EndedBy>, before_sending: impl FnOnce(Option<&EndedBy>)) -> Result<(), CannotEnd> {
        let mut state = self.state.lock().unwrap();
        self.may_end(&state)?;
        self.send_end(&mut state, by, before_sending)
    }

    /// As [`Terminal::end`], only if everyone on it but the asker's
    /// connection is among those `check` names: checked under the same
    /// lock as the end is sent, so nobody attaches between the two.
    pub fn end_checked(
        &self,
        by: &EndedBy,
        check: Check<'_>,
        before_sending: impl FnOnce(Option<&EndedBy>),
    ) -> Result<(), CheckedRefusal> {
        let mut state = self.state.lock().unwrap();
        self.may_end(&state)?;
        let on = on_it(&state, check.asker);
        if on.iter().any(|w| !check.others.contains(&w.id)) {
            return Err(CheckedRefusal::Watched(on));
        }
        Ok(self.send_end(&mut state, Some(by), before_sending)?)
    }

    /// End its program for no one (a start given up): as [`Terminal::end`].
    pub fn kill(&self) -> anyhow::Result<()> {
        self.end(None, |_| {}).map_err(CannotEnd::words)
    }

    /// Refused once its program has ended or is ending, or while it can't
    /// be told.
    fn may_end(&self, state: &State) -> Result<(), CannotEnd> {
        if state.ended.is_some() || state.exiting {
            let why = format!("{} has already ended; remove it to take it off the list", self.address());
            return Err(CannotEnd::Ended(why));
        }
        self.may_be_told(state)
    }

    /// Note who it will be listed as ended by, then send the end: the
    /// first whose end was sent is kept.
    fn send_end(
        &self,
        state: &mut State,
        by: Option<&EndedBy>,
        before_sending: impl FnOnce(Option<&EndedBy>),
    ) -> Result<(), CannotEnd> {
        let kept = state.end_sent.as_ref().map(|e| e.by.clone()).or_else(|| by.cloned());
        before_sending(kept.as_ref());
        let link = self.link();
        if !link.send_while_connected(ToHolder::Kill { id: self.holder_id }) {
            return Err(CannotEnd::Unreachable(format!("{} can't be ended now: {REACHING_AGAIN}", self.address())));
        }
        if state.end_sent.is_none() {
            state.end_sent = kept.map(|by| EndSent::new(by, &link));
        }
        Ok(())
    }

    /// Refused while its program can't be told to end ([`Terminal::end`]).
    pub fn may_be_ended_now(&self) -> anyhow::Result<()> {
        self.may_be_told(&self.state.lock().unwrap()).map_err(CannotEnd::words)
    }

    fn may_be_told(&self, state: &State) -> Result<(), CannotEnd> {
        let address = self.address();
        if state.unreachable {
            return Err(CannotEnd::Unreachable(format!("{address} can't be ended now: {}", unreachable_why(&address))));
        }
        if self.link().is_cut() {
            return Err(CannotEnd::Unreachable(format!("{address} can't be ended now: {REACHING_AGAIN}")));
        }
        Ok(())
    }

    /// Who its program was ended by, while the end is in flight and once
    /// it has exited.
    pub fn ended_by(&self) -> Option<EndedBy> {
        self.state.lock().unwrap().end_sent.as_ref().map(|e| e.by.clone())
    }

    /// Who ended its program, once it has exited: nobody while it runs,
    /// and nobody once it was lost, since how a lost program ended isn't
    /// known. What its helpers are listed as ended by, ended with it.
    pub fn exit_ended_by(&self) -> Option<EndedBy> {
        let state = self.state.lock().unwrap();
        let exited = matches!(state.ended, Some(super::Ending::Exited(_)));
        state.end_sent.as_ref().filter(|_| exited).map(|e| e.by.clone())
    }

    /// Who ended its program, as a daemon before this one kept it: the end
    /// was sent on the link it has now.
    pub fn restore_ended_by(&self, by: EndedBy) {
        let link = self.link();
        self.state.lock().unwrap().end_sent = Some(EndSent::new(by, &link));
    }
}

/// Everyone on it, as `asker` counts them: its watchers (its driver among
/// them) in the listing's order of members.
fn on_it(state: &State, asker: Asker<'_>) -> Vec<Watcher> {
    let on = state.watchers.iter().map(|(&id, w)| Connection {
        id,
        person: w.person,
        name: &w.who.name,
        fingerprint: w.who.fingerprint,
    });
    counted_on(asker, on)
}

/// Its holder was reached on `link`: an end sent on another link may
/// never have reached the program, which still runs, so nobody is noted
/// as ending it.
pub(super) fn reached_on(state: &mut State, link: &Arc<Link>) {
    let elsewhere = state.end_sent.as_ref().is_some_and(|e| !Weak::ptr_eq(&e.link, &Arc::downgrade(link)));
    if state.ended.is_none() && elsewhere {
        state.end_sent = None;
    }
}
