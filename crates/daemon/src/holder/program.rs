//! Each terminal's foreground program: the leader of the
//! process group in its PTY's foreground (`tcgetpgrp` on the master), by
//! name only.
//!
//! **What is read.** The name the leader was started as (on Linux the
//! kernel's command name, which comes from the path it was executed by,
//! not its arguments: `vim`, not the `vim.basic` a link resolves to; on
//! macOS, whose command name is the file a link led to, the file name of
//! `argv[0]`'s first word, else the command name), and, when its
//! executable is an interpreter on [`INTERPRETERS`], the file name of the
//! script it runs: the first argument that isn't an option, if it names a
//! file (so `-c` and `-e` code, or an option's value, is never taken for
//! one). For a supported interactive agent the private recovery record can
//! also hold a validated conversation UUID. Other arguments can
//! hold secrets. The command name is cut at its first space: a program may
//! set it to a title with its arguments (npm does). Only a leader in the
//! terminal's own session is read (its program leads one; anything else in
//! the foreground is no process of the terminal's), and one that executed
//! something else while it was read is read again later ([`Image`]). With
//! it, the folder the leader is in, as the system says ([`folder_of`]):
//! the terminal's folder while its program reports none (OSC 7). The
//! reads that may wait on a file system ([`Slow`]) are bounded in time.
//!
//! **When.** Never on a timer while nothing happens. Output from the PTY
//! asks for a read ([`Prober::wake`]), and so does a terminal's start, a
//! second later ([`Prober::started`]: by then it runs its program, even
//! one that never prints); one prober thread per holder reads
//! each terminal at most once per [`PROGRAM_EVERY`], and once more that
//! long after the last read that output asked for, so a program that
//! starts or ends without printing (a shell's `sleep`, after its echo) is
//! still seen. An idle terminal is never read; a busy one costs one read a
//! second (a few small `/proc` reads, or `proc_pidinfo` calls on macOS),
//! however many terminals a holder has. A daemon is told only when what a
//! terminal runs changes.

mod interpreter;
pub(crate) mod kept_chat;
mod prober;
mod slow;
pub(crate) mod source;

use interpreter::{framework_name, framework_python, interpreter, script};
pub(super) use prober::Prober;
use slow::Slow;
use std::time::Duration;
use yori_proto::{Program, holder as hp};

/// The most often a terminal's foreground program is read.
pub const PROGRAM_EVERY: Duration = Duration::from_secs(1);

/// The interpreters whose script is told too. A versioned
/// executable (`python3.12`, `ruby3.3`) counts as its interpreter.
pub const INTERPRETERS: [&str; 5] = ["node", "python3", "bun", "deno", "ruby"];

/// The most arguments looked at for the script.
const MOST_LOOKED_AT: usize = 16;

/// A command name this long may have been cut short by the kernel
/// (Linux keeps 15 bytes, macOS's short one 16).
const MAYBE_CUT: usize = 15;

/// What a process is, to tell whether it executed something else while it
/// was being read, or since the last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    started: Option<u64>,
    comm: Option<Vec<u8>>,
    exe: Option<Vec<u8>>,
}

impl Image {
    fn of(pid: u32) -> Image {
        Image { started: os::started(pid), comm: os::command_name(pid), exe: os::executable(pid) }
    }

    fn fingerprint(&self) -> Option<[u8; 32]> {
        use sha2::{Digest as _, Sha256};
        let mut hash = Sha256::new();
        hash.update(self.exe.as_ref()?);
        hash.update([0]);
        hash.update(self.comm.as_ref()?);
        Some(hash.finalize().into())
    }
}

/// A program as read, with the process it was read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub image: Image,
    pub program: Program,
}

