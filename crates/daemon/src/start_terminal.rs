//! Starting terminals: a start begun in its session (a member's within
//! their cap), its program started in the current holder, and helpers of
//! another terminal.

use crate::conn::Conn;
use crate::conversation;
use crate::grant::RecordedStarter;
pub(crate) mod checked;
mod program;
pub(crate) mod source;

use crate::link::Link;
use crate::ports::Taken;
use crate::session::Sessions;
use crate::terminal::{FirstScreen, InHolder, Place, Terminal};
use crate::{Daemon, MEMBER_TERMINALS, holder, state, terminal};
use anyhow::{Result, bail};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use yori_proto::{self as proto, Role};

impl Daemon {
    /// Start a terminal at `place` (just begun in its session) for `conn`,
    /// who is a member of that session from now on.
    pub(crate) async fn start_for(&self, place: Place, conn: &Conn, program: StartProgram) -> Result<Arc<Terminal>> {
        let (session, written, keep) = (place.session, place.id, program.keep);
        let starter = (RecordedStarter::Named(conn.starter()), Some(conn.name.clone()));
        let origin = StartOrigin { starter, person: Some(conn.told()) };
        let t = match self.spawn_configured(place, origin, program, None).await {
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
        // and is found there by its address. For a kept terminal, write
        // its record before clearing pending in the sessions file. This
        // lets a reboot recover it and a crash adopt it exactly once.
        // If either write fails, end and unlist it so memory agrees with disk.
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
        let program = StartProgram::new(command, cwd, (cols, rows), keep);
        let origin = StartOrigin { starter: (started_by, started_name), person: by };
        self.spawn_configured(place, origin, program, parent).await
    }

    pub(crate) async fn spawn_configured(
        &self,
        place: Place,
        origin: StartOrigin,
        program: StartProgram,
        parent: Option<(&Terminal, bool)>,
    ) -> Result<Arc<Terminal>> {
        let StartOrigin { starter: (started_by, started_name), person: by } = origin;
        let (session, begun) = (place.session, place.id);
        let (asked, keep) = (program.cwd.clone(), program.keep);
        let launch = program::Launch { starter: started_by, by: by.as_ref(), program };
        let spawned = match self.spawn_program(&place, launch).await {
            Ok(s) => s,
            Err(e) => {
                self.sessions.lock().unwrap().abandoned(session, begun);
                return Err(e);
            }
        };
        self.stops.before_recording_start();
        let Spawned { shown, screen, folder, run, mic_ready } = spawned;
        let in_holder = InHolder { link: run.link.clone(), id: run.id };
        let t = Terminal::new(place, started_by, shown, in_holder, FirstScreen::fresh(screen));
        t.set_token_hash(Some(holder::sweep::TokenHash::of(run.start.token())));
        t.set_mic_ready(mic_ready);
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
}

/// A command as listings show it: its words, or `shell` for the default.
pub(crate) fn shown(command: &Option<Vec<String>>) -> String {
    command
        .as_ref()
        .map(|command| holder::program::kept_chat::fork_command_shown(command).unwrap_or_else(|| command.join(" ")))
        .unwrap_or_else(|| "shell".into())
}

pub(crate) struct StartOrigin {
    pub(crate) starter: (RecordedStarter, Option<String>),
    pub(crate) person: Option<proto::Person>,
}

pub(crate) struct StartProgram {
    pub(crate) command: Option<Vec<String>>,
    pub(crate) cwd: Option<String>,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) keep: bool,
    pub(crate) source: Option<source::StartSource>,
    pub(crate) checked_folder: Option<holder::checked_folder::CheckedFolder>,
    pub(crate) chat_exclusion: Option<holder::program::kept_chat::ForkOrigin>,
    dispatch: Option<checked::Dispatch>,
}

impl StartProgram {
    pub(crate) fn new(command: Option<Vec<String>>, cwd: Option<String>, size: (u16, u16), keep: bool) -> Self {
        Self {
            command,
            cwd,
            cols: size.0,
            rows: size.1,
            keep,
            source: None,
            checked_folder: None,
            chat_exclusion: None,
            dispatch: None,
        }
    }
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
    /// Spawned with Yori's virtual microphone environment.
    mic_ready: bool,
}

/// Where a started program runs and what ends it: what its terminal's
/// record keeps ([`Daemon::list_started`]).
struct ProgramRun {
    /// Its holder, and its id there.
    link: Arc<Link>,
    id: u64,
    /// Its start, in flight until its terminal is listed.
    start: crate::starts_in_flight::StartInFlight,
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
