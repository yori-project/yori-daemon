//! What it is: its id, session, number, name, address, command, starter,
//! holder, keep flag and parent, and what the sessions file keeps of it.

use super::event::Ending;
use super::people::StartedBy;
use super::{Saver, Terminal};
use crate::grant::RecordedStarter;
use crate::holder::sweep::TokenHash;
use crate::link::Link;
use crate::state::{ExitedEntry, TerminalEntry, capped};
use anyhow::{Result, bail};
use std::sync::Arc;

impl Terminal {
    /// The daemon writes the sessions file again through `saver` when what
    /// it keeps of this terminal changes on its own.
    pub fn set_saver(&self, saver: Saver) {
        *self.saver.lock().unwrap() = Some(saver);
    }

    /// Whether it is kept.
    pub fn keep(&self) -> bool {
        self.state.lock().unwrap().keep
    }

    /// Mark it kept, or not. Refused once its program has ended: an exited
    /// terminal never comes back.
    pub fn set_keep(&self, keep: bool) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.ended.is_some() {
            bail!("{} has ended, so it can't be kept: an exited terminal never comes back", self.address());
        }
        if state.keep != keep {
            state.keep = keep;
            self.publish(&state);
        }
        Ok(())
    }

    /// How its program ended, if it has.
    pub fn ending(&self) -> Option<Ending> {
        self.state.lock().unwrap().ended
    }

    /// Its program is running (or may be: unreachable): it hasn't ended,
    /// nor is its holder sending how it ended while no daemon ran.
    pub fn is_running(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.ended.is_none() && !state.exiting
    }

    /// Its program ended while no daemon ran: its exit follows its last
    /// output.
    pub fn exits_soon(&self) {
        self.state.lock().unwrap().exiting = true;
    }

    /// When it exited among the machine's exited terminals, if its session
    /// has it as exited.
    pub fn exit_order(&self) -> Option<u64> {
        self.state.lock().unwrap().exit_order
    }

    /// Its session has it as exited, the `order`th to exit.
    pub fn set_exit_order(&self, order: u64) {
        self.state.lock().unwrap().exit_order = Some(order);
    }

    /// Its folder, as its listing says: where its program last said it
    /// works.
    pub fn folder(&self) -> Option<String> {
        self.state.lock().unwrap().folder.clone()
    }

    /// What the sessions file keeps of it: its place, command, keep flag
    /// and last known folder, and, once it has exited, how it ended
    /// (its last screen is in a file of its own: [`Terminal::last_screen`]).
    pub fn entry(&self) -> TerminalEntry {
        let state = self.state.lock().unwrap();
        let ended = match state.ended {
            Some(Ending::Exited(code)) => {
                let (cols, rows) = state.screen.size();
                let approximate = state.approximate.is_some();
                let order = state.exit_order.unwrap_or(0);
                let ended_by = state.end_sent.as_ref().map(|e| e.by().ender.clone());
                Some(ExitedEntry { code, order, cols, rows, approximate, ended_by })
            }
            _ => None,
        };
        TerminalEntry {
            id: self.id,
            number: self.number,
            name: self.name.clone(),
            command: capped(&self.command),
            keep: state.keep,
            folder: state.folder.as_deref().map(capped),
            ended,
            pending: false,
            started_by: self.started_by(),
            token_hash: state.token_hash,
            started_name: self.starter.lock().unwrap().as_ref().map(|s| s.name.clone()),
            parent: state.parent,
            outlive: state.outlive,
            conversation: state.running_conversation(),
            mic_ready: state.mic_ready,
        }
    }

    /// It is a helper of terminal `parent`, ending with that
    /// one's program unless `outlive`. Set before it is listed.
    pub fn set_parent(&self, parent: Option<u64>, outlive: bool) {
        let mut state = self.state.lock().unwrap();
        (state.parent, state.outlive) = (parent, outlive);
    }

    /// Its program runs the agent's `conversation`. Set
    /// before it is listed.
    pub fn set_conversation(&self, conversation: Option<yori_proto::Conversation>) {
        self.state.lock().unwrap().conversation = conversation;
    }

    /// Whether this terminal was spawned with Yori's virtual microphone environment.
    pub fn mic_ready(&self) -> bool {
        self.state.lock().unwrap().mic_ready
    }

    /// Record whether this terminal was spawned with Yori's virtual microphone environment.
    pub fn set_mic_ready(&self, ready: bool) {
        self.state.lock().unwrap().mic_ready = ready;
    }

    /// The agent's conversation its program runs, while it runs: a
    /// conversation ends with its program.
    pub fn conversation(&self) -> Option<yori_proto::Conversation> {
        let state = self.state.lock().unwrap();
        state.running_conversation()
    }

    /// The terminal it is a helper of, if it is one, and whether it
    /// outlives it.
    pub fn parent(&self) -> Option<(u64, bool)> {
        let state = self.state.lock().unwrap();
        state.parent.map(|p| (p, state.outlive))
    }

    /// Its listing's agent status now, as subscribers have it (`Read` says it).
    pub fn listed_agent(&self) -> Option<yori_proto::AgentInfo> {
        self.state.lock().unwrap().listed_agent.clone()
    }

    /// Its opaque id, unique on this machine; it never changes.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The session it belongs to.
    pub fn session(&self) -> u64 {
        self.seat.lock().unwrap().session
    }

    /// Its session's name, set once.
    pub fn session_name(&self) -> String {
        self.seat.lock().unwrap().name.clone()
    }

    /// Its number in its session.
    pub fn number(&self) -> u32 {
        self.number
    }

    /// The name it was given when it started, if any.
    pub fn name(&self) -> Option<String> {
        self.name.clone()
    }

    /// Who started it, as the daemon knows it.
    pub fn started_by(&self) -> RecordedStarter {
        *self.started_by.lock().unwrap()
    }

    /// Who started it is `by` from now on: its holder said the token its
    /// program carries, which tells it.
    pub fn set_started_by(&self, by: RecordedStarter) {
        *self.started_by.lock().unwrap() = by;
    }

    pub(crate) fn token_hash(&self) -> Option<TokenHash> {
        self.state.lock().unwrap().token_hash
    }

    /// Its program carries the token whose hash is `hash`, if known: the
    /// sessions file keeps it with its entry.
    pub fn set_token_hash(&self, hash: Option<TokenHash>) {
        self.state.lock().unwrap().token_hash = hash;
    }

    /// Its starter as the session history names them: by
    /// the name they are listed by, their key's fingerprint, and `you` for
    /// the machine's owners (as a connection of theirs is told it).
    pub fn starter_person(&self) -> Option<yori_proto::Person> {
        self.starter.lock().unwrap().as_ref().map(StartedBy::as_logged)
    }

    /// The name its starter is listed by, if it is known.
    pub fn starter_name(&self) -> Option<String> {
        self.starter.lock().unwrap().as_ref().map(|s| s.name.clone())
    }

    /// Who started it is listed as `who`: its listing says
    /// so, if that changes it.
    pub fn show_starter(&self, who: Option<StartedBy>) {
        let state = self.state.lock().unwrap();
        let mut starter = self.starter.lock().unwrap();
        if *starter != who {
            *starter = who;
            drop(starter);
            self.publish(&state);
        }
    }

    /// Its program leads Unix session `pid`: the foreground
    /// of that session says which program wrote a report.
    pub fn knows_program(&self, pid: u32) {
        self.state.lock().unwrap().program_pid = Some(pid);
    }

    pub(crate) fn program_session(&self) -> Option<u32> {
        self.state.lock().unwrap().program_pid
    }

    /// It was lost while kept: listed `lost (kept)` until it
    /// comes back at the next start, is removed, or is no longer kept.
    pub fn is_lost_kept(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.ended == Some(Ending::Lost) && state.keep
    }

    /// How people address it: `pair/build`, or `pair/2` with no name.
    /// Unique on this daemon, and it never changes.
    pub fn address(&self) -> String {
        match &self.name {
            Some(name) => format!("{}/{name}", self.session_name()),
            None => self.numbered(),
        }
    }

    /// Its address by number, `pair/2`.
    pub fn numbered(&self) -> String {
        format!("{}/{}", self.session_name(), self.number)
    }

    /// The command it runs, as listings show it.
    pub fn command(&self) -> &str {
        &self.command
    }

    /// The holder it runs in.
    pub fn link(&self) -> Arc<Link> {
        self.link.lock().unwrap().clone()
    }

    /// Its id in its holder.
    pub fn holder_id(&self) -> u64 {
        self.holder_id
    }

    /// The output offset its screen reflects: where a new connection to its
    /// holder resumes.
    pub fn applied(&self) -> u64 {
        self.state.lock().unwrap().applied
    }

    /// From now on the program is spoken to through `link` (its program
    /// exited, and its holder let it go: [`Link::ended`]).
    pub fn relink(&self, link: Arc<Link>) {
        *self.link.lock().unwrap() = link;
    }

    /// Connection `id` drives it now: it is of the person who drives it (D26).
    pub fn is_driven_by(&self, id: u64) -> bool {
        self.state.lock().unwrap().drives(id)
    }

    /// Its holder isn't answering (see [`Terminal::unreachable`]).
    pub fn is_unreachable(&self) -> bool {
        self.state.lock().unwrap().unreachable
    }

    /// Its size now.
    pub fn size(&self) -> (u16, u16) {
        self.state.lock().unwrap().screen.size()
    }
}
