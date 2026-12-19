//! Starting terminals: a start begun in its session (a member's within
//! their cap), its program started in the current holder, and helpers of
//! another terminal.

use crate::conn::Conn;
use crate::conversation;
use crate::grant::RecordedStarter;
use crate::link::{self, Link};
use crate::ports::Taken;
use crate::session::Sessions;
use crate::starts_in_flight::StartInFlight;
use crate::terminal::{FirstScreen, InHolder, Place, Terminal, new_screen};
use crate::{Daemon, MEMBER_TERMINALS, holder, state, terminal};
use anyhow::{Result, bail};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use yori_proto::holder::ToHolder;
use yori_proto::{self as proto, Role};

impl Daemon {
    /// Start a terminal at `place` (just begun in its session) for `conn`,
    /// who is a member of that session from now on.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn start_for(
        &self,
        place: Place,
        conn: &Conn,
        command: Option<Vec<String>>,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        keep: bool,
    ) -> Result<Arc<Terminal>> {
        let (session, written) = (place.session, place.id);
        let starter = (RecordedStarter::Named(conn.starter()), Some(conn.name.clone()));
        let t = match self.spawn_terminal(place, starter, Some(conn.told()), command, cwd, cols, rows, keep).await {
            Ok(t) => t,
            Err(e) => {
                self.unwrite(written).await;
                return Err(e);
            }
        };
        // Answered only once its record is written, so a crash any time
        // after the answer finds it in its holder as itself: the record
        // says which holder has it, as what, and where it belongs (the
        // sessions file, written in the background for one not kept, adds
        // nothing to that). For one not kept, a record that can't be
        // written is only logged: it was written down before it started,
        // and is found there by its address. A kept one is answered only
        // once its record is written and then the sessions file says it
        // started (no longer pending), so a reboot after the answer brings
        // it back, and a crash finds it in its holder rather than bringing
        // it back as a shell too. If either can't be written, it is ended
        // and taken off the list, as if it had never started: memory and
        // the files agree.
        let recorded = self.records_written().await;
        if !keep {
            self.save_sessions();
        } else {
            let patch = move |file: &mut state::SessionsFile| {
                for e in file.sessions.iter_mut().flat_map(|s| &mut s.terminals).filter(|e| e.id == written) {
                    e.pending = false;
                }
            };
            let settled = match recorded {
                Ok(()) => self.persist(patch, || Ok(())).await,
                Err(e) => Err(e),
            };
            if let Err(e) = settled {
                self.unstarted(&t);
                let _ = t.kill();
                self.unwrite(written).await;
                return Err(e.context("it wasn't started"));
            }
        }
        let role = conn.grant.role_in(session).unwrap_or(Role::Viewer);
        self.sessions.lock().unwrap().join(session, conn.id, conn.who(role));
        Ok(t)
    }

    /// A member (a grant of some sessions) may start another terminal in
    /// `session` only while they run fewer than [`MEMBER_TERMINALS`] there
    /// that they started. Owners of the machine aren't
    /// capped by it.
    ///
    /// Counted and begun under the sessions lock, in one step: the terminals
    /// listed that they started and are running (or lost, and kept: they
    /// come back), and those they are starting now, whose places are held
    /// until each is listed or refused (the [`Starting`] returned).
    pub(crate) fn begin_start(
        &self,
        sessions: &mut Sessions,
        conn: &Conn,
        session: u64,
        name: Option<&str>,
    ) -> Result<(Place, Option<Starting>)> {
        if conn.grant.owns_machine() {
            return Ok((sessions.begin_in(session, name)?, None));
        }
        let me = conn.starter();
        let mut starting = self.member_starts.lock().unwrap();
        if let Some(s) = sessions.get(session) {
            let listed = |id: u64| s.terminals().iter().any(|t| t.id() == id);
            let counted = |t: &&Arc<Terminal>| t.started_by().is(me) && (t.is_running() || t.is_lost_kept());
            let running = s.terminals().iter().filter(counted).count();
            let begun = starting.iter().filter(|(id, (sid, by))| *sid == session && *by == me && !listed(**id)).count();
            if running + begun >= MEMBER_TERMINALS {
                bail!("you already run {MEMBER_TERMINALS} terminals in {}", s.name());
            }
        }
        let place = sessions.begin_in(session, name)?;
        starting.insert(place.id, (session, me));
        let held = Starting { daemon: self.me.clone(), id: place.id };
        Ok((place, Some(held)))
    }

    /// The start of `place`, just begun in its session, held until it is
    /// listed or the [`Begun`] returned is dropped.
    pub(crate) fn begun(&self, place: &Place) -> Begun {
        Begun { daemon: self.me.clone(), session: place.session, place: place.id }
    }

    /// Start a program in the current version's holder (starting that
    /// holder first if there is none) as the terminal at `place`, which
    /// was begun in its session: it is in it once this returns, and if it
    /// fails, the session no longer waits for it. Kept if `keep`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn spawn_terminal(
        &self,
        place: Place,
        (started_by, started_name): (RecordedStarter, Option<String>),
        by: Option<proto::Person>,
        command: Option<Vec<String>>,
        cwd: Option<String>,
        cols: u16,
        rows: u16,
        keep: bool,
    ) -> Result<Arc<Terminal>> {
        self.spawn_helper(place, (started_by, started_name), by, command, cwd, (cols, rows), keep, None).await
    }

    /// As [`Daemon::spawn_terminal`], a helper of `parent` (its id, and
    /// whether it outlives it) when given: listed so from
    /// the first.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn spawn_helper(
        &self,
        place: Place,
        (started_by, started_name): (RecordedStarter, Option<String>),
        by: Option<proto::Person>,
        command: Option<Vec<String>>,
        cwd: Option<String>,
        (cols, rows): (u16, u16),
        keep: bool,
        parent: Option<(&Terminal, bool)>,
    ) -> Result<Arc<Terminal>> {
        let (session, begun) = (place.session, place.id);
        let asked = cwd.clone();
        let spawned = match self.spawn_program(&place, (started_by, by.as_ref()), command, cwd, (cols, rows)).await {
            Ok(s) => s,
            Err(e) => {
                self.sessions.lock().unwrap().abandoned(session, begun);
                return Err(e);
            }
        };
        self.stops.before_recording_start();
        let Spawned { shown, screen, folder, run } = spawned;
        let in_holder = InHolder { link: run.link.clone(), id: run.id };
        let t = Terminal::new(place, started_by, shown, in_holder, FirstScreen::fresh(screen));
        t.set_token_hash(Some(holder::sweep::TokenHash::of(run.start.token())));
        if let Some((parent, outlive)) = parent {
            t.set_parent(Some(parent.id()), outlive);
        }
        t.show_starter(self.starter_shown(started_by, started_name));
        t.knows_program(run.program.id);
        t.started_in(asked);
        t.set_conversation(self.starting_conversation(t.id()));
        t.set_keep(keep)?;
        self.saves(&t);
        self.history_says_started(&t, parent, by, folder);
        self.list_started(&t, run)?;
        Ok(t)
    }

    /// Terminal `t`'s session's history says it started (by `by`; none:
    /// the daemon bringing a kept one back), as a helper of `parent` if it
    /// is one, else in `folder`.
    ///
    /// Before anything of its program can say it ended: its holder said
    /// the folder it started in with its start, before the daemon watches
    /// it. Before it is listed, too: a handover seals the sessions file
    /// before the history, so a start listed in time to be written down
    /// not pending was also recorded in time, and one recorded too late is
    /// still pending there, for the next daemon to record. Never neither.
    fn history_says_started(
        &self,
        t: &Terminal,
        parent: Option<(&Terminal, bool)>,
        by: Option<proto::Person>,
        folder: Option<String>,
    ) {
        let started = match (parent, by) {
            // A helper's start says which terminal started it, for whom.
            (Some((parent, _)), Some(by)) => proto::Happened::HelperStarted {
                terminal: t.id(),
                address: t.address(),
                parent: parent.id(),
                parent_address: parent.address(),
                by,
            },
            (_, by) => conversation::started(t, by, folder),
        };
        self.history.record(t.session(), &t.session_name(), started);
    }

    /// Terminal `t`, its program running as `run` says, is listed in its
    /// session, its record completed, and its output routed to it. If its
    /// record is gone or its output can't be routed, it is taken off the
    /// list again (and a program no record names is ended as its start is
    /// dropped).
    fn list_started(&self, t: &Arc<Terminal>, run: ProgramRun) -> Result<()> {
        self.stops.before_listing_start();
        let ProgramRun { link, id, start, program, cgroup } = run;
        // In its session before its output is routed to it, so if it ends
        // at once it leaves the session again. Its caller writes both state
        // files with it in ([`Daemon::start_for`]; at start, `adopt_all`).
        self.sessions.lock().unwrap().started(t.clone());
        if let Err(e) = self.record((link.hello.instance, id), start.token(), t, program, cgroup) {
            self.unstarted(t);
            return Err(e);
        }
        start.settled();
        if let Err(e) = link.watch(id, t.clone(), 0) {
            self.unstarted(t);
            return Err(e);
        }
        self.watch_ports_of(t, (link.hello.instance, id), Taken::Started);
        Ok(())
    }

    /// Terminal `t` was started but is taken off the list again, as if it
    /// had never started (its record or its start couldn't be written):
    /// its history says the daemon removed it.
    fn unstarted(&self, t: &Arc<Terminal>) {
        self.removed_by_daemon(t);
        self.remove_terminal(t);
    }

    /// Start the program for the terminal at `place`, started by
    /// `starter` ([`Spawned`]).
    async fn spawn_program(
        &self,
        place: &Place,
        (starter, by): (RecordedStarter, Option<&proto::Person>),
        command: Option<Vec<String>>,
        cwd: Option<String>,
        (cols, rows): (u16, u16),
    ) -> Result<Spawned> {
        // Before the program starts, so a failure here leaves nothing running.
        let screen = new_screen(cols, rows)?;
        // Everything the program starts inherits it, and ends with it.
        let token = self.token_key.new_token()?;
        let shown = shown(&command);
        let terminal = place.name.clone().unwrap_or_else(|| place.number.to_string());
        let shell_env = crate::shell_integration::env_for_spawn(&self.config.home, &command, by).await;
        let spawn = |token: &str| ToHolder::Spawn {
            id: 0,
            name: place.address(),
            command: shown.clone(),
            argv: command.clone(),
            cwd: cwd.clone(),
            env: [
                ("TERM".into(), "xterm-256color".into()),
                ("YORI_SESSION".into(), place.session_name.clone()),
                ("YORI_TERMINAL".into(), terminal.clone()),
                (holder::sweep::TOKEN_VAR.into(), token.into()),
            ]
            .into_iter()
            .chain(shell_env.clone())
            .collect(),
            cols,
            rows,
        };
        let (link, id, answer, start) = self.ask_holder(place, &token, starter, &spawn).await?;
        let link::Begun { started, folder } = match answer.await {
            Ok(Ok(begun)) => begun,
            Ok(Err(reason)) => {
                start.refused();
                bail!("{reason}");
            }
            Err(_) => {
                start.holder_gone();
                bail!("the holder stopped while starting {shown}");
            }
        };
        // The program leads a session of its own, whose id is its pid. A
        // holder that couldn't read when it started (a program that ended at
        // once) doesn't say: read now.
        let program = match started.started {
            Some(at) => holder::sweep::Session { id: started.pid, started: Some(at) },
            None => holder::sweep::Session::of_program(started.pid),
        };
        let run = ProgramRun { link, id, start, program, cgroup: started.cgroup };
        Ok(Spawned { shown, screen, folder, run })
    }

    /// Ask the current holder (a new one, if the current one is closing:
    /// its last terminal just ended) to start the program `spawn` asks for
    /// with a token, the terminal at `place`, with `token` (or a fresh one,
    /// if another terminal has that: the start's), started by `starter`.
    /// Its record is written down first ([`Daemon::record_start`]), so a call
    /// its program makes, a crash or a hand-over always finds it. Returns
    /// its holder, its id there, the answer to come, and its start in
    /// flight.
    async fn ask_holder(
        &self,
        place: &Place,
        token: &str,
        starter: RecordedStarter,
        spawn: &(dyn Fn(&str) -> ToHolder + Sync),
    ) -> Result<(Arc<Link>, u64, link::Answer, StartInFlight)> {
        loop {
            let link = self.current_holder().await?;
            let Ok(id) = link.reserve() else { continue };
            let Some(mut start) = self.record_start(&link, id, place, token, starter).await? else { continue };
            if let Ok(answer) = self.ask_spawn(&link, id, spawn(start.token())) {
                start.sent();
                return Ok((link, id, answer, start));
            }
        }
    }
}

