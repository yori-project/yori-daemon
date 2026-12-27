//! Orchestration (agents.md, Orchestration): what an agent
//! asks of terminals through `yori run`, `send`, `keys` and `read`, decided
//! here with the authority of the connection's grant. From inside a
//! terminal that is its starter's ([`crate::Daemon::serve_local`]).
//!
//! - **Helpers**: `Run` starts a terminal in the calling terminal's
//!   session, started by its starter, whose **parent** it is. It is in no
//!   tab. When its parent's program ends (exits, is ended or is lost), each
//!   running helper not started to outlive it is ended as `Kill` ends one,
//!   and theirs in turn as they end; exited helpers stay listed and are
//!   removed with their parent. At most [`proto::MAX_HELPERS`] running per
//!   parent and [`proto::MAX_SESSION_HELPERS`] per session; never kept.
//! - **Typing** (D26): `Send` and `Keys` type as the connection's
//!   person, never taking control: delivered while that person drives the
//!   terminal, or nobody does and they may drive; refused while another
//!   person drives. They wait until no person has typed into it for
//!   [`proto::QUIET`], at most `quiet_most` ([`proto::timers`]): a timer runs only
//!   while one waits. The terminal's screen encodes them in its modes now.
//!   Delivered, the turn the terminal owes from then is noted.
//! - **Reading**: `Read` is the screen as text, for anyone who may
//!   watch the terminal, changing nothing of presence.
//!
//! Refusals are values ([`proto::Refusal`]), which the client words (D27).

use crate::grant::RecordedStarter;
use crate::terminal::{AgentTyping, Terminal, Typed};
use crate::{Conn, Daemon, log, state};
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_proto::{self as proto, Placed, Refusal, Role, ServerMsg};

impl Daemon {
    /// `Run`: start a helper of the terminal `conn` was made from.
    pub(crate) async fn run_helper(
        &self,
        conn: &Conn,
        id: u64,
        name: Option<String>,
        command: Vec<String>,
        cwd: Option<String>,
        outlive: bool,
    ) -> Result<ServerMsg> {
        let refused = |refusal| Ok(ServerMsg::Refused { id, refusal });
        let Some(parent) = conn.caller.terminal().and_then(|t| self.terminal_by_id(t)) else {
            return refused(Refusal::NotInTerminal);
        };
        let session = parent.session();
        let role = conn.grant.role_in(session);
        if !role.is_some_and(Role::can_drive) {
            return refused(Refusal::NotAllowed);
        }
        if !parent.is_running() {
            return refused(Refusal::Ended);
        }
        if command.is_empty() {
            bail!("say what the helper runs: yori run -- <command>");
        }
        let command = Some(command);
        crate::check_command(&command)?;
        crate::check_folder(&cwd)?;
        self.not_handing_over()?;
        // Counted with every helper listed: the caller holds
        // `helpers_starting`, so none is being started meanwhile.
        let (place, _starting) = {
            let running = |t: &&Arc<Terminal>| t.is_running() && t.parent().is_some();
            let all: Vec<Arc<Terminal>> = {
                let sessions = self.sessions.lock().unwrap();
                sessions.get(session).map(|s| s.terminals().to_vec()).unwrap_or_default()
            };
            let of_parent = all.iter().filter(running).filter(|t| t.parent().map(|p| p.0) == Some(parent.id())).count();
            let in_session = all.iter().filter(running).count();
            if of_parent >= proto::MAX_HELPERS as usize {
                return refused(Refusal::TooManyHelpers { most: proto::MAX_HELPERS });
            }
            if in_session >= proto::MAX_SESSION_HELPERS as usize {
                return refused(Refusal::TooManyHelpers { most: proto::MAX_SESSION_HELPERS });
            }
            self.begin_start(&mut self.sessions.lock().unwrap(), conn, session, name.as_deref())?
        };
        let _begun = self.begun(&place);
        // Started by the parent's starter, as its listing names them.
        let started_by = parent.started_by().starter().unwrap_or(conn.starter());
        let started_name = parent.starter_name().unwrap_or_else(|| conn.name.clone());
        let helper = crate::StartedAs {
            by: started_by,
            name: started_name,
            parent: Some(parent.id()),
            outlive,
            conversation: None,
        };
        let _written = self.write_down(&place, &command, &cwd, false, &helper).await?;
        let (cols, rows) = parent.size();
        let written = place.id;
        let started = (RecordedStarter::Named(helper.by), Some(helper.name.clone()));
        // Its start is in the session history as its parent's.
        let by = parent.starter_person().unwrap_or_else(|| conn.told());
        let parenting = Some((&*parent, outlive));
        let spawned = self.spawn_helper(place, started, Some(by), command, cwd, (cols, rows), false, parenting);
        let t = match spawned.await {
            Ok(t) => t,
            Err(e) => {
                self.unwrite(written).await;
                return Err(e);
            }
        };
        if let Err(e) = self.records_written().await {
            log!(self.config.log, "yori: helper {}'s record couldn't be written: {e:#}", t.address());
        }
        self.save_sessions();
        // Its parent may have ended while it started: then it goes too.
        if !outlive && !parent.is_running() {
            let _ = self.end_as(&t, parent.exit_ended_by().as_ref());
        }
        Ok(ServerMsg::Ran {
            id,
            helper: Placed { id: t.id(), address: t.address() },
            parent: Placed { id: parent.id(), address: parent.address() },
        })
    }

