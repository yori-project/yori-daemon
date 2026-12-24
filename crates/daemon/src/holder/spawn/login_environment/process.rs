use super::{Environment, records::Records};
use crate::platform::limits::BeforeExec;
use anyhow::{Context as _, Result, ensure};
use std::{
    io::{self, Read as _},
    os::{
        fd::{AsRawFd as _, FromRawFd as _, OwnedFd},
        unix::{net::UnixStream, process::CommandExt as _},
    },
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const CAPTURE_DESCRIPTOR: libc::c_int = 3;
const POLL_MILLIS: libc::c_int = 20;
const READ_BYTES: usize = 4096;

pub(super) fn run(
    mut command: Command,
    cancelled: &AtomicBool,
    before: BeforeExec,
    wait: Duration,
) -> Result<Environment> {
    ensure!(!cancelled.load(Ordering::Acquire), "login environment capture was cancelled");
    let (reader, writer) = UnixStream::pair().context("opening login environment stream")?;
    let writer = capture_writer(writer)?;
    reader.set_nonblocking(true)?;
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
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

fn capture_writer(writer: UnixStream) -> io::Result<OwnedFd> {
    let descriptor = unsafe { libc::fcntl(writer.as_raw_fd(), libc::F_DUPFD_CLOEXEC, CAPTURE_DESCRIPTOR) };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedFd::from_raw_fd(descriptor) })
}

fn preserve_descriptor(descriptor: libc::c_int) -> io::Result<()> {
    if unsafe { libc::dup2(descriptor, CAPTURE_DESCRIPTOR) } < 0
        || unsafe { libc::fcntl(CAPTURE_DESCRIPTOR, libc::F_SETFD, 0) } < 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn read(mut reader: UnixStream, cancelled: &AtomicBool, wait: Duration) -> Result<Environment> {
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

fn readable(reader: &UnixStream) -> io::Result<()> {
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
            if error.raw_os_error() != Some(libc::ESRCH) {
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
