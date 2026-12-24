use super::{Attempt, Job};
use crate::holder::Held;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak, mpsc};
use std::time::{Duration, Instant};
use yori_proto::holder::{FromHolder, checked::PasteResult};

const SLICE: usize = 1024;
const WRITE_WAIT: Duration = Duration::from_secs(2);
const WAIT_SLICE_MS: i32 = 20;
use crate::input_framing::{PASTE_END as CLOSE, PASTE_START as OPEN};

pub(super) fn start(held: &Arc<Held>, descriptor: OwnedFd, queue: mpsc::Receiver<Option<Job>>) -> io::Result<()> {
    nonblocking(descriptor.as_raw_fd())?;
    let terminal = Arc::downgrade(held);
    std::thread::Builder::new().name(format!("yori holder input {}", held.id)).spawn(move || {
        run(terminal, std::fs::File::from(descriptor), queue);
    })?;
    Ok(())
}

fn run(terminal: Weak<Held>, mut writer: std::fs::File, queue: mpsc::Receiver<Option<Job>>) {
    while let Ok(Some(job)) = queue.recv() {
        let Some(held) = terminal.upgrade() else { return };
        match job {
            Job::Ordinary(bytes) => {
                if ordinary(&held, &mut writer, &bytes).is_err() {
                    held.admission.lock().unwrap().ordinary_failed();
                    return;
                }
                held.admission.lock().unwrap().ordinary_finished();
                held.written.fetch_add(bytes.len() as u64, Ordering::AcqRel);
                held.changed.send_replace(());
            }
            Job::Checked { paste, attempt, out } => {
                let result = checked(&held, &mut writer, &paste, &attempt);
                held.admission.lock().unwrap().finished(&attempt);
                let _ = out.blocking_send(FromHolder::CheckedPasted { request: paste.request, result });
            }
        }
    }
}

fn ordinary(held: &Held, writer: &mut std::fs::File, bytes: &[u8]) -> io::Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        if held.out.lock().unwrap().reaped.is_some() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        offset += write_piece(writer, &bytes[offset..])?;
    }
    Ok(())
}

fn checked(
    held: &Held,
    writer: &mut std::fs::File,
    paste: &yori_proto::holder::checked::CheckedPaste,
    attempt: &Attempt,
) -> PasteResult {
    if let Err(reason) = held.admit_paste(paste, attempt) {
        return PasteResult::Refused(reason);
    }
    if let Err(reason) = held.admission.lock().unwrap().consume(attempt) {
        return PasteResult::Refused(reason);
    }
    write_checked(
        paste.brief.as_str().as_bytes(),
        || held.check_paste(attempt).is_ok(),
        |bytes| write_piece(writer, bytes),
    )
}

fn write_checked(
    brief: &[u8],
    mut live: impl FnMut() -> bool,
    mut write: impl FnMut(&[u8]) -> io::Result<usize>,
) -> PasteResult {
    let mut written = 0;
    let deadline = Instant::now() + WRITE_WAIT;
    for bytes in [OPEN, brief, CLOSE] {
        let mut offset = 0;
        while offset < bytes.len() {
            if Instant::now() >= deadline || !live() {
                return incomplete(written, brief.len());
            }
            let end = (offset + SLICE).min(bytes.len());
            match write(&bytes[offset..end]) {
                Ok(count) => {
                    offset += count;
                    written += count;
                }
                Err(_) => return incomplete(written, brief.len()),
            }
        }
    }
    PasteResult::Complete { bytes_written: brief.len() as u32 }
}

#[cfg(test)]
mod ordinary_tests;
#[cfg(test)]
mod tests;

fn incomplete(written: usize, brief: usize) -> PasteResult {
    PasteResult::Incomplete { bytes_written: Some(written.saturating_sub(OPEN.len()).min(brief) as u32) }
}

fn write_piece(writer: &mut std::fs::File, bytes: &[u8]) -> io::Result<usize> {
    match writer.write(bytes) {
        Ok(0) => Err(io::ErrorKind::WriteZero.into()),
        Ok(count) => Ok(count),
        Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(0),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
            writable(writer.as_raw_fd())?;
            Ok(0)
        }
        Err(error) => Err(error),
    }
}

fn writable(fd: RawFd) -> io::Result<()> {
    let mut poll = libc::pollfd { fd, events: libc::POLLOUT, revents: 0 };
    let result = unsafe { libc::poll(&mut poll, 1, WAIT_SLICE_MS) };
    if result < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