    /// `Send` and `Keys`: type `what` into the terminal at `address`
    /// as `conn`'s person, once nobody has typed into it for a moment.
    pub(crate) async fn agent_types(
        &self,
        conn: &Conn,
        id: u64,
        address: &str,
        what: AgentTyping,
    ) -> Result<ServerMsg> {
        let refused = |refusal| Ok(ServerMsg::Refused { id, refusal });
        let Ok(t) = self.terminal_at(conn, address) else { return refused(Refusal::NotFound) };
        let role = conn.role_in(&t)?;
        if !role.can_drive() {
            return refused(Refusal::NotAllowed);
        }
        let give_up = tokio::time::Instant::now() + proto::timers::get().quiet_most;
        loop {
            // Whether it may drive is read again at each try: a key whose
            // role was lowered meanwhile no longer types.
            let may_drive = conn.grant.role_in(t.session()).is_some_and(Role::can_drive);
            match t.type_as_agent(conn.id, conn.person(), may_drive, &what) {
                Typed::Delivered => break,
                Typed::Refused(refusal) => return refused(refusal),
                Typed::Failed(why) => bail!("nothing was typed into {}: {why}", t.address()),
                Typed::NotYet(until) => {
                    let until = tokio::time::Instant::from_std(until);
                    if until > give_up {
                        return refused(Refusal::Busy);
                    }
                    tokio::time::sleep_until(until).await;
                }
            }
        }
        // The session history says who typed into it, from which terminal,
        // never what: counted per caller, terminal and minute.
        let from = conn.caller.terminal().and_then(|c| self.terminal_by_id(c));
        let by = from.as_ref().and_then(|f| f.starter_person()).unwrap_or_else(|| conn.told());
        let typed = proto::Happened::TypedInto {
            terminal: t.id(),
            address: t.address(),
            by,
            from: from.as_ref().map(|f| f.id()),
            from_address: from.as_ref().map(|f| f.address()),
            times: 1,
            last: 0,
        };
        self.history.record(t.session(), &t.session_name(), typed);
        Ok(ServerMsg::Done { id })
    }

    /// `Read`: the terminal's screen as text, `history` lines before
    /// it, for anyone who may watch it.
    pub(crate) async fn read_text(&self, conn: &Conn, id: u64, address: &str, history: u32) -> Result<ServerMsg> {
        let Ok(t) = self.terminal_at(conn, address) else {
            return Ok(ServerMsg::Refused { id, refusal: Refusal::NotFound });
        };
        conn.role_in(&t)?;
        let lines = usize::try_from(history.min(proto::MAX_HISTORY_LINES)).unwrap_or(0);
        Ok(ServerMsg::Text { id, text: t.text(lines, conn.person()).await? })
    }

    /// `Caller`: the terminal `conn` was made from, if one of this
    /// daemon's.
    pub(crate) fn caller_reply(&self, conn: &Conn, id: u64) -> ServerMsg {
        let caller = conn
            .caller
            .terminal()
            .and_then(|c| self.terminal_by_id(c))
            .filter(|t| t.is_running())
            .map(|t| Placed { id: t.id(), address: t.address() });
        ServerMsg::Caller { id, caller }
    }