/// A command as listings show it: its words, or `shell` for the default.
pub(crate) fn shown(command: &Option<Vec<String>>) -> String {
    command.as_ref().map(|c| c.join(" ")).unwrap_or_else(|| "shell".into())
}

/// A program [`Daemon::spawn_program`] started.
struct Spawned {
    /// Its command, as listings show it.
    shown: String,
    /// A blank screen.
    screen: terminal::Screen,
    /// The folder its holder started it in, as the holder said it with
    /// its start (`None`: not a full path within the bound).
    folder: Option<String>,
    /// Where it runs, as its terminal's record keeps it.
    run: ProgramRun,
}

/// Where a started program runs and what ends it: what its terminal's
/// record keeps ([`Daemon::list_started`]).
struct ProgramRun {
    /// Its holder, and its id there.
    link: Arc<Link>,
    id: u64,
    /// Its start, in flight until its terminal is listed.
    start: StartInFlight,
    /// Its Unix session, and its own cgroup's directory, if it has one.
    program: holder::sweep::Session,
    cgroup: Option<PathBuf>,
}

/// A start begun in its session ([`Sessions::begin_in`],
/// [`Sessions::begin_new`]), given up once this is dropped unless it was
/// listed by then: a request dropped at any of its awaits (its connection
/// went, or its member's access was taken away) leaves its session as it
/// was before the start began, as a refused one does. Dropped only
/// without the sessions lock held, which it takes.
pub(crate) struct Begun {
    daemon: Weak<Daemon>,
    session: u64,
    place: u64,
}

impl Drop for Begun {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.upgrade() {
            d.sessions.lock().unwrap().abandoned(self.session, self.place);
        }
    }
}

/// A member's start in progress, held against their cap until dropped
/// ([`Daemon::begin_start`]).
pub(crate) struct Starting {
    daemon: Weak<Daemon>,
    id: u64,
}

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.upgrade() {
            d.member_starts.lock().unwrap().remove(&self.id);
        }
    }
}
