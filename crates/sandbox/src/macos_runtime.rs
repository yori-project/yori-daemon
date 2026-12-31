//! Runtime validation, base-image resolution, and live identity verification
//! helpers shared by the macOS virtualization provider.

use crate::config::{MountSpec, SandboxPaths};
use crate::download::download_signed_image_with_progress;
use crate::identity::{IdentityLoad, derive_key_fingerprint};
use crate::image::{
    BaseImageLayout, ImageStatus, allow_unsigned_dev_images, base_image_is_current, inspect_base_image,
    inspect_base_image_quick,
};
use crate::instance::ActiveState;
use crate::protocol::{ControlRequest, send_request};
use crate::provider::{SandboxError, SandboxProgress};
use std::fs;
use std::path::Path;
use std::time::Duration;

pub(crate) fn inspect_effective_base_image_quick(paths: &SandboxPaths) -> ImageStatus {
    match inspect_base_image_quick(&paths.image_dir()) {
        ImageStatus::Missing(_) => match paths.legacy_image_dir() {
            Some(legacy) => inspect_base_image_quick(&legacy),
            None => inspect_base_image_quick(&paths.image_dir()),
        },
        other => other,
    }
}

pub(crate) fn resolve_base_image(
    paths: &SandboxPaths,
    on_progress: &mut dyn FnMut(SandboxProgress),
) -> Result<BaseImageLayout, SandboxError> {
    let image_dir = paths.image_dir();
    match inspect_base_image(&image_dir) {
        ImageStatus::Ready(layout) if base_image_is_current(&layout.version) || allow_unsigned_dev_images() => {
            return Ok(layout);
        }
        ImageStatus::Corrupt(why) => return Err(SandboxError::ImageCorrupt(why)),
        ImageStatus::Ready(_) | ImageStatus::Missing(_) => {}
    }
    if let Some(legacy) = paths.legacy_image_dir()
        && let ImageStatus::Ready(layout) = inspect_base_image(&legacy)
        && (base_image_is_current(&layout.version) || allow_unsigned_dev_images())
    {
        return Ok(layout);
    }
    download_signed_image_with_progress(&image_dir, on_progress)
}

pub(crate) fn canonicalize_and_validate_mounts(
    mounts: &[MountSpec],
    paths: &SandboxPaths,
) -> Result<Vec<MountSpec>, SandboxError> {
    mounts
        .iter()
        .map(|m| {
            let canon = fs::canonicalize(&m.host_path)
                .map_err(|e| SandboxError::Config(format!("mount '{}' is inaccessible: {e}", m.host_path.display())))?;
            let spec = MountSpec { host_path: canon, guest_name: m.guest_name.clone() };
            crate::mounts::validate_mount(&spec, paths)?;
            Ok(spec)
        })
        .collect()
}

pub(crate) fn verify_running_identity(
    paths: &SandboxPaths,
    state: &ActiveState,
    dir: &Path,
    timeout: Duration,
) -> Result<crate::identity::PersistedSandboxIdentity, SandboxError> {
    let persisted = match state.load_identity(paths) {
        IdentityLoad::Valid(id) => id,
        IdentityLoad::Missing => {
            return Err(SandboxError::Config(
                "sandbox identity is not verified yet; wait for pairing before cloning".into(),
            ));
        }
        IdentityLoad::Corrupt(why) => {
            return Err(SandboxError::Config(format!("corrupt sandbox identity ({why}); use Reset disk")));
        }
    };
    let sock = SandboxPaths::control_socket_in(dir);
    let reply = send_request(&sock, &ControlRequest::Status, timeout)
        .map_err(|_| SandboxError::NotRunning("start sandbox before cloning a project".into()))?;
    if let (Some(live_gen), Some(expected_gen)) = (reply.generation, state.active_generation)
        && live_gen != expected_gen
    {
        return Err(SandboxError::Config("sandbox generation changed; refusing clone".into()));
    }
    let ep = reply
        .endpoint()
        .ok_or_else(|| SandboxError::NotRunning("sandbox VM is not ready for project cloning".into()))?;
    let live_fp = derive_key_fingerprint(&ep.public_key)?;
    if ep.public_key != persisted.public_key || live_fp != persisted.fingerprint {
        return Err(SandboxError::Config(
            "refusing to clone into sandbox with unverified device key; use Reset disk".into(),
        ));
    }
    Ok(persisted)
}
