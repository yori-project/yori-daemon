//! The holder protocol: between a daemon and one of its holders.
//!
//! A holder is the process that owns the PTYs of every terminal started
//! while one daemon version was current, so programs keep running while
//! daemons restart. It relays bytes and nothing else:
//! program output out, input and sizes in. Screens, members and control
//! stay in the daemon.
//!
//! Framing is the client protocol's (a big-endian `u32` length, then a
//! postcard message) with a smaller limit, [`MAX_FRAME`]. Each side first
//! sends a [`Hello`], whose shape never changes in any generation; after
//! it, both sides speak [`ToHolder`] and [`FromHolder`] at the lower of the
//! two revisions.
//!
//! **Generations.** Versions of this protocol are grouped into generations.
//! Within a generation a newer revision only *adds* (new variants at the
//! end; nothing is removed or changed), so a newer daemon always speaks to
//! that generation's older holders while they drain, sending them only the
//! variants their revision knows. A daemon never speaks to a holder of
//! another generation: it reports it and leaves it running.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{FramedRead, FramedWrite};

/// This build's holder protocol generation.
pub const GENERATION: u32 = 1;

/// This build's revision within [`GENERATION`]. Revision 2 added
/// [`ToHolder::Nudge`], revision 3 [`FromHolder::Limits`], revision 4
/// [`ToHolder::Release`], revision 5 execs ([`ToHolder::Exec`]), revision 6
/// [`FromHolder::Wrote`] (the daemon bounds the input waiting for each
/// terminal), revision 7 [`FromHolder::Program`] (each terminal's foreground
/// program), revision 8 [`FromHolder::Folder`] (its foreground process's
/// folder), revision 9 [`FromHolder::StartedIn`] and
/// [`FromHolder::StartedFolders`] (the folder a terminal's program started in,
/// with its start and with the terminal list).
pub const REVISION: u32 = 9;

/// The longest folder [`FromHolder::Folder`] carries, in bytes: a path's
/// (Linux's `PATH_MAX`). A longer one is never told.
pub const MAX_FOLDER: usize = 4096;

/// The largest frame either side accepts. Bytes from the other side are
/// untrusted: anything larger ends the connection.
pub const MAX_FRAME: usize = 1 << 20;

/// The most output one [`FromHolder::Output`] carries.
pub const MAX_OUTPUT: usize = 64 << 10;

/// The most bytes one [`ToHolder::Input`] carries, well inside
/// [`MAX_FRAME`]: the daemon splits a client's bigger input (a paste, an
/// exec's stdin) into frames of this size, in order.
pub const MAX_INPUT: usize = 64 << 10;

/// The first frame each way. Its fields never change, in any generation,
/// so any two builds can always tell whether they speak the same protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub generation: u32,
    pub revision: u32,
    /// The sender's release version, `0.1.0`.
    pub version: String,
    /// The build the holder belongs to (from the daemon: its own build).
    pub build: String,
    pub pid: u32,
    /// Tells apart holders of the same build: a random number each holder
    /// picks when it starts. Saved screens are matched by it and the
    /// terminal id. 0 from a daemon.
    pub instance: u64,
}

impl Hello {
    /// This build's hello, from a daemon (instance 0).
    pub fn new(version: &str, build: &str) -> Hello {
        Hello {
            generation: GENERATION,
            revision: REVISION,
            version: version.into(),
            build: build.into(),
            pid: std::process::id(),
            instance: 0,
        }
    }
}

