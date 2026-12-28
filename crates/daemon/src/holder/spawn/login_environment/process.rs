use super::{Environment, records::Records};
use crate::platform::limits::BeforeExec;
use anyhow::{Context as _, Result, ensure};
use std::{
    io::{self, PipeReader, Read as _},
    os::{
        fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
        unix::process::CommandExt as _,
    },
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// The least descriptor the answer is written to. An interactive login shell
/// closes the low ones (bash those under 20) or takes them for itself, and
/// start-up files write to them.
const PAST_THE_SHELLS_OWN: libc::c_int = 64;
const POLL_MILLIS: libc::c_int = 20;
const READ_BYTES: usize = 4096;

/// What the captured command writes its answer to, and nothing else does.
pub(super) struct Channel {
    reader: PipeReader,
    writer: OwnedFd,
}

impl Channel {
    pub(super) fn open() -> Result<Channel> {
        let (reader, writer) = io::pipe().context("opening login environment stream")?;
        set_nonblocking(&reader)?;
        // A free one, so nothing of this process's own is in its place.
        let descriptor = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_DUPFD_CLOEXEC, PAST_THE_SHELLS_OWN) };
        if descriptor < 0 {
            return Err(io::Error::last_os_error()).context("opening login environment stream");
        }
        Ok(Channel { reader, writer: unsafe { OwnedFd::from_raw_fd(descriptor) } })
    }

    /// Its name to the command: `sh` needn't take a number past 9 in `>&`.
    pub(super) fn path(&self) -> String {
        format!("/dev/fd/{}", self.writer.as_raw_fd())
    }
}

fn set_nonblocking(reader: &PipeReader) -> io::Result<()> {
    let descriptor = reader.as_raw_fd();
    let flags = unsafe { libc::fcntl(descriptor, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(descriptor, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Run `command`, which was told `channel`'s path and has its stdin.
pub(super) fn run(
    channel: Channel,
    mut command: Command,
    cancelled: &AtomicBool,
    before: BeforeExec,
    wait: Duration,
) -> Result<Environment> {
    ensure!(!cancelled.load(Ordering::Acquire), "login environment capture was cancelled");
    let Channel { reader, writer } = channel;
    command.stdout(Stdio::null()).stderr(Stdio::null());
    super::super::prepare_exec(&mut command, before);
    let descriptor = writer.as_raw_fd();
    unsafe {
        command.pre_exec(move || preserve_descriptor(descriptor));
    }
    let mut child = ChildGroup(Some(command.spawn().context("starting login environment capture")?));
    drop(writer);
    let result = read(reader, cancelled, wait);
    child.stop()?;
    result
}

fn preserve_descriptor(descriptor: libc::c_int) -> io::Result<()> {
    if unsafe { libc::fcntl(descriptor, libc::F_SETFD, 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn read(mut reader: PipeReader, cancelled: &AtomicBool, wait: Duration) -> Result<Environment> {
    let deadline = Instant::now() + wait;
    let mut records = Records::default();
    let mut buffer = [0; READ_BYTES];
    loop {
        ensure!(!cancelled.load(Ordering::Acquire), "login environment capture was cancelled");
        ensure!(Instant::now() < deadline, "login environment capture timed out");
        match reader.read(&mut buffer) {
            Ok(0) => return records.finish(),
            Ok(count) if records.push(&buffer[..count])? => return records.finish(),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => readable(&reader)?,
            Err(error) => return Err(error).context("reading login environment"),
        }
    }
}

fn readable(reader: &PipeReader) -> io::Result<()> {
    let mut descriptor = libc::pollfd { fd: reader.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    if unsafe { libc::poll(&mut descriptor, 1, POLL_MILLIS) } < 0
        && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

struct ChildGroup(Option<Child>);

impl ChildGroup {
    fn stop(&mut self) -> Result<()> {
        let Some(child) = self.0.as_mut() else { return Ok(()) };
        let group = libc::pid_t::try_from(child.id()).context("invalid capture process group")?;
        if unsafe { libc::kill(-group, libc::SIGKILL) } < 0 {
            let error = io::Error::last_os_error();
            // macOS says EPERM of a group whose every process has exited and
            // waits to be reaped, as this one's has once it has said everything.
            if !matches!(error.raw_os_error(), Some(libc::ESRCH | libc::EPERM)) {
                return Err(error).context("stopping login environment capture");
            }
        }
        child.wait().context("waiting for login environment capture")?;
        self.0 = None;
        Ok(())
    }
}

impl Drop for ChildGroup {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}
