//! The daemon's end of one holder connection: starting terminals in the
//! holder, sending them input and sizes, and passing their output to
//! the daemon's terminals. Bytes from the holder are untrusted: frames are bounded
//! by the holder protocol, and anything the daemon doesn't expect is
//! ignored or ends the link.

mod agent_handover;
mod connect;
mod dispatch;
mod greet_legacy;
mod greet_one;
mod input;
mod programs;
mod speaks;

use crate::TaskGuard;
use crate::terminal::Terminal;
pub use connect::{Approach, Handshake, Introduced, Spoken, Unspoken};
pub use input::InputTaken;
use input::{Holding, Waiting, tell_let_go};
pub use programs::Answer;
pub use speaks::Speaks;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use yori_proto::holder::{self as hp, Hello, ToHolder};
use yori_proto::{HolderInfo, Stream};

/// What a holder says of one of its execs, for the daemon's task running it.
#[derive(Debug)]
pub enum ExecEvent {
    Output(Stream, bytes::Bytes),
    /// It ended (its exit code, the signal that ended it, and whether each
    /// output was cut), and so did everything it started.
    Ended {
        code: Option<u32>,
        signal: Option<u32>,
        stdout_cut: bool,
        stderr_cut: bool,
    },
}

/// Where an exec's output goes, and how much of each stream has gone.
struct ExecRoute {
    tx: mpsc::UnboundedSender<ExecEvent>,
    /// Bytes passed on so far, stdout and stderr: never more than
    /// [`MAX_EXEC_OUTPUT`] of either, whatever the holder sends.
    sent: [usize; 2],
    cut: [bool; 2],
}

/// How long a holder may take to answer hello: 5 s
/// (`holder_hello_wait` in [`yori_proto::timers`]). A holder that is there
/// answers at once; one that accepts and never answers (stopped or stuck)
/// costs each try this long.
pub fn hello_wait() -> Duration {
    yori_proto::timers::get().holder_hello_wait
}

/// The most input that may wait for one terminal's program: sent toward
/// its holder and not yet written to its PTY (a big or repeated paste into
/// a program that reads slowly, or not at all). Every `Input` a frame can
/// carry fits when nothing waits. Past it, input is refused
/// ([`InputTaken::Refused`]). Holders say what they wrote (`Wrote`); one of
/// legacy before revision 6 doesn't, and isn't bounded, for as long as it
/// runs.
pub const MAX_WAITING_INPUT: u64 = 16 << 20;

/// The most input that may wait for all the programs of one holder
/// together, so several terminals each near [`MAX_WAITING_INPUT`] can't
/// add up: four terminals' worth. One holder serves every terminal of a
/// build, every session's, so this bound never refuses a terminal with
/// less than [`INPUT_FLOOR`] waiting: a member flooding their own
/// terminals can't stop anyone typing into another (the worst case is this
/// plus the floor for each terminal).
pub const MAX_HOLDER_INPUT: u64 = 4 * MAX_WAITING_INPUT;

/// What a terminal may always have waiting, whatever its holder's other
/// programs have: one piece (typing, a small paste).
pub const INPUT_FLOOR: u64 = hp::MAX_INPUT as u64;

/// The most keys held for one terminal while the daemon reaches its
/// holder again (the connection to it broke, or a restart in place
/// failed), to send once it is reached: 64 KiB, as much as a client
/// passes on while a machine isn't answering. Past it, input is refused
/// and the terminal's latch closes until they are sent ([`Link::input`]).
pub const MAX_HELD_INPUT: u64 = 64 << 10;

/// Terminals whose latch was let go, with the connections to tell.
type LetGo = Vec<(Arc<Terminal>, Vec<u64>)>;

/// A program its holder started: what the holder says of it, and the
/// folder it started in (`None` from a holder of legacy before revision 9,
/// and for an exec).
#[derive(Debug)]
pub struct Begun {
    pub started: hp::Started,
    pub folder: Option<String>,
}

/// A connected holder.
pub struct Link {
    /// What the holder said about itself.
    pub hello: Hello,
    /// The holder protocol both speak: major 1, or legacy at the lower of
    /// the two revisions, whose later messages are sent only when it
    /// allows (`Nudge`: 2, `Release`: 4). Each of its terminals' records
    /// keeps its major, so a daemon knows how to reach the holder before
    /// saying anything.
    pub speaks: Speaks,
    /// Where the holder listens (not for in-memory holders): checked when
    /// the connection ends, to tell a holder that died from one that
    /// stopped answering.
    pub socket: Option<PathBuf>,
    out: mpsc::UnboundedSender<ToHolder>,
    inner: Mutex<Inner>,
    /// The folder each terminal it had when connected started in, as it
    /// said with its terminal list, checked as a `Folder` is.
    started_folders: BTreeMap<u64, String>,
    writer: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// The reader, stopped when the link is dropped.
    tasks: Mutex<Vec<TaskGuard>>,
    /// When the connection was made.
    born: Instant,
    /// How long to wait before reaching the holder again if this
    /// connection breaks soon after it was made (see [`Link::backoff`]).
    backoff: Mutex<Duration>,
    /// The holder's limits, as it last said (`None` before it said them, or
    /// from a holder of legacy before revision 3).
    limits: Mutex<Option<hp::Limits>>,
    /// Tests only ([`Config::watch_delay`](crate::Config)): how long each
    /// `Watch` waits before it is sent.
    watch_delay: Mutex<Duration>,
}

