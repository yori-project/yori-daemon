use super::{nonblocking, write_piece};
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::time::{Duration, Instant};

const PAYLOAD_BYTES: usize = 256 * 1024;
const MAX_FILL_ATTEMPTS: usize = 1024;
const READ_BYTES: usize = 4096;
const POLL_WAIT_MS: i32 = 20;
const TEST_WAIT: Duration = Duration::from_secs(5);
const PROBE: &[u8] = b"saturation-probe";

struct Saturation {
    offset: usize,
    accepted: Vec<u8>,
    counts: Vec<(usize, usize)>,
}

#[test]
fn real_pty_partial_write_eagain_and_continuation_preserve_bytes_and_shared_flags() {
    let deadline = Instant::now() + TEST_WAIT;
    let (mut writer, mut reader) = raw_pty();
    let mut duplicate = writer.try_clone().unwrap();
    let original = flags(&writer);
    assert_eq!(original & libc::O_NONBLOCK, 0);
    assert_eq!(flags(&duplicate), original);
    nonblocking(writer.as_raw_fd()).unwrap();
    assert_eq!(flags(&writer), original | libc::O_NONBLOCK);
    assert_eq!(flags(&duplicate), original | libc::O_NONBLOCK);
    nonblocking(reader.as_raw_fd()).unwrap();
    assert_ne!(flags(&reader) & libc::O_NONBLOCK, 0);

    let payload: Vec<u8> =
        (0..PAYLOAD_BYTES / size_of::<u32>()).flat_map(|offset| u32::try_from(offset).unwrap().to_le_bytes()).collect();
    let mut saturation = fill_until_blocked(&mut writer, &mut duplicate, &payload, deadline);
    assert!(
        saturation.counts.iter().any(|&(offered, accepted)| accepted > 0 && accepted < offered),
        "no short positive write (offered, accepted): {:?}",
        saturation.counts
    );
    assert_eq!(saturation.counts.last().map(|&(_, accepted)| accepted), Some(0));
    let mut received = read_count(&mut reader, saturation.accepted.len(), deadline);
    assert_eq!(received, saturation.accepted);

    while saturation.offset < payload.len() {
        assert!(Instant::now() < deadline, "continuation stalled at {}", saturation.offset);
        let remaining = &payload[saturation.offset..];
        let count = write_piece(&mut writer, remaining).unwrap();
        assert!(count <= remaining.len());
        saturation.accepted.extend_from_slice(&remaining[..count]);
        saturation.offset += count;
        received.extend(read_count(&mut reader, count, deadline));
    }
    assert_eq!(received, saturation.accepted);
    assert!(received.ends_with(&payload[payload.len() - size_of::<u32>()..]));
    let mut extra = [0; 1];
    loop {
        assert!(Instant::now() < deadline, "interrupted while checking for extra bytes");
        match reader.read(&mut extra) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            other => panic!("unexpected trailing PTY bytes or EOF: {other:?}"),
        }
    }
}

fn raw_pty() -> (File, File) {
    let (mut master, mut slave) = (-1, -1);
    let result = unsafe {
        libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
    };
    assert_eq!(result, 0, "openpty: {}", io::Error::last_os_error());
    let writer = unsafe { File::from_raw_fd(master) };
    let reader = unsafe { File::from_raw_fd(slave) };
    for terminal in [&writer, &reader] {
        assert_eq!(unsafe { libc::fcntl(terminal.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) }, 0);
    }
    let mut settings = std::mem::MaybeUninit::<libc::termios>::uninit();
    assert_eq!(unsafe { libc::tcgetattr(reader.as_raw_fd(), settings.as_mut_ptr()) }, 0);
    let mut settings = unsafe { settings.assume_init() };
    unsafe { libc::cfmakeraw(&mut settings) };
    assert_eq!(unsafe { libc::tcsetattr(reader.as_raw_fd(), libc::TCSANOW, &settings) }, 0);
    (writer, reader)
}

fn flags(file: &File) -> libc::c_int {
    let flags = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    assert!(flags >= 0, "F_GETFL: {}", io::Error::last_os_error());
    flags
}

fn fill_until_blocked(writer: &mut File, probe: &mut File, payload: &[u8], deadline: Instant) -> Saturation {
    let mut saturation = Saturation { offset: 0, accepted: Vec::new(), counts: Vec::new() };
    for _ in 0..MAX_FILL_ATTEMPTS {
        assert!(Instant::now() < deadline, "saturation timed out: {:?}", saturation.counts);
        assert!(saturation.offset < payload.len(), "PTY did not saturate within the payload: {:?}", saturation.counts);
        let remaining = &payload[saturation.offset..];
        let count = write_piece(writer, remaining).unwrap();
        assert!(count <= remaining.len());
        saturation.counts.push((remaining.len(), count));
        saturation.accepted.extend_from_slice(&remaining[..count]);
        saturation.offset += count;
        if count != 0 {
            continue;
        }
        match probe.write(PROBE) {
            Ok(count) => {
                assert!(count > 0);
                saturation.accepted.extend_from_slice(&PROBE[..count]);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return saturation,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => panic!("saturation probe failed: {error}; counts={:?}", saturation.counts),
        }
    }
    panic!("no confirmed EAGAIN within {MAX_FILL_ATTEMPTS} writes: {:?}", saturation.counts);
}

fn read_count(reader: &mut File, count: usize, deadline: Instant) -> Vec<u8> {
    let mut received = Vec::with_capacity(count);
    let mut buffer = [0; READ_BYTES];
    while received.len() < count {
        assert!(Instant::now() < deadline, "PTY drain stalled: {}/{count}", received.len());
        let limit = buffer.len().min(count - received.len());
        match reader.read(&mut buffer[..limit]) {
            Ok(0) => panic!("PTY closed before draining {count} bytes"),
            Ok(read) => received.extend_from_slice(&buffer[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => wait_readable(reader),
            Err(error) => panic!("PTY drain failed: {error}"),
        }
    }
    received
}

fn wait_readable(reader: &File) {
    let mut poll = libc::pollfd { fd: reader.as_raw_fd(), events: libc::POLLIN, revents: 0 };
    let result = unsafe { libc::poll(&mut poll, 1, POLL_WAIT_MS) };
    if result < 0 {
        assert_eq!(io::Error::last_os_error().kind(), io::ErrorKind::Interrupted);
    } else {
        assert_eq!(poll.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL), 0);
    }
}
