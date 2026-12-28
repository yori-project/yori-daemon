//! The one worker of a machine: it looks at what each step covers here, and
//! makes the files match what is wanted.
//!
//! The environment of the one who asked for the work is part of what is wanted
//! ([`yori_setup::Wanted::caller`]), so it is read with it, under one lock, and
//! work never runs with another's.

use super::State;
use super::steps::{Facts, STEPS};
use crate::Daemon;
use crate::config::Launch;
use crate::log::log;
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use tokio::sync::Notify;
use yori_setup::{Environment, Item, Pending, Step, Wanted, reconcile};

/// Looks with nothing to do are at least this far apart, however often a
/// client asks: each runs the person's login shell.
const BETWEEN_LOOKS: Duration = Duration::from_secs(5);

/// Holds the daemon only while it works, so it never keeps one from ending.
pub(super) async fn run(daemon: Weak<Daemon>, wake: Arc<Notify>) {
    // How long until the login shell is asked again, while it keeps failing.
    let mut again: Option<Duration> = None;
    loop {
        if !is_woken(&wake, again).await && !daemon.upgrade().is_some_and(|me| me.is_a_look_awaited()) {
            again = None;
            continue;
        }
        while let Some(wait) = daemon.upgrade().and_then(|me| me.rest_before_looking()) {
            // An answer meanwhile is taken up at once.
            let _ = tokio::time::timeout(wait, wake.notified()).await;
        }
        let Some(me) = daemon.upgrade() else { return };
        let answers = me.setup.state.lock().unwrap().answers;
        let looked = me.clone().look_and_work(STEPS).await;
        again = (looked == Looked::ShellFailed).then(|| longer(again));
        me.setup.state.lock().unwrap().taken_up = answers;
        me.setup.looked.send_replace(true);
        me.setup.tell();
    }
}

/// Whether there is something to do, else `again` has passed.
async fn is_woken(wake: &Notify, again: Option<Duration>) -> bool {
    match again {
        Some(wait) => tokio::time::timeout(wait, wake.notified()).await.is_ok(),
        None => {
            wake.notified().await;
            true
        }
    }
}