#[derive(Default)]
struct Inner {
    terminals: BTreeMap<u64, Arc<Terminal>>,
    pending: BTreeMap<u64, programs::PendingStart>,
    checked_pastes: BTreeMap<u64, agent_handover::PendingPaste>,
    /// Terminals whose program started but which the daemon doesn't watch
    /// yet (between `Started` and [`Link::watch`]): still starting, so the
    /// holder isn't idle.
    starting: std::collections::BTreeSet<u64>,
    /// Execs running in it, by id.
    execs: BTreeMap<u64, ExecRoute>,
    /// Each terminal's input waiting to be written (from a holder of
    /// legacy, revision 6 or later), by id.
    input: BTreeMap<u64, Waiting>,
    /// Keys typed into its terminals since this connection was cut, by id,
    /// until the daemon reaches the holder again and sends them, or drops them.
    held: BTreeMap<u64, Holding>,
    /// `None` once ids are used up (only if a holder reported one at the top).
    next_id: Option<u64>,
    /// No new terminal starts here: it drained, or it is gone.
    closed: bool,
    /// The connection ended.
    gone: bool,
    /// The daemon let go on purpose (handing over): the end isn't a loss.
    released: bool,
}

impl Inner {
    /// Nothing runs here, or is starting: no terminal shown, being started
    /// or started but not yet watched, and no exec.
    fn idle(&self) -> bool {
        self.terminals.is_empty() && self.pending.is_empty() && self.starting.is_empty() && self.execs.is_empty()
    }

    /// Nothing sent here reaches the holder any more.
    fn cut(&self) -> bool {
        self.gone || self.released
    }
}

impl Link {
    /// Exec `id` won't be run after all (its start failed): its route goes.
    pub fn drop_exec(&self, id: u64) {
        let mut inner = self.inner.lock().unwrap();
        inner.pending.remove(&id);
        inner.execs.remove(&id);
    }

    /// The daemon let go of this holder on purpose (handing over to the next
    /// daemon), which ends the execs it ran.
    pub fn was_released(&self) -> bool {
        self.inner.lock().unwrap().released
    }

    /// The folder terminal `id`'s program started in, as the holder said
    /// with its terminal list when connected (`None` from a holder of
    /// legacy before revision 9, and for a terminal started since: its
    /// start said it).
    pub fn started_folder(&self, id: u64) -> Option<String> {
        self.started_folders.get(&id).cloned()
    }

    /// The holder's limits, as it last said (`None` from a holder of legacy
    /// before revision 3).
    pub fn limits(&self) -> Option<hp::Limits> {
        self.limits.lock().unwrap().clone()
    }

    /// The build of the daemon version this holder belongs to.
    pub fn build(&self) -> &str {
        &self.hello.build
    }

    /// Its socket's file name in `YORI_HOME/holders/`, as its terminals'
    /// records keep it (`None` for an in-memory holder).
    pub fn socket_name(&self) -> Option<PathBuf> {
        self.socket.as_ref().and_then(|p| p.file_name()).map(PathBuf::from)
    }

    /// What `Status` says of this holder, answering: its build, release,
    /// pid and terminals, and the holder protocol in legacy's terms (a
    /// holder of major 1 speaks all of generation 1's revision 9).
    pub fn holder_info(&self) -> HolderInfo {
        HolderInfo {
            build: self.build().into(),
            version: self.hello.release.clone(),
            generation: yori_proto::legacy::holder::GENERATION,
            revision: self.speaks.revision(),
            pid: Some(self.hello.pid),
            terminals: u32::try_from(self.terminal_count()).unwrap_or(u32::MAX),
            current: false,
            problem: None,
        }
    }

    /// Its terminal `id`, if this daemon shows it.
    pub fn terminal(&self, id: u64) -> Option<Arc<Terminal>> {
        self.inner.lock().unwrap().terminals.get(&id).cloned()
    }

    /// Its terminals this daemon shows.
    pub fn terminals(&self) -> Vec<Arc<Terminal>> {
        self.inner.lock().unwrap().terminals.values().cloned().collect()
    }

    /// Its terminals this daemon shows, and those being started.
    pub fn terminal_count(&self) -> usize {
        let inner = self.inner.lock().unwrap();
        inner.terminals.len() + inner.pending.len() + inner.starting.len()
    }

    /// New terminals may start here.
    pub fn is_open(&self) -> bool {
        !self.inner.lock().unwrap().closed
    }