/// Daemon → holder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToHolder {
    /// Start a program in a new PTY. `id` is chosen by the daemon, unique
    /// within this holder. Reply `Spawned` (`Started` to a daemon of
    /// revision 3 or later) or `SpawnFailed`. `argv: None`
    /// runs the user's shell. `name` and `command` are kept only so a
    /// daemon adopting this holder later can list the terminal.
    Spawn {
        id: u64,
        name: String,
        command: String,
        argv: Option<Vec<String>>,
        cwd: Option<String>,
        env: Vec<(String, String)>,
        cols: u16,
        rows: u16,
    },
    /// Bytes for the program.
    Input { id: u64, bytes: Vec<u8> },
    /// Resize the PTY.
    Resize { id: u64, cols: u16, rows: u16 },
    /// End the program (hangup).
    Kill { id: u64 },
    /// Send this terminal's output from byte offset `from` on (or from the
    /// oldest byte still kept, if that's later), then live, then `Exited`
    /// once the program has ended and every byte was sent.
    Watch { id: u64, from: u64 },
    /// The daemon knows the program ended: drop the terminal. A holder
    /// exits once this leaves it with no terminals.
    Forget { id: u64 },
    /// This holder no longer belongs to the current daemon version: exit
    /// now if it has no terminals (otherwise it exits after the last `Forget`).
    Retire,
    /// Revision 2. Make the program draw itself again: the holder resizes
    /// the PTY one row smaller and, a moment later, back to its size, by
    /// itself, so it is done even if the daemon goes away meanwhile.
    Nudge { id: u64 },
    /// Revision 4. This daemon won't watch terminal `id` (it can't show
    /// it): stop holding it back for this connection, so its program runs
    /// on at once instead of waiting out the hold cap. A `Watch` already
    /// sent for it is left as it is.
    Release { id: u64 },
    /// Revision 5. Run `argv` without a terminal, through
    /// the login shell of its environment (`$SHELL -l -c 'exec "$@"'`), in
    /// `cwd`, with `env` added, capped and ended as a terminal's program is
    /// (its own cgroup, or `RLIMIT_NPROC`; its token's sweep). `id` comes
    /// from the same numbers as the terminals'. Reply `Started` or
    /// `SpawnFailed`; then `ExecOutput` (at most
    /// [`crate::MAX_EXEC_OUTPUT`] of each stream) and `ExecEnded`. With
    /// `stdin`, its input comes as `Input` and ends with `EndInput`;
    /// without, it reads nothing. `Kill` ends it. It belongs to the
    /// connection that started it, and ends when that connection does.
    Exec { id: u64, argv: Vec<String>, cwd: Option<String>, env: Vec<(String, String)>, stdin: bool },
    /// Revision 5. An exec's input is all sent: close its stdin.
    EndInput { id: u64 },
}

/// Holder → daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FromHolder {
    /// Sent right after `Hello`: every terminal this holder has.
    Terminals(Vec<Held>),
    Spawned {
        id: u64,
        pid: u32,
    },
    SpawnFailed {
        id: u64,
        reason: String,
    },
    /// Output starting at byte offset `at` of everything the program wrote.
    /// `at` is later than asked for when older bytes were no longer kept.
    Output {
        id: u64,
        at: u64,
        bytes: Vec<u8>,
    },
    /// The program ended (`None`: no exit code, e.g. killed by a signal).
    Exited {
        id: u64,
        code: Option<u32>,
    },
    /// Sent right after `Hello`, instead of `Terminals`, when another
    /// daemon is connected and doesn't let go: a holder serves one daemon
    /// at a time. Then it hangs up.
    Busy,
    // Revision 3.
    /// How this holder caps its terminals' processes, and each terminal's
    /// cap: sent after `Terminals`, after every `Spawned`, and whenever a
    /// terminal hits its cap. Each one replaces the last.
    Limits(Limits),
    /// Revision 3, instead of `Spawned`: the program started, and what a
    /// daemon needs to end what it starts should the holder die.
    Started(Started),
    // Revision 5.
    /// Output of exec `id` (at most [`MAX_OUTPUT`]), from stderr if
    /// `stderr`, else stdout.
    ExecOutput {
        id: u64,
        stderr: bool,
        bytes: Vec<u8>,
    },
    /// Exec `id` ended, with its exit code or the signal that ended it,
    /// and so did everything it started (its cgroup and its token's
    /// sweep); all its output that wasn't cut was sent. `stdout_cut` and
    /// `stderr_cut`: it wrote more than [`crate::MAX_EXEC_OUTPUT`] there.
    ExecEnded {
        id: u64,
        code: Option<u32>,
        signal: Option<u32>,
        stdout_cut: bool,
        stderr_cut: bool,
    },
    // Revision 6.
    /// `bytes` more of terminal `id`'s input (its `Input`s, in order) have
    /// been written to its PTY since the last `Wrote` on this connection.
    /// Sent only to a daemon of revision 6 or later, which counts what it
    /// sent a terminal that hasn't been written yet, and bounds it.
    Wrote {
        id: u64,
        bytes: u64,
    },
    // Revision 7.
    /// Terminal `id`'s foreground program is now `program` (`None`: it
    /// can't be told). Sent only to a daemon of revision 7 or later that
    /// watches the terminal: once when the watch starts, if it is known,
    /// then whenever it changes. Names only, never arguments.
    Program {
        id: u64,
        program: Option<crate::Program>,
    },
    // Revision 8.
    /// Terminal `id`'s foreground process is now in `folder`, as the
    /// system says (`None`: it can't be told), a full path of at most
    /// [`MAX_FOLDER`] bytes. Sent only to a daemon of revision 8 or later
    /// that watches the terminal, read when its program is: once when the
    /// watch starts, then whenever it changes. The daemon lists it as the
    /// terminal's folder unless the program reported one itself (OSC 7).
    Folder {
        id: u64,
        folder: Option<String>,
    },
    // Revision 9.
    /// Instead of `Started`, to a daemon of revision 9 or later, answering
    /// a `Spawn`: the program started, and the folder it started in
    /// (`None`: not UTF-8, or over [`MAX_FOLDER`]): the `cwd` asked for if
    /// it is a folder, else the holder's home, else `/`. An exec's start
    /// is still `Started`.
    StartedIn {
        started: Started,
        folder: Option<String>,
    },
    /// Revision 9, sent only to a daemon of revision 9 or later, right
    /// after `Terminals`: the folder each of those terminals' programs
    /// started in, as `StartedIn` said it, so a daemon adopting a terminal
    /// whose start it never heard (a planned restart overtook it) knows
    /// it too. One entry per terminal listed, in the same order.
    StartedFolders(Vec<StartedFolder>),
}

