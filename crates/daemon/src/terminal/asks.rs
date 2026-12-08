//! Asks: a watcher asking the person who drives, the
//! ask handed, turned down, cancelled, unanswered after its wait or ended
//! otherwise, and both sides told how.

use super::event::{Event, Told};
use super::people::{Person, Who};
use super::watching::presence;
use super::{State, Terminal};
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use std::time::{Duration, Instant};
use yori_proto::AskOutcome;

/// One person's ask of a terminal's driver.
#[derive(Clone, Copy, Debug)]
pub(super) struct Asked {
    /// The asker's connection: told how it ends, and named to the driver.
    pub(super) by: u64,
    /// The asker as a person: one ask each.
    pub(super) who: Person,
    /// When it was put to the driver it waits on now.
    pub(super) since: Instant,
    /// How long it waits for an answer from `since` (`ask_wait` in [`yori_proto::timers`],
    /// shorter in tests): then it ends unanswered.
    wait: Duration,
}

impl Asked {
    fn due(&self) -> Instant {
        self.since + self.wait
    }
}

/// Who is turned down, until when, and by whom.
#[derive(Clone, Debug)]
pub(super) struct NotNow {
    who: Person,
    until: Instant,
    /// The driver who said it.
    by: Who,
}

impl Terminal {
    /// Each watcher still waiting on an ask is asked of connection `to`,
    /// which drives it now.
    pub(super) fn readdress_asks(&self, state: &State, to: u64) {
        for a in state.asks.iter().filter(|a| Some(a.who) != state.person(to)) {
            let _ = self.events.send(Event::ControlRequested { by: a.by, to });
        }
    }

    /// Every connection that drives it is told that `by`'s ask of them
    /// ended, and how: its card goes.
    pub(super) fn withdrawn(&self, state: &State, by: u64, outcome: AskOutcome) {
        self.withdrawn_from(&state.drivers(), [by], outcome);
    }

    /// Each of `drove` (the connections that drove it as the asks of
    /// `askers` were made of them) is told those asks ended, and how.
    pub(super) fn withdrawn_from(&self, drove: &[u64], askers: impl IntoIterator<Item = u64>, outcome: AskOutcome) {
        for by in askers {
            for &to in drove {
                let _ = self.events.send(Event::AskWithdrawn { to, by, outcome: outcome.clone(), said: None });
            }
        }
    }

    /// Take out the asks of watchers who may no longer drive: who they were, to
    /// be told.
    pub(super) fn drop_asks_of_those_who_may_not_drive(&self, state: &mut State) -> Vec<u64> {
        let session = self.session();
        let watchers = &state.watchers;
        let gone: Vec<u64> = state
            .asks
            .iter()
            .map(|a| a.by)
            .filter(|by| !watchers.get(by).is_some_and(|w| w.may_drive(session)))
            .collect();
        state.asks.retain(|a| !gone.contains(&a.by));
        gone
    }

    /// Tell each of `askers` that their ask ended, `outcome`.
    pub(super) fn tell_ended(&self, state: &State, askers: impl IntoIterator<Item = u64>, outcome: AskOutcome) {
        for to in askers {
            if state.watchers.contains_key(&to) {
                let _ = self.events.send(Event::AskEnded { to, outcome: outcome.clone(), said: None });
            }
        }
    }