    /// `parent`'s program ended (exited, was ended, or was lost): each of
    /// its running helpers not started to outlive it is ended as `Kill`
    /// ends one, listed as ended by whoever ended the parent if it exited
    /// (unless someone ended the helper first; a lost parent names
    /// nobody), and theirs follow as they end.
    pub(crate) fn end_helpers_of(&self, parent: &Terminal) {
        let helpers: Vec<Arc<Terminal>> = {
            let sessions = self.sessions.lock().unwrap();
            let Some(s) = sessions.get(parent.session()) else { return };
            s.terminals()
                .iter()
                .filter(|t| t.parent() == Some((parent.id(), false)) && t.is_running())
                .cloned()
                .collect()
        };
        // Ended by whoever ended the parent, unless someone ended it first.
        let by = parent.exit_ended_by();
        for h in helpers {
            if let Err(e) = self.end_as(&h, by.as_ref()) {
                let e = e.words();
                log!(self.config.log, "yori: helper {} of {} couldn't be ended: {e:#}", h.address(), parent.address());
            }
        }
    }

    /// Once a daemon has taken its terminals back: a helper whose parent
    /// ended while no daemon ran (or isn't listed any more) is ended now,
    /// unless it outlives it (the link across a restart), or its parent may
    /// still run: a kept one its session holds while its holder hasn't
    /// answered yet, or a later release's terminal the sessions file keeps
    /// whole, which this release never runs or lists. A helper's parent is
    /// known from the sessions file alone: while it couldn't be read, no
    /// terminal comes back with one, and none is ended here.
    pub(crate) fn end_orphaned_helpers(&self) {
        let (all, held) = {
            let sessions = self.sessions.lock().unwrap();
            (sessions.terminals(), sessions.held().into_iter().map(|(.., entry)| entry.id).collect::<Vec<u64>>())
        };
        let kept_whole = self.state_files.sessions.kept.lock().unwrap().terminals_kept_whole().clone();
        let running = |id: u64| all.iter().any(|t| t.id() == id && t.is_running());
        let may_run = |id: u64| held.contains(&id) || kept_whole.contains(&id) || running(id);
        // Ended by whoever ended the parent, as its sessions entry says.
        let ended_by = |id: u64| all.iter().find(|t| t.id() == id).and_then(|t| t.exit_ended_by());
        for h in &all {
            if let Some((parent, false)) = h.parent()
                && h.is_running()
                && !may_run(parent)
                && let Err(e) = self.end_as(h, ended_by(parent).as_ref())
            {
                let e = e.words();
                log!(self.config.log, "yori: helper {} of a terminal that ended couldn't be ended: {e:#}", h.address());
            }
        }
    }

    /// The exited helpers of `parent`, which `by` just removed, and theirs:
    /// removed with it, each in the session history as `by`'s
    /// removal. Returns how many.
    pub(crate) async fn remove_helpers_of(&self, parent: u64, session: u64, by: proto::Person) -> usize {
        let mut gone = 0;
        let mut parents = vec![parent];
        while let Some(p) = parents.pop() {
            let helpers: Vec<Arc<Terminal>> = {
                let sessions = self.sessions.lock().unwrap();
                let Some(s) = sessions.get(session) else { return gone };
                s.terminals()
                    .iter()
                    .filter(|t| t.parent().map(|x| x.0) == Some(p) && !t.is_running())
                    .cloned()
                    .collect()
            };
            for h in helpers {
                let id = h.id();
                let patch = move |file: &mut state::SessionsFile| {
                    for s in file.sessions.iter_mut().filter(|s| s.id == session) {
                        s.terminals.retain(|e| e.id != id);
                    }
                    file.sessions.retain(|s| s.id != session || !s.terminals.is_empty());
                };
                let me = self.me.clone();
                let removed = h.clone();
                let by = by.clone();
                let done = self.persist(patch, move || {
                    if let Some(d) = me.upgrade() {
                        // Recorded before it goes, as `Remove` records one.
                        let what = proto::Happened::TerminalRemoved {
                            terminal: removed.id(),
                            address: removed.address(),
                            by: Some(by.clone()),
                        };
                        d.history.record(removed.session(), &removed.session_name(), what);
                        d.sessions.lock().unwrap().remove_by(&removed, by);
                    }
                    Ok(())
                });
                if done.await.is_ok() {
                    self.forget_screen(id);
                    self.forget_put_folder(id);
                    parents.push(id);
                    gone += 1;
                }
            }
        }
        gone
    }
}