/// The foreground program of a terminal whose program is `session` (it
/// leads a session of its own), if group `group`'s leader is in it. `None`
/// too if the leader executed something else (or was replaced) while it
/// was read, so two programs' names are never paired. When a slow read
/// was skipped ([`Slow`]) and the process is the one `last` saw, `last`'s
/// program (its script and its name made whole) is kept, so a busy slow
/// thread never drops a script, nor makes it come and go.
pub fn read(session: u32, group: u32, slow: &Slow, last: Option<&Seen>) -> Option<Seen> {
    if os::session_of(group) != Some(session) {
        return None;
    }
    let before = Image::of(group);
    let skipped = std::cell::Cell::new(false);
    let read_args = || noted(&skipped, slow.run(move || os::arguments(group))).flatten().unwrap_or_default();
    let is_file = |arg: &[u8]| {
        let arg = arg.to_vec();
        noted(&skipped, slow.run(move || os::is_file(group, &arg))).unwrap_or(false)
    };
    let program = resolve(&before, read_args, is_file)?;
    if Image::of(group) != before {
        return None;
    }
    if skipped.get()
        && let Some(last) = last.filter(|l| l.image == before)
    {
        return Some(last.clone());
    }
    Some(Seen { image: before, program })
}

/// The [`Program`] of `pid` (short name, plus script when running under an
/// interpreter), verified against `pid`'s image so an `exec` mid-read never
/// pairs two programs' names.
pub fn of_pid(pid: u32) -> Option<Program> {
    let before = Image::of(pid);
    let program = resolve(&before, || os::arguments(pid).unwrap_or_default(), |arg| os::is_file(pid, arg))?;
    (Image::of(pid) == before).then_some(program)
}

/// Resolve a process's [`Program`] from its `image`, lazily reading `argv`
/// and checking candidate script paths when the executable is an interpreter.
fn resolve(image: &Image, read_args: impl Fn() -> Vec<Vec<u8>>, is_file: impl Fn(&[u8]) -> bool) -> Option<Program> {
    let comm = image.comm.as_deref().unwrap_or_default();
    let exe_path = image.exe.as_deref();
    let exe = exe_path.map(file_name);
    let interpreter =
        exe_path.and_then(framework_python).or_else(|| exe.and_then(interpreter)).or_else(|| interpreter(comm));
    let arguments = std::cell::OnceCell::new();
    let args = || arguments.get_or_init(&read_args);
    // On macOS the command name is the file a link led to (`2.1.319` for
    // a `claude` linked to it): the name it was run by is `argv[0]`'s.
    let run_as = if os::NAMED_BY_ARGV0 { args().first().and_then(|a| run_by(a)) } else { None };
    let name = match run_as {
        Some(name) => name,
        None => started_as(comm, exe, || args().first().cloned())?,
    };
    // The framework Python runs itself again as `Python`, whatever started it.
    let name = match exe_path.and_then(framework_name) {
        Some(python) if name.eq_ignore_ascii_case(b"python") => python,
        _ => name,
    };
    let script = interpreter.and_then(|i| script(i, args(), is_file));
    Some(Program { name: clean(&name)?, script: script.as_deref().map(file_name).and_then(clean) })
}

/// The folder group `group`'s leader is in, as the system says, if it is in the
/// session of the terminal whose program is `session`: a full path of at most
/// [`hp::MAX_FOLDER`] bytes, in UTF-8 (one that isn't would name another
/// folder, so it is never told).
pub fn folder_of(session: u32, group: u32) -> Option<String> {
    if os::session_of(group) != Some(session) {
        return None;
    }
    let path = os::folder(group).filter(|p| p.starts_with(b"/") && p.len() <= hp::MAX_FOLDER)?;
    String::from_utf8(path).ok()
}

/// `read`, noting in `skipped` that it wasn't made ([`Slow::run`]'s `None`).
fn noted<R>(skipped: &std::cell::Cell<bool>, read: Option<R>) -> Option<R> {
    if read.is_none() {
        skipped.set(true);
    }
    read
}

/// The part of `path` after its last `/`.
fn file_name(path: &[u8]) -> &[u8] {
    path.rsplit(|&b| b == b'/').next().unwrap_or(path)
}

/// `bytes` up to its first whitespace.
fn first_word(bytes: &[u8]) -> &[u8] {
    bytes.split(|b| b.is_ascii_whitespace()).next().unwrap_or_default()
}