    /// Start, move or stop the timer that ends asks unanswered: at most one per
    /// terminal, due when the first ask's wait ends, running only while an ask
    /// waits.
    pub(super) fn schedule_asks(&self, state: &mut State) {
        let Some(due) = state.asks.iter().map(Asked::due).min() else {
            state.ask_timer = None;
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else { return };
        let me = self.me.clone();
        let ending = async move {
            tokio::time::sleep_until(due.into()).await;
            let Some(t) = me.upgrade() else { return };
            let mut state = t.state.lock().unwrap();
            let now = Instant::now();
            let unanswered = take_asks(&mut state, |a| a.due() <= now);
            if !unanswered.is_empty() {
                let _ = t.events.send(Event::Presence(Arc::new(presence(&state))));
                for a in &unanswered {
                    t.tell_ended(&state, [a.by], AskOutcome::Unanswered);
                    t.withdrawn(&state, a.by, AskOutcome::Unanswered);
                }
            }
            // Its own guard goes once the lock does: the next one, if any,
            // is set meanwhile.
            let mine = state.ask_timer.take();
            t.schedule_asks(&mut state);
            drop(state);
            drop(mine);
        };
        // Any timer before this one is stopped: one is due at a time.
        state.ask_timer = Some(crate::TaskGuard::on(&runtime, ending));
    }

    /// Connection `id` asks the person who drives it for control: one ask per
    /// person at a time (asking again changes nothing), never within the wait
    /// after a "Not now", and never past [`yori_proto::MAX_ASKS`] waiting.
    pub(super) fn ask(&self, state: &mut State, id: u64, wait: Duration) -> Result<()> {
        let who = state.person(id).context("not attached to this terminal")?;
        if state.asks.iter().any(|a| a.who == who) {
            return Ok(());
        }
        let now = Instant::now();
        state.not_now.retain(|n| n.until > now);
        if let Some(n) = state.not_now.iter().find(|n| n.who == who) {
            let left = u32::try_from((n.until - now).as_millis().div_ceil(1000)).unwrap_or(u32::MAX);
            return Err(Told::NotNow { by: n.by.clone(), seconds: left }.into());
        }
        if state.asks.len() >= yori_proto::MAX_ASKS {
            bail!("{} people already ask to drive {}: ask again later", yori_proto::MAX_ASKS, self.address());
        }
        state.asks.push(Asked { by: id, who, since: now, wait });
        let _ = self.events.send(Event::Presence(Arc::new(presence(state))));
        for to in state.drivers() {
            let _ = self.events.send(Event::ControlRequested { by: id, to });
        }
        self.schedule_asks(state);
        Ok(())
    }

    /// Connection `id` takes back their person's ask: it
    /// ends, and the driver's card goes. Refused when they aren't asking.
    pub fn cancel_ask(&self, id: u64) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let who = state.person(id);
        let cancelled = take_asks(&mut state, |a| Some(a.who) == who);
        if cancelled.is_empty() {
            bail!("you aren't asking to drive {}", self.address());
        }
        let _ = self.events.send(Event::Presence(Arc::new(presence(&state))));
        for a in &cancelled {
            self.tell_ended(&state, [a.by], AskOutcome::Cancelled);
            self.withdrawn(&state, a.by, AskOutcome::Cancelled);
        }
        self.schedule_asks(&mut state);
        Ok(())
    }

    /// Connection `id`, of the person who drives it, turns `by`'s ask
    /// down: "Not now". Their ask ends, and their
    /// person's next one is refused for `not_now_wait` ([`yori_proto::timers`]).
    /// Refused from anyone but the driver, and for anyone not asking.
    pub fn turn_down(&self, id: u64, by: u64) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if !state.drives(id) {
            bail!("only the driver can say not now");
        }
        let Some(asked) = state.asks.iter().find(|a| a.by == by).copied() else {
            let name = state.watchers.get(&by).map(|w| w.who.name.clone());
            match name {
                Some(name) => bail!("{name} isn't asking to drive {}", self.address()),
                None => bail!("they aren't attached to this terminal"),
            }
        };
        let now = Instant::now();
        let Some(driver) = state.watchers.get(&id).map(|w| w.who.clone()) else {
            bail!("only the driver can say not now");
        };
        state.not_now.retain(|n| n.who != asked.who && n.until > now);
        state.not_now.push(NotNow {
            who: asked.who,
            until: now + yori_proto::timers::get().not_now_wait,
            by: driver.clone(),
        });
        take_asks(&mut state, |a| a.by == by);
        let _ = self.events.send(Event::Presence(Arc::new(presence(&state))));
        // Who said it, told both sides as a value.
        let turned_down = AskOutcome::TurnedDown { by: None };
        if state.watchers.contains_key(&by) {
            let (outcome, said) = (turned_down.clone(), Some(driver.clone()));
            let _ = self.events.send(Event::AskEnded { to: by, outcome, said });
        }
        for to in state.drivers() {
            let (outcome, said) = (turned_down.clone(), Some(driver.clone()));
            let _ = self.events.send(Event::AskWithdrawn { to, by, outcome, said });
        }
        self.schedule_asks(&mut state);
        Ok(())
    }
}

/// Take out the asks `which` picks, in the order they were made.
pub(super) fn take_asks(state: &mut State, which: impl Fn(&Asked) -> bool) -> Vec<Asked> {
    let (taken, kept) = std::mem::take(&mut state.asks).into_iter().partition(|a| which(a));
    state.asks = kept;
    taken
}