/// The folder terminal `id`'s program started in (revision 9; `None`: not
/// UTF-8, or over [`MAX_FOLDER`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedFolder {
    pub id: u64,
    pub folder: Option<String>,
}

/// A program that started (revision 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub id: u64,
    pub pid: u32,
    /// When it started, as the OS counts it (it leads a session whose id
    /// is its pid; a later leader of that number is someone else).
    pub started: Option<u64>,
    /// Its own cgroup's directory under `/sys/fs/cgroup`, if it has one.
    pub cgroup: Option<String>,
}

/// How a holder caps the processes of its terminals (revision 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProcessCap {
    /// The terminal's program and everything it starts run in the
    /// terminal's own cgroup, at most `max` processes (Linux, with a systemd
    /// user manager that delegates the pids controller).
    Cgroup { max: u32 },
    /// `RLIMIT_NPROC` set on the program before it started: a fork fails
    /// once this *user* has `max` processes, all of them counted, not only
    /// the terminal's. No cgroup, and `why`.
    Rlimit { max: u64, why: String },
    /// No cap at all, and why.
    None { why: String },
}

/// One terminal's cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalLimits {
    pub id: u64,
    pub cap: ProcessCap,
    /// Starting a process in it failed because of its cap, at least once.
    pub hit: bool,
}

/// A holder's limits: how it caps new terminals, and each terminal's cap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limits {
    pub cap: ProcessCap,
    pub terminals: Vec<TerminalLimits>,
}

/// A terminal a holder has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub id: u64,
    pub name: String,
    pub command: String,
    pub pid: u32,
    pub cols: u16,
    pub rows: u16,
    /// The offset of the oldest output byte still kept.
    pub start: u64,
    /// The offset just after the newest output byte: everything it wrote.
    pub end: u64,
    /// `Some` once the program ended (with its exit code, if it had one).
    pub exited: Option<Option<u32>>,
}

pub type Reader<R> = FramedRead<R, tokio_util::codec::LengthDelimitedCodec>;
pub type Writer<W> = FramedWrite<W, tokio_util::codec::LengthDelimitedCodec>;

/// Read holder-protocol frames (at most [`MAX_FRAME`]) with [`crate::recv`].
pub fn reader<R: AsyncRead>(r: R) -> Reader<R> {
    FramedRead::new(r, crate::framing::codec(MAX_FRAME))
}

/// Write holder-protocol frames with [`crate::send`].
pub fn writer<W: AsyncWrite>(w: W) -> Writer<W> {
    FramedWrite::new(w, crate::framing::codec(MAX_FRAME))
}

#[cfg(test)]
mod tests;