fn longer(again: Option<Duration>) -> Duration {
    let timers = yori_proto::timers::get();
    again.map_or(timers.setup_again_first, |last| (last * 2).min(timers.setup_again_most))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Looked {
    Done,
    /// The login shell didn't say what it has, and may if asked again.
    ShellFailed,
}

/// The `login` shell's, and over it what a `caller` at a command line said of
/// its own: both know programs, and the caller where settings are. None when
/// neither is known.
pub(super) fn joined(login: Option<&Environment>, caller: &Environment) -> Option<Environment> {
    let Some(login) = login else { return (!caller.is_empty()).then(|| caller.clone()) };
    let paths: Vec<&OsString> =
        [caller, login].into_iter().filter_map(|side| side.get("PATH")).filter(|v| !v.is_empty()).collect();
    let folders: Vec<_> =
        paths.into_iter().flat_map(std::env::split_paths).filter(|p| !p.as_os_str().is_empty()).collect();
    let mut joined = login.clone();
    joined.extend(caller.clone());
    if !folders.is_empty() {
        let path = std::env::join_paths(folders).expect("each was split from a PATH");
        joined.insert("PATH".into(), path);
    }
    Some(joined)
}

impl Daemon {
    /// None when somebody waits for an answer to be carried out.
    fn rest_before_looking(&self) -> Option<Duration> {
        let state = self.setup.state.lock().unwrap();
        if state.steps.values().any(|wanted| wanted.pending.is_some()) {
            return None;
        }
        BETWEEN_LOOKS.checked_sub(state.looked_at?.elapsed())
    }

    /// Whether a look can tell anyone, or do, anything.
    fn is_a_look_awaited(&self) -> bool {
        !self.setup.watchers.lock().unwrap().is_empty()
            || self.setup.state.lock().unwrap().steps.values().any(Wanted::is_worth_a_look)
    }

    async fn look_and_work(self: Arc<Self>, steps: &'static [Facts]) -> Looked {
        let Some(home) = self.setup.state.lock().unwrap().home.clone() else { return Looked::Done };
        let login = self.setup.shells.environment(&self.config.launch).await;
        if let Err(why) = &login {
            log!(self.config.log, "yori: asking the login shell what can be set up on this machine: {why:#}");
        }
        let can_ask_again = login.is_err() && !matches!(self.config.launch, Launch::InProcess);
        let known = Arc::new((home, login.ok()));
        for facts in steps {
            let (me, known) = (self.clone(), known.clone());
            let working = tokio::task::spawn_blocking(move || {
                let (home, login) = &*known;
                while me.work_on(facts, home, login.as_ref()) {}
            });
            if let Err(why) = working.await {
                log!(self.config.log, "yori: setting up {} broke off: {why}", facts.id);
                self.work_broke_off(facts);
            }
        }
        self.setup.state.lock().unwrap().looked_at = Some(Instant::now());
        if can_ask_again { Looked::ShellFailed } else { Looked::Done }
    }

    /// Do what is wanted of a step now. Whether an answer came meanwhile, so
    /// there is more to do at once.
    fn work_on(&self, facts: &'static Facts, home: &Path, login: Option<&Environment>) -> bool {
        let wanted = self.begin_on(facts);
        let nobody = Environment::new();
        let caller = wanted.as_ref().map_or(&nobody, |wanted| &wanted.caller);
        let Some(environment) = joined(login, caller) else {
            // Without knowing where settings are, nothing is touched.
            self.setup.state.lock().unwrap().working = None;
            return false;
        };
        let Ok(step) = (facts.at)(home, &environment) else {
            // Not a home this step is for: it isn't listed.
            let mut state = self.setup.state.lock().unwrap();
            state.items.remove(facts.id);
            state.working = None;
            return false;
        };
        let mut items = step.items();
        self.setup.state.lock().unwrap().items.insert(facts.id, items.clone());
        let is_removal = wanted.as_ref().is_some_and(|wanted| wanted.pending == Some(Pending::Remove));
        if let (true, Some(Ok(usual))) = (is_removal, login.map(|login| (facts.at)(home, login))) {
            // An earlier release wrote there without a record, and a removal
            // says everything is out.
            items.extend(usual.items());
        }
        wanted.is_some_and(|wanted| self.make_match(facts, step.as_ref(), &items, &wanted))
    }

    /// As [`Daemon::work_on`] says.
    fn make_match(&self, facts: &'static Facts, step: &dyn Step, items: &[Item], wanted: &Wanted) -> bool {
        self.setup.tell();
        let stop = || {
            let state = self.setup.state.lock().unwrap();
            state.sealed || state.steps.get(facts.id).is_none_or(|now| now.change != wanted.change)
        };
        let outcome = reconcile(step, items, wanted, &stop);
        let mut state = self.setup.state.lock().unwrap();
        state.working = None;
        let again = self.keep_outcome(&mut state, facts, outcome, wanted.change);
        drop(state);
        self.setup.tell();
        again
    }

    /// So it is told as failed, never as still going on.
    fn work_broke_off(&self, facts: &'static Facts) {
        let mut state = self.setup.state.lock().unwrap();
        state.working = None;
        if let Some(wanted) = state.steps.get_mut(facts.id) {
            wanted.broke_off();
        }
    }

    /// What is wanted of the step now, if there is anything to do about it.
    fn begin_on(&self, facts: &'static Facts) -> Option<Wanted> {
        let mut state = self.setup.state.lock().unwrap();
        let wanted = state.steps.get(facts.id).filter(|wanted| wanted.is_worth_a_look()).cloned()?;
        if state.sealed {
            return None;
        }
        state.working = Some(facts.id);
        Some(wanted)
    }

    /// Whether an answer came meanwhile, so there is more to do at once.
    fn keep_outcome(&self, state: &mut State, facts: &Facts, outcome: yori_setup::Outcome, change: u64) -> bool {
        let Some(wanted) = state.steps.get_mut(facts.id) else { return false };
        let before = wanted.clone();
        wanted.take_in(outcome, change);
        let (unchanged, again) = (*wanted == before, wanted.change != change);
        if unchanged || state.sealed {
            return again && !state.sealed;
        }
        if let Err(why) = state.save() {
            // Told as failed, and done again by a retry or the next start.
            log!(self.config.log, "yori: keeping what was set up: {why:#}");
            let wanted = state.steps.get_mut(facts.id).expect("just there");
            (wanted.pending, wanted.caller) = (before.pending, before.caller);
            wanted.broke_off();
        }
        again
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;
    use yori_setup::{Answer, Standing};

    fn environment<const N: usize>(variables: [(&str, &str); N]) -> Environment {
        variables.into_iter().map(|(name, value)| (name.to_string(), value.into())).collect()
    }

    #[test]
    fn a_callers_programs_come_first_and_its_folders_win() {
        let login = environment([("PATH", "/login:/bin"), ("FOLDER", "/login")]);
        let caller = environment([("PATH", "/own"), ("FOLDER", "/own")]);
        let both = joined(Some(&login), &caller).unwrap();
        assert_eq!((both["PATH"].to_str(), both["FOLDER"].to_str()), (Some("/own:/login:/bin"), Some("/own")));
        assert_eq!(joined(Some(&login), &Environment::new()), Some(login.clone()));
        let only_folder = joined(Some(&login), &environment([("FOLDER", "/own")])).unwrap();
        assert_eq!((&only_folder["PATH"], only_folder["FOLDER"].to_str()), (&login["PATH"], Some("/own")));
        assert_eq!(joined(None, &caller), Some(caller));
        assert_eq!(joined(None, &Environment::new()), None);
    }

    const PANICS: &[Facts] = &[Facts {
        id: "panics",
        revision: 1,
        title: "",
        line: "",
        asks: true,
        at: |_, _| panic!("a step's own mistake"),
    }];

    #[tokio::test]
    async fn work_that_panics_is_told_as_failed_and_never_as_going_on() {
        let home = Scratch::new();
        let daemon = Daemon::new();
        for asked in [true, false] {
            let mut wanted = Wanted::default();
            wanted.answer(Answer::SetUp, 1, environment([("PATH", "/bin")]));
            if !asked {
                // Agreed to before, and only looked at again.
                wanted.pending = None;
            }
            {
                let mut state = daemon.setup.state.lock().unwrap();
                state.home = Some(home.path().to_path_buf());
                state.steps = [("panics".to_string(), wanted)].into();
            }
            daemon.clone().look_and_work(PANICS).await;
            let state = daemon.setup.state.lock().unwrap();
            let wanted = &state.steps["panics"];
            assert_eq!(wanted.standing(1, true, state.is_working_on("panics", wanted)), Standing::Failed, "{asked}");
        }
    }
}
