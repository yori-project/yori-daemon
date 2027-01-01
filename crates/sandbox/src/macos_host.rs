//! Runtime macOS host version and Virtualization.framework availability checks.

/// Minimum macOS major version targeted by `yori-vm` (`build-yori-vm.sh` sets
/// `-mmacosx-version-min=14.0`).
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
pub(crate) const MIN_MACOS_MAJOR: u32 = 14;

/// Returns `true` when this host can run Yori's local sandbox VM recipe.
pub fn is_host_supported() -> bool {
    host_unsupported_reason().is_none()
}

/// Returns `None` when the current host satisfies the macOS Apple Silicon,
/// macOS 14+, and Hypervisor/Virtualization requirements; otherwise returns a
/// human-readable reason for status/error reporting.
pub(crate) fn host_unsupported_reason() -> Option<String> {
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
    {
        Some("Apple Virtualization.framework requires macOS on Apple Silicon".into())
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        check_macos_host_requirements(query_macos_major_version(), query_hv_support())
    }
}

#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
pub(crate) fn check_macos_host_requirements(major_macos: Option<u32>, hv_support: Option<i32>) -> Option<String> {
    match major_macos {
        Some(major) if major >= MIN_MACOS_MAJOR => {}
        Some(major) => {
            return Some(format!(
                "macOS Sandbox requires macOS {MIN_MACOS_MAJOR}.0 or later (this host is macOS {major})"
            ));
        }
        None => {
            return Some(format!("could not verify macOS version (macOS {MIN_MACOS_MAJOR}.0 or later is required)"));
        }
    }
    match hv_support {
        Some(1) => None,
        Some(_) => {
            Some("Apple Virtualization.framework is unavailable on this Mac (hypervisor support is disabled)".into())
        }
        None => Some("could not verify Apple Hypervisor/Virtualization support on this Mac".into()),
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn query_macos_major_version() -> Option<u32> {
    if let Some(ver) = sysctl_string(c"kern.osproductversion")
        && let Some(major) = ver.split('.').next().and_then(|s| s.parse::<u32>().ok())
    {
        return Some(major);
    }
    // Darwin 23.x == macOS 14.x (Sonoma); Darwin 24.x == macOS 15.x, etc.
    let darwin = sysctl_string(c"kern.osrelease")?;
    let major = darwin.split('.').next()?.parse::<u32>().ok()?;
    major.checked_sub(9)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn query_hv_support() -> Option<i32> {
    let mut val: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: `sysctlbyname` writes at most `size` bytes into `val`.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.hv_support".as_ptr(),
            (&mut val as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && size == std::mem::size_of::<libc::c_int>()).then_some(val)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn sysctl_string(name: &std::ffi::CStr) -> Option<String> {
    let mut buf = [0u8; 64];
    let mut size = buf.len();
    // SAFETY: `sysctlbyname` writes a NUL-terminated string up to `size` bytes into `buf`.
    let rc = unsafe { libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) };
    if rc != 0 || size == 0 {
        return None;
    }
    let len = buf[..size].iter().position(|&b| b == 0).unwrap_or(size);
    std::str::from_utf8(&buf[..len]).ok().map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::check_macos_host_requirements;

    #[test]
    fn host_requirements_require_macos_14_and_hypervisor_support() {
        assert!(check_macos_host_requirements(Some(14), Some(1)).is_none());
        assert!(check_macos_host_requirements(Some(26), Some(1)).is_none());
        assert!(check_macos_host_requirements(Some(13), Some(1)).unwrap().contains("14.0"));
        assert!(check_macos_host_requirements(Some(15), Some(0)).unwrap().contains("hypervisor"));
        assert!(check_macos_host_requirements(None, Some(1)).is_some());
        assert!(check_macos_host_requirements(Some(15), None).is_some());
    }
}
