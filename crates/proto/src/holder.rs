//! The holder protocol: between a daemon and one of its holders.
//!
//! A holder is the process that owns the PTYs of every terminal started
//! while one daemon build was current, so programs keep running while
//! daemons restart. It relays bytes and nothing else:
//! program output out, input and sizes in. Screens, members and control
//! stay in the daemon.
//!
//! These are Yori's own types, and major 1 is how they are said: the
//! daemon writes the preamble ([`crate::settle`]) on connecting, the
//! holder answers it, and then each frame (a big-endian `u32` length, at
//! most [`MAX_FRAME`]) is one Protocol Buffers envelope (`yori.holder.m1`,
//! in `proto/`), [`Hello`] first each way, turned into these types where
//! it arrives and checked there ([`m1`]). A holder speaks major 1 alone;
//! the daemon also speaks legacy's revisions 1 to 9 to the holders of
//! 0.1.1 and older still running, through [`crate::legacy::holder`].

pub mod checked;
pub mod m1;
pub mod settling;

use crate::major::{Major, Majors};

pub use m1::Received;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_util::codec::{FramedRead, FramedWrite};

/// The longest folder [`FromHolder::Folder`] carries, in bytes: a path's
/// (Linux's `PATH_MAX`). A longer one is never told.
pub const MAX_FOLDER: usize = 4096;

/// The holder protocol's majors after legacy this build speaks: those its
/// holders speak, and those its daemon offers a holder that writes its
/// major. The one place they are said: its daemon also speaks legacy, to
/// the holders of 0.1.1 and older, which say no major.
pub const SPOKEN: Majors = Majors { lowest: Major::One.number(), highest: Major::One.number() };

/// The most of a terminal's command a holder keeps and says in [`Held`],
/// in bytes. With its folder within [`MAX_FOLDER`], it bounds what each
/// terminal adds to a holder's list of them, which is one frame.
pub const MAX_COMMAND: usize = 1024;

/// A terminal's command as a holder keeps it: cut to [`MAX_COMMAND`]
/// bytes, at a character's edge.
pub fn kept_command(mut command: String) -> String {
    command.truncate(command.floor_char_boundary(MAX_COMMAND));
    command
}

/// The largest frame either side accepts. Bytes from the other side are
/// untrusted: anything larger ends the connection.
pub const MAX_FRAME: usize = 1 << 20;

/// The most bytes of frames a daemon gathers into a holder's list of
/// terminals ([`FromHolder::Terminals`]): past it the holder is refused,
/// so no holder makes it hold more. Some 3000 terminals at the most each
/// may say.
pub const MAX_LIST: usize = 16 << 20;

/// The most output one [`FromHolder::Output`] carries.
pub const MAX_OUTPUT: usize = 64 << 10;

/// The most bytes one [`ToHolder::Input`] carries, well inside
/// [`MAX_FRAME`]: the daemon splits a client's bigger input (a paste, an
/// exec's stdin) into frames of this size, in order.
pub const MAX_INPUT: usize = 64 << 10;

/// The first frame each way: who speaks. No version: what each side can
/// do is its capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    /// The sender's release, `0.1.2`.
    pub release: String,
    /// The build the holder belongs to (from the daemon: its own build).
    pub build: String,
    pub pid: u32,
    /// Tells apart holders of the same build: a random number each holder
    /// picks when it starts. Saved screens are matched by it and the
    /// terminal id. 0 from a daemon.
    pub instance: u64,
    pub capabilities: Vec<String>,
}

impl Hello {
    /// This build's hello, from a daemon (instance 0).
    pub fn new(release: &str, build: &str) -> Hello {
        Hello {
            release: release.into(),
            build: build.into(),
            pid: std::process::id(),
            instance: 0,
            capabilities: crate::capability::HOLDER_PROTOCOL.iter().map(|name| (*name).to_owned()).collect(),
        }
    }
}

/// Daemon → holder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToHolder {
    /// Start a program in a new PTY. `id` is chosen by the daemon, unique
    /// within this holder. Reply [`FromHolder::Started`] or `SpawnFailed`. `argv: None`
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
    /// Make the program draw itself again: the holder resizes
    /// the PTY one row smaller and, a moment later, back to its size, by
    /// itself, so it is done even if the daemon goes away meanwhile.
    Nudge { id: u64 },
    /// This daemon won't watch terminal `id` (it can't show
    /// it): stop holding it back for this connection, so its program runs
    /// on at once instead of waiting out the hold cap. A `Watch` already
    /// sent for it is left as it is.
    Release { id: u64 },
    /// Run `argv` without a terminal, through
    /// the login shell of its environment (`$SHELL -l -c 'exec "$@"'`), in
    /// `cwd`, with `env` added, capped and ended as a terminal's program is
    /// (its own cgroup, or `RLIMIT_NPROC`; its token's sweep). `id` comes
    /// from the same numbers as the terminals'. Reply [`FromHolder::Started`]
    /// or `SpawnFailed`; then `ExecOutput` (at most
    /// [`crate::MAX_EXEC_OUTPUT`] of each stream) and `ExecEnded`. With
    /// `stdin`, its input comes as `Input` and ends with `EndInput`;
    /// without, it reads nothing. `Kill` ends it. It belongs to the
    /// connection that started it, and ends when that connection does.
    Exec { id: u64, argv: Vec<String>, cwd: Option<String>, env: Vec<(String, String)>, stdin: bool },
    /// An exec's input is all sent: close its stdin.
    EndInput { id: u64 },
    /// Strict direct spawn, only to holders advertising checked-spawn.
    SpawnChecked { spawn: checked::Spawn, checks: Box<checked::CheckedSpawn> },
    /// One-shot checked input, not ordinary input credit.
    CheckedPaste(checked::CheckedPaste),
    /// Stop remaining bytes for this client request, even while the holder link stays open.
    CancelCheckedPaste { request: u64, caller: u64 },
}

