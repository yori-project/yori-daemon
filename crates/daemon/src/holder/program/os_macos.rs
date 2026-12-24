//! macOS: `proc_pidinfo` (the command name, start time and folder),
//! `proc_pidpath` (the executable) and `sysctl` `KERN_PROCARGS2` (the
//! arguments).

pub use crate::holder::sweep::parent_of;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};

/// The most of a command line read, whatever `KERN_ARGMAX` says.
const MOST_ARGUMENTS: usize = 4 << 20;

/// The command name is the file name of the file a link led to (a
/// `claude` linked to `versions/2.1.319` is `2.1.319`; `/bin/sh` runs
/// as `bash`): a program is named by `argv[0]` when it can be read.
pub const NAMED_BY_ARGV0: bool = true;

pub fn session_of(pid: u32) -> Option<u32> {
    let raw = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: getsid has no memory effects; -1 if there is no such process.
    u32::try_from(unsafe { libc::getsid(raw) }).ok()
}

/// The bytes of a C string in `chars`, up to its NUL.
fn c_bytes(chars: &[libc::c_char]) -> Vec<u8> {
    chars.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect()
}

fn info(pid: u32) -> Option<libc::proc_bsdinfo> {
    let raw = libc::c_int::try_from(pid).ok()?;
    // SAFETY: a zeroed plain-data struct for proc_pidinfo to fill.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_bsdinfo>()).ok()?;
    // SAFETY: `info` is valid for `size` bytes.
    let got = unsafe { libc::proc_pidinfo(raw, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (got == size).then_some(info)
}

/// When it started, in microseconds since 1970.
pub fn started(pid: u32) -> Option<u64> {
    let i = info(pid)?;
    Some(i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec)
}

/// A stopped foreground job still owns its group but cannot supply a live chat.
pub fn running(pid: u32) -> bool {
    info(pid).is_some_and(|i| matches!(i.pbi_status, libc::SRUN | libc::SSLEEP))
}

/// The foreground process group of `pid`'s controlling terminal
/// (`e_tpgid`), if it has one.
pub fn foreground_group(pid: u32) -> Option<u32> {
    let group = info(pid)?.e_tpgid;
    (group > 0).then_some(group)
}

/// Its longer command name (`pbi_name`), else its short one (`pbi_comm`):
/// the file name it was executed by.
pub fn command_name(pid: u32) -> Option<Vec<u8>> {
    let info = info(pid)?;
    let name = c_bytes(&info.pbi_name);
    Some(if name.is_empty() { c_bytes(&info.pbi_comm) } else { name })
}

pub fn executable(pid: u32) -> Option<Vec<u8>> {
    let raw = libc::c_int::try_from(pid).ok()?;
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = u32::try_from(buf.len()).ok()?;
    // SAFETY: `buf` is valid for `len` bytes.
    let n = unsafe { libc::proc_pidpath(raw, buf.as_mut_ptr().cast(), len) };
    let n = usize::try_from(n).ok().filter(|n| *n > 0)?;
    buf.truncate(n.min(buf.len()));
    Some(buf)
}

/// The most a command line may be (`KERN_ARGMAX`), within [`MOST_ARGUMENTS`].
fn arg_max() -> usize {
    let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
    let mut max: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: `name` has 2 entries; `max` is valid for `len` bytes.
    let r = unsafe { libc::sysctl(name.as_mut_ptr(), 2, (&raw mut max).cast(), &mut len, std::ptr::null_mut(), 0) };
    match usize::try_from(max) {
        Ok(max) if r == 0 && max > 0 => max.min(MOST_ARGUMENTS),
        _ => 1 << 20,
    }
}

/// `KERN_PROCARGS2`, in a buffer as big as a command line may be: argc,
/// the executable path, NUL padding, then argc arguments (then the
/// environment, never read here).
pub fn arguments(pid: u32) -> Option<Vec<Vec<u8>>> {
    let raw = libc::c_int::try_from(pid).ok()?;
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, raw];
    let mut buf = vec![0u8; arg_max()];
    let mut len = buf.len();
    // SAFETY: `name` has 3 entries; `buf` is valid for `len` bytes.
    let r = unsafe { libc::sysctl(name.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if r != 0 {
        return None;
    }
    let buf = buf.get(..len)?;
    let (argc, rest) = buf.split_first_chunk::<4>()?;
    let argc = usize::try_from(i32::from_ne_bytes(*argc)).ok()?;
    let mut at = rest.iter().position(|&b| b == 0)?;
    while rest.get(at) == Some(&0) {
        at += 1;
    }
    let mut args = super::split_nul(rest.get(at..)?);
    args.truncate(argc);
    Some(args)
}

const PROC_PIDREGIONPATHINFO: libc::c_int = 8;
const VM_PROT_EXECUTE: u32 = 0x04;
const MAX_CHECKED_REGIONS: usize = 8192;

/// Exact `<sys/proc_info.h>` layout (`struct proc_regioninfo`, matches `libc 0.2.192`).
#[repr(C)]
struct ProcRegionInfo {
    pri_protection: u32,
    pri_max_protection: u32,
    pri_inheritance: u32,
    pri_flags: u32,
    pri_offset: u64,
    pri_behavior: u32,
    pri_user_wired_count: u32,
    pri_user_tag: u32,
    pri_pages_resident: u32,
    pri_pages_shared_now_private: u32,
    pri_pages_swapped_out: u32,
    pri_pages_dirtied: u32,
    pri_ref_count: u32,
    pri_shadow_depth: u32,
    pri_share_mode: u32,
    pri_private_pages_resident: u32,
    pri_shared_pages_resident: u32,
    pri_obj_id: u32,
    pri_depth: u32,
    pri_address: u64,
    pri_size: u64,
}

/// Exact `<sys/proc_info.h>` layout (`struct proc_regionwithpathinfo`).
#[repr(C)]
struct ProcRegionWithPathInfo {
    prp_prinfo: ProcRegionInfo,
    prp_vip: libc::vnode_info_path,
}

fn incarnation(pid: u32) -> Option<(u64, Vec<u8>)> {
    Some((started(pid)?, executable(pid)?))
}

/// Complete, non-truncated `KERN_PROCARGS2` arguments bracketed by the
/// process's start timestamp and loaded executable path.
pub(super) fn checked_arguments(pid: u32) -> Option<Vec<Vec<u8>>> {
    let before = incarnation(pid)?;
    let raw = libc::c_int::try_from(pid).ok()?;
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, raw];
    let mut size: usize = 0;
    // SAFETY: size-only query with null output pointer.
    let probe = unsafe { libc::sysctl(name.as_mut_ptr(), 3, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) };
    if probe != 0 || size == 0 || size > MOST_ARGUMENTS {
        return None;
    }
    let mut buf = vec![0u8; size.saturating_add(4096).min(MOST_ARGUMENTS + 1)];
    let mut len = buf.len();
    // SAFETY: `name` has 3 entries; `buf` is valid for `len` bytes.
    let read =
        unsafe { libc::sysctl(name.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if read != 0 || len == 0 || len >= buf.len() || incarnation(pid).as_ref() != Some(&before) {
        return None;
    }
    super::source::image::parse_checked_procargs2(&buf[..len])
}

/// Loaded main-executable vnode metadata obtained directly from kernel
/// `PROC_PIDREGIONPATHINFO` (matching `proc_pidpath` with `VM_PROT_EXECUTE`),
/// bracketed by start timestamp and executable path without userspace `stat`.
pub(super) fn checked_executable(pid: u32) -> Option<super::source::image::FileIdentity> {
    let before = incarnation(pid)?;
    let raw = libc::c_int::try_from(pid).ok()?;
    let mut address: u64 = 0;
    let mut matched: Option<super::source::image::FileIdentity> = None;
    for _ in 0..MAX_CHECKED_REGIONS {
        let Some(region) = next_region(raw, address) else { break };
        if let Some(identity) = matching_exec_identity(&region, &before.1)? {
            if matched.as_ref().is_some_and(|prev| prev != &identity) {
                return None;
            }
            matched = Some(identity);
        }
        let next = region.prp_prinfo.pri_address.checked_add(region.prp_prinfo.pri_size).filter(|&n| n > address);
        let Some(next) = next else { break };
        address = next;
    }
    (incarnation(pid).as_ref() == Some(&before)).then_some(matched).flatten()
}

fn next_region(raw: libc::c_int, address: u64) -> Option<ProcRegionWithPathInfo> {
    let size = libc::c_int::try_from(std::mem::size_of::<ProcRegionWithPathInfo>()).ok()?;
    // SAFETY: zeroed plain-data struct for proc_pidinfo to populate.
    let mut region: ProcRegionWithPathInfo = unsafe { std::mem::zeroed() };
    // SAFETY: `region` is valid for `size` bytes.
    let got = unsafe { libc::proc_pidinfo(raw, PROC_PIDREGIONPATHINFO, address, (&raw mut region).cast(), size) };
    (got == size).then_some(region)
}

fn matching_exec_identity(
    region: &ProcRegionWithPathInfo,
    pidpath: &[u8],
) -> Option<Option<super::source::image::FileIdentity>> {
    if (region.prp_prinfo.pri_protection & VM_PROT_EXECUTE) == 0
        || c_bytes(region.prp_vip.vip_path.as_flattened()) != pidpath
    {
        return Some(None);
    }
    Some(Some(vinfo_identity(&region.prp_vip.vip_vi.vi_stat)?))
}

fn vinfo_identity(stat: &libc::vinfo_stat) -> Option<super::source::image::FileIdentity> {
    let is_regular = (u32::from(stat.vst_mode) & u32::from(libc::S_IFMT)) == u32::from(libc::S_IFREG);
    if !is_regular || stat.vst_ino == 0 {
        return None;
    }
    let len = u64::try_from(stat.vst_size).ok()?;
    Some(super::source::image::FileIdentity::from_raw([
        u64::from(stat.vst_dev),
        stat.vst_ino,
        len,
        stat.vst_mtime as u64,
        stat.vst_mtimensec as u64,
        stat.vst_ctime as u64,
        stat.vst_ctimensec as u64,
        u64::from(stat.vst_mode),
    ]))
}

/// Its folder (`PROC_PIDVNODEPATHINFO`).
pub fn folder(pid: u32) -> Option<Vec<u8>> {
    let path = c_bytes(current_directory(pid)?.vip_path.as_flattened());
    (!path.is_empty()).then_some(path)
}

/// The cwd vnode itself, independently of the path it used to have.
pub fn folder_identity(pid: u32) -> Option<(u64, u64)> {
    let stat = current_directory(pid)?.vip_vi.vi_stat;
    Some((u64::from(stat.vst_dev), stat.vst_ino))
}

fn current_directory(pid: u32) -> Option<libc::vnode_info_path> {
    let raw = libc::c_int::try_from(pid).ok()?;
    // SAFETY: a zeroed plain-data struct for proc_pidinfo to fill.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
    // SAFETY: `info` is valid for `size` bytes.
    let got = unsafe { libc::proc_pidinfo(raw, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast(), size) };
    (got == size).then_some(info.pvi_cdir)
}

pub fn is_file(pid: u32, path: &[u8]) -> bool {
    let path = Path::new(std::ffi::OsStr::from_bytes(path));
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        match folder(pid) {
            Some(folder) => PathBuf::from(std::ffi::OsStr::from_bytes(&folder)).join(path),
            None => return false,
        }
    };
    std::fs::metadata(full).is_ok_and(|m| m.is_file())
}