    /// Send the holder a message (in order with every other).
    pub fn send(&self, msg: ToHolder) {
        // Unbounded, so this never waits and can be called under a terminal
        // lock. The writer task drains it as fast as the socket takes it.
        let _ = self.out.send(msg);
    }

    /// Send the holder `msg` only while this connection is the holder's:
    /// false, sending nothing, once it broke or the daemon let go of it
    /// (its terminals wait to be reached again through a new one, and
    /// anything sent here would go nowhere).
    pub fn send_while_connected(&self, msg: ToHolder) -> bool {
        let inner = self.inner.lock().unwrap();
        if inner.cut() {
            return false;
        }
        let _ = self.out.send(msg);
        true
    }

    /// This connection broke, or the daemon let go of it: nothing sent
    /// through it reaches the holder ([`Link::send_while_connected`]).
    pub fn is_cut(&self) -> bool {
        self.inner.lock().unwrap().cut()
    }

    /// Tell the holder its terminal `id` is done with. Returns true if that
    /// was its last: the holder exits, so nothing new may start in it.
    pub fn forget(&self, id: u64) -> bool {
        let mut inner = self.inner.lock().unwrap();
        inner.terminals.remove(&id);
        inner.input.remove(&id);
        // What it had waiting may have held another's latch closed.
        let tell = inner.let_go();
        let _ = self.out.send(ToHolder::Forget { id });
        // A holder with an exec still running (or a terminal starting) stays.
        if inner.idle() {
            inner.closed = true;
        }
        let closed = inner.closed;
        drop(inner);
        tell_let_go(tell);
        closed
    }

    /// Tell an empty holder of another daemon version to exit.
    pub fn retire(&self) {
        self.inner.lock().unwrap().closed = true;
        let _ = self.out.send(ToHolder::Retire);
    }

    /// The connection ended: take its terminals and waiting starts.
    /// Empty (nothing is lost) if the daemon had let go on purpose.
    pub fn gone(&self) -> Vec<Arc<Terminal>> {
        let mut inner = self.inner.lock().unwrap();
        inner.gone = true;
        inner.closed = true;
        // Each start's answer ends unsaid, never as a refusal: the holder
        // may have read its request and started it.
        inner.pending.clear();
        inner.checked_pastes.clear();
        // Its execs' tasks see their output end without an end: the holder
        // stopped (they end what the exec started themselves).
        inner.execs.clear();
        inner.starting.clear();
        let terminals = std::mem::take(&mut inner.terminals);
        if inner.released { Vec::new() } else { terminals.into_values().collect() }
    }

    /// A handover in place whose exec failed: the terminals of this link,
    /// let go of on purpose, to reach its holder again for. The link is done
    /// with. Each start's answer ends unsaid, as when the connection ends
    /// ([`Link::gone`]): the holder may have read its request and started it.
    pub fn taken_back(&self) -> Vec<Arc<Terminal>> {
        let mut inner = self.inner.lock().unwrap();
        inner.gone = true;
        inner.closed = true;
        inner.pending.clear();
        inner.checked_pastes.clear();
        inner.execs.clear();
        inner.starting.clear();
        std::mem::take(&mut inner.terminals).into_values().collect()
    }

    /// Close this end for writing, so the holder sees the connection end
    /// and is free for the next one (used when the connection broke). Safe
    /// to call from the reader task itself: it isn't stopped.
    pub fn close_writer(&self) {
        if let Some(writer) = self.writer.lock().unwrap().take() {
            writer.abort();
        }
    }

    /// How long this connection has lasted.
    pub fn age(&self) -> Duration {
        self.born.elapsed()
    }

    /// The wait before reaching the holder again if this connection breaks
    /// soon after it was made: the reconnecting goes on backing off, so a
    /// holder that keeps hanging up isn't reconnected to in a tight loop.
    pub fn backoff(&self) -> Duration {
        *self.backoff.lock().unwrap()
    }

    pub fn set_backoff(&self, wait: Duration) {
        *self.backoff.lock().unwrap() = wait;
    }

    /// Let go of the holder on purpose (handing over): close the connection
    /// without ending anything. The holder keeps its terminals.
    pub fn release(&self) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.released = true;
            inner.closed = true;
            // The holder ends their execs as the connection goes; their
            // tasks say why ([`Link::was_released`]).
            inner.execs.clear();
        }
        if let Some(writer) = self.writer.lock().unwrap().take() {
            writer.abort();
        }
        self.tasks.lock().unwrap().clear();
    }
}

/// A folder a holder said: only a full path within bounds is taken, a
/// holder's word being checked as any other's.
fn is_folder(folder: &str) -> bool {
    folder.starts_with('/') && folder.len() <= hp::MAX_FOLDER
}

/// The folders a holder said its terminals started in, of those that are one.
fn started_folders(held: &[hp::Held]) -> BTreeMap<u64, String> {
    held.iter().filter_map(|h| Some((h.id, h.started_in.clone().filter(|f| is_folder(f))?))).collect()
}

#[cfg(test)]
mod tests;