/// The name a program was started as: the kernel's command name `comm` up
/// to any space (a program may set it to a title with its arguments, as
/// npm does), or, when that may have been cut short, made whole, but never
/// past the executable's own file name `exe` (`argv[0]` is the program's
/// to set, `exec -a`): `argv[0]`'s file name (its first word's) if it
/// starts with the cut name and the executable's name starts with it, else
/// the executable's name if that starts with the cut name, else the cut
/// name as it is.
fn started_as(comm: &[u8], exe: Option<&[u8]>, argv0: impl FnOnce() -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let word = first_word(comm);
    if word.is_empty() {
        return exe.map(first_word).filter(|e| !e.is_empty()).map(<[u8]>::to_vec);
    }
    // A title with a space in it was never cut at its first word.
    if word.len() < comm.len() || word.len() < MAYBE_CUT {
        return Some(word.to_vec());
    }
    let Some(exe) = exe.map(first_word).filter(|e| e.starts_with(word)) else { return Some(word.to_vec()) };
    let within = argv0().and_then(|a| {
        let name = file_name(first_word(&a));
        let name = name.strip_prefix(b"-").unwrap_or(name);
        (name.starts_with(word) && exe.starts_with(name)).then(|| name.to_vec())
    });
    Some(within.unwrap_or_else(|| exe.to_vec()))
}

/// The name `argv[0]` says a program was run by (macOS): the file name of its
/// first word (a title written over it never brings its arguments, as with
/// [`started_as`]), without a login shell's `-`. `None` if that is empty.
fn run_by(argv0: &[u8]) -> Option<Vec<u8>> {
    let name = file_name(first_word(argv0));
    let name = name.strip_prefix(b"-").unwrap_or(name);
    (!name.is_empty()).then(|| name.to_vec())
}

/// `name` as sent ([`yori_proto::program_text`]: no control or bidi
/// characters, at most [`yori_proto::MAX_PROGRAM_NAME`] bytes), anything not UTF-8
/// replaced. `None` if empty.
fn clean(name: &[u8]) -> Option<String> {
    yori_proto::program_text(&String::from_utf8_lossy(name))
}

/// What leads the foreground of the terminal whose program leads Unix
/// session `session`: that program itself, another of its
/// session's process groups (by its leader, with when it started), or
/// nothing that can be told (no such process, or the system won't say).
/// Read by the daemon as a status report is: a few small reads.
pub fn foreground(session: u32) -> crate::agent::Foreground {
    use crate::agent::{Foreground, Writer};
    let Some(group) = os::foreground_group(session) else { return Foreground::Unknown };
    if group == session {
        return Foreground::Own;
    }
    if os::session_of(group) != Some(session) {
        return Foreground::Unknown;
    }
    match os::started(group) {
        Some(started) => Foreground::Other(Writer { pid: group, started: Some(started) }),
        None => Foreground::Unknown,
    }
}

/// Whether the process `w` names still runs: there is one by its number
/// that started when it did (a number used again is another process). A
/// process that has ended but whose parent hasn't yet heard still counts.
pub fn still_runs(w: crate::agent::Writer) -> bool {
    match (os::started(w.pid), w.started) {
        (Some(now), Some(then)) => now == then,
        (Some(_), None) => true,
        (None, _) => false,
    }
}

/// Whether there is still a process numbered as `w`'s: [`still_runs`]
/// without asking when it started (one signal of none, no file read), for
/// a check made with every output. One that ended but whose parent hasn't
/// heard still counts.
pub fn still_there(w: crate::agent::Writer) -> bool {
    let Ok(pid) = libc::pid_t::try_from(w.pid) else { return false };
    if pid <= 0 {
        // 0 and below name process groups, never one process.
        return false;
    }
    // SAFETY: signal 0 sends nothing; kill only says whether the process
    // exists (and may be signalled).
    let r = unsafe { libc::kill(pid, 0) };
    r == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(target_os = "linux")]
#[path = "program/os_linux.rs"]
mod os;

#[cfg(target_os = "macos")]
#[path = "program/os_macos.rs"]
mod os;

/// NUL-separated strings, without the empty one after a last NUL.
fn split_nul(bytes: &[u8]) -> Vec<Vec<u8>> {
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    if bytes.is_empty() {
        return Vec::new();
    }
    bytes.split(|&b| b == 0).map(<[u8]>::to_vec).collect()
}

#[cfg(test)]
mod tests;