/// Holder → daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FromHolder {
    /// Sent right after [`Hello`]: every terminal this holder has, in as
    /// many pieces as keep each frame within [`MAX_FRAME`] ([`m1::pieces`]),
    /// each but the last saying `more`. A daemon gathers them, at most
    /// [`MAX_LIST`] bytes of them, before it acts on any.
    Terminals {
        held: Vec<Held>,
        more: bool,
    },
    /// Sent right after [`Hello`], instead of `Terminals`, when another
    /// daemon is connected and doesn't let go: a holder serves one daemon
    /// at a time. Then it hangs up.
    Busy,
    /// A program started: a terminal's, answering a `Spawn`, with the
    /// folder it started in (`None`: not UTF-8, or over [`MAX_FOLDER`]):
    /// the `cwd` asked for if it is a folder, else the holder's home, else
    /// `/`; or an exec's, with no folder.
    Started {
        started: Started,
        folder: Option<String>,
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
    /// How this holder caps its terminals' processes, and each terminal's
    /// cap: sent after `Terminals`, after every terminal's start, and
    /// whenever a terminal hits its cap. Each one replaces the last.
    Limits(Limits),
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
    /// `bytes` more of terminal `id`'s input (its `Input`s, in order) have
    /// been written to its PTY since the last `Wrote` on this connection.
    /// The daemon counts what it sent a terminal that hasn't been written
    /// yet, and bounds it.
    Wrote {
        id: u64,
        bytes: u64,
    },
    /// Terminal `id`'s foreground program is now `program` (`None`: it
    /// can't be told), told to a daemon that watches the terminal: once
    /// when the watch starts, if it is known, then whenever it changes.
    /// Names only, never arguments.
    Program {
        id: u64,
        program: Option<crate::Program>,
    },
    /// Terminal `id`'s foreground process is now in `folder`, as the
    /// system says (`None`: it can't be told), a full path of at most
    /// [`MAX_FOLDER`] bytes, told to a daemon that watches the terminal,
    /// read when its program is: once when the watch starts, then whenever
    /// it changes. The daemon lists it as the terminal's folder unless the
    /// program reported one itself (OSC 7).
    Folder {
        id: u64,
        folder: Option<String>,
    },
    /// Terminal `id`'s PTY line-discipline input mode (`termios` `ICANON` and
    /// `ECHO`), told when the watch starts and whenever it changes.
    InputMode {
        id: u64,
        mode: crate::InputMode,
    },
    /// Completion of checked input, never an ordinary Wrote acknowledgement.
    CheckedPasted {
        request: u64,
        result: checked::PasteResult,
    },
}

/// A program that started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub id: u64,
    pub pid: u32,
    /// When it started, as the OS counts it (it leads a session whose id
    /// is its pid; a later leader of that number is someone else).
    pub started: Option<u64>,
    /// Its own cgroup's directory under `/sys/fs/cgroup`, if it has one.
    pub cgroup: Option<std::path::PathBuf>,
}

/// How a holder caps the processes of its terminals.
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalLimits {
    pub id: u64,
    pub cap: ProcessCap,
    /// Starting a process in it failed because of its cap, at least once.
    pub hit: bool,
}

/// A holder's limits: how it caps new terminals, and each terminal's cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    pub cap: ProcessCap,
    pub terminals: Vec<TerminalLimits>,
}

/// A terminal a holder has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub id: u64,
    pub name: String,
    /// At most [`MAX_COMMAND`] bytes ([`kept_command`]).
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
    /// The folder its program started in, as [`FromHolder::Started`] said
    /// it, so a daemon adopting a terminal whose start it never heard (a
    /// planned restart overtook it) knows it too. `None`: not UTF-8, over
    /// [`MAX_FOLDER`], or from a holder of legacy before revision 9.
    pub started_in: Option<String>,
    /// The token its program was started with, from the spawn's
    /// environment, so a daemon adopting it knows who its calls come from
    /// even when its own record of the start is lost. `None`: the spawn
    /// gave none, or a holder of legacy, which never says it.
    pub token: Option<String>,
}

pub type Reader<R> = FramedRead<R, tokio_util::codec::LengthDelimitedCodec>;
pub type Writer<W> = FramedWrite<W, tokio_util::codec::LengthDelimitedCodec>;

/// Read holder-protocol frames, at most [`MAX_FRAME`] each.
pub fn reader<R: AsyncRead>(r: R) -> Reader<R> {
    FramedRead::new(r, crate::framing::codec(MAX_FRAME))
}

/// Write holder-protocol frames.
pub fn writer<W: AsyncWrite>(w: W) -> Writer<W> {
    FramedWrite::new(w, crate::framing::codec(MAX_FRAME))
}

#[cfg(test)]
mod tests;
