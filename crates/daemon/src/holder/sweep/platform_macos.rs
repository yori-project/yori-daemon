//! macOS: pids from `proc_listallpids`, the user, state and start time
//! from `proc_pidinfo`, the environment from `sysctl` `KERN_PROCARGS2`,
//! where it follows the arguments. With System Integrity Protection on,
//! the kernel leaves the environment out for Apple's own programs (they run
//! `CS_RESTRICT`), so their token can't be seen: one that left the
//! program's session isn't found (accepted). There is no pidfd: a pid reused in
//! the moment between the check and the signal could be hit, which is accepted.

use super::{MAX_ARGUMENTS, MAX_ENVIRONMENT, MAX_PROCESSES, my_uid};

pub fn pids() -> Vec<u32> {
    // SAFETY: a null buffer asks how many there are.
    let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    let Ok(n) = usize::try_from(n) else { return Vec::new() };
    let mut pids = vec![0 as libc::pid_t; (n + 64).min(MAX_PROCESSES)];
    let bytes = libc::c_int::try_from(pids.len() * std::mem::size_of::<libc::pid_t>()).unwrap_or(libc::c_int::MAX);
    // SAFETY: the buffer is valid for `bytes` bytes.
    let got = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    let Ok(got) = usize::try_from(got) else { return Vec::new() };
    pids.truncate(got.min(pids.len()));
    pids.into_iter().filter_map(|p| u32::try_from(p).ok()).collect()
}

fn info(pid: u32) -> Option<libc::proc_bsdinfo> {
    let raw = libc::c_int::try_from(pid).ok()?;
    // SAFETY: a zeroed plain-data struct for proc_pidinfo to fill.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).unwrap_or(0);
    // SAFETY: `info` is valid for `size` bytes.
    let got = unsafe { libc::proc_pidinfo(raw, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (got == size).then_some(info)
}

pub fn same_user(pid: u32) -> bool {
    let mine = my_uid();
    uids(pid) == Some((mine, mine))
}

/// The parent of `pid`.
pub fn parent_of(pid: u32) -> Option<u32> {
    info(pid).map(|i| i.pbi_ppid)
}

/// The real and effective uid of `pid`.
pub fn uids(pid: u32) -> Option<(libc::uid_t, libc::uid_t)> {
    info(pid).map(|i| (i.pbi_ruid, i.pbi_uid))
}

/// The session `pid` is in, unless it is a zombie (or gone).
pub fn session_of(pid: u32) -> Option<u32> {
    // SZOMB is 5 in <sys/proc.h>.
    if info(pid)?.pbi_status == 5 {
        return None;
    }
    super::session_id(pid)
}

/// When `pid` started, in microseconds since 1970.
pub fn started(pid: u32) -> Option<u64> {
    let i = info(pid)?;
    Some(i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec)
}

/// The environment strings of `pid`, NUL-separated: they follow its
/// arguments in `KERN_PROCARGS2`.
pub fn environment(pid: u32) -> Option<Vec<u8>> {
    let (buf, _, environment) = procargs(pid, MAX_ENVIRONMENT)?;
    Some(buf.get(environment..)?.to_vec())
}

/// The arguments of `pid`, NUL-separated, from `KERN_PROCARGS2`.
pub fn arguments(pid: u32) -> Option<Vec<u8>> {
    let (buf, args, environment) = procargs(pid, MAX_ARGUMENTS)?;
    Some(buf.get(args..environment)?.to_vec())
}

/// `KERN_PROCARGS2` of `pid`, at most `limit` bytes, with where its
/// arguments and its environment start in it.
fn procargs(pid: u32, limit: usize) -> Option<(Vec<u8>, usize, usize)> {
    let raw = libc::c_int::try_from(pid).ok()?;
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, raw];
    let mut buf = vec![0u8; limit];
    let mut len = buf.len();
    // SAFETY: `name` has 3 entries; `buf` is valid for `len` bytes.
    let r = unsafe { libc::sysctl(name.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if r != 0 {
        return None;
    }
    buf.truncate(len);
    let (args, environment) = where_they_start(&buf)?;
    Some((buf, args, environment))
}

/// Where the arguments and the environment start in `KERN_PROCARGS2`'s
/// bytes: argc, the executable path, padding NULs, argc arguments, then
/// the environment.
fn where_they_start(buf: &[u8]) -> Option<(usize, usize)> {
    let argc = usize::try_from(i32::from_ne_bytes(*buf.first_chunk::<4>()?)).ok()?;
    // The executable path, then NUL padding.
    let mut at = 4 + buf.get(4..)?.iter().position(|&b| b == 0)?;
    while buf.get(at) == Some(&0) {
        at += 1;
    }
    let args = at;
    for _ in 0..argc {
        at += buf.get(at..)?.iter().position(|&b| b == 0)? + 1;
    }
    Some((args, at))
}

pub fn signal_if(pid: u32, signal: libc::c_int, check: &dyn Fn(u32) -> bool) -> bool {
    let Ok(raw) = libc::pid_t::try_from(pid) else { return false };
    // SAFETY: kill has no memory effects; the pid was just checked.
    check(pid) && unsafe { libc::kill(raw, signal) } == 0
}
