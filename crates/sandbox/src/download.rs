//! On-demand signed base Linux ARM64 sandbox image installer.
//!
//! Downloads `manifest.json` + `manifest.json.minisig`, authenticates the
//! manifest with Yori's built-in minisign release key BEFORE downloading any
//! payload, verifies each file's exact SHA-256 digest in a private staging
//! directory, and atomically moves the verified files into place.

use crate::image::{
    BaseImageLayout, IMAGE_MANIFEST_FILE, IMAGE_MANIFEST_SIG_FILE, ImageManifest, MANIFEST_COMMENT_PREFIX,
    VerifiedImageSnapshot, sha256_file,
};
pub(crate) use crate::image_publish::{ImageCacheLock, acquire_image_cache_lock, recover_interrupted_image_publish};
use crate::image_publish::{create_unique_staging_dir, ensure_safe_image_target, publish_staging_dir};
use crate::mounts::is_safe_guest_name;
use crate::provider::{SandboxError, SandboxProgress};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use ureq::tls::{Certificate, RootCerts, TlsConfig};

/// Default release base URL where signed sandbox base images are published
/// (built and signed by `.github/workflows/sandbox-image.yml`).
pub const DEFAULT_IMAGE_BASE_URL: &str = "https://github.com/yori-project/yori/releases/download/sandbox-image-v2";
/// Optional override base URL for signed sandbox image downloads.
pub const IMAGE_BASE_URL_ENV: &str = "YORI_SANDBOX_IMAGE_URL";

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_PAYLOAD_BYTES: u64 = 4 * 1024 * 1024 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const READ_SLICE_TIMEOUT: Duration = Duration::from_secs(2);
const IDLE_STALL_TIMEOUT: Duration = Duration::from_secs(60);
const BODY_TIMEOUT: Duration = Duration::from_secs(30 * 60);

struct DownloadCtx<'a> {
    agent: &'a ureq::Agent,
    base: &'a str,
    cancelled: &'a AtomicBool,
    on_progress: &'a mut dyn FnMut(SandboxProgress),
}

struct VerifiedManifest {
    manifest: ImageManifest,
    raw_manifest: Vec<u8>,
    raw_sig: Vec<u8>,
}

const PROGRESS_STEP_BYTES: u64 = 2 * 1024 * 1024;
const PROGRESS_STEP_TIME: Duration = Duration::from_millis(200);

/// Download, authenticate (minisign + SHA-256), and install the Linux ARM64
/// base image into `image_dir`.
pub fn download_signed_image(image_dir: &Path) -> Result<BaseImageLayout, SandboxError> {
    download_signed_image_with_progress(image_dir, &mut |_| {})
}

/// Download, authenticate (minisign + SHA-256), and install the Linux ARM64
/// base image into `image_dir`, emitting live progress updates.
pub fn download_signed_image_with_progress(
    image_dir: &Path,
    on_progress: &mut dyn FnMut(SandboxProgress),
) -> Result<BaseImageLayout, SandboxError> {
    let never = AtomicBool::new(false);
    download_signed_image_cancellable(image_dir, &never, on_progress)
}

/// Cancellable variant used by the daemon so shutdown or handover immediately
/// aborts in-flight image downloads before publishing.
pub(crate) fn download_signed_image_cancellable(
    image_dir: &Path,
    cancelled: &AtomicBool,
    on_progress: &mut dyn FnMut(SandboxProgress),
) -> Result<BaseImageLayout, SandboxError> {
    let lock = acquire_image_cache_lock(image_dir, cancelled)?;
    // Repair and explicit installs always require a v0.3.0+ telemetry/key-retirement image.
    download_signed_image_locked(image_dir, cancelled, on_progress, &lock, true).map(|s| s.layout)
}

pub(crate) fn download_signed_image_locked(
    image_dir: &Path,
    cancelled: &AtomicBool,
    on_progress: &mut dyn FnMut(SandboxProgress),
    lock: &ImageCacheLock,
    require_telemetry: bool,
) -> Result<VerifiedImageSnapshot, SandboxError> {
    check_cancelled(cancelled)?;
    recover_interrupted_image_publish(image_dir, lock);
    let base = std::env::var(IMAGE_BASE_URL_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_IMAGE_BASE_URL.to_string());
    let base = base.trim_end_matches('/');
    ensure_safe_image_target(image_dir)?;
    let agent = build_https_agent();
    on_progress(SandboxProgress::indeterminate("Checking signed sandbox image manifest…"));
    let verified = fetch_verified_manifest(&agent, base, cancelled, require_telemetry)?;
    check_cancelled(cancelled)?;

    let staging = create_unique_staging_dir(image_dir, lock)?;

    let mut ctx = DownloadCtx { agent: &agent, base, cancelled, on_progress };
    let res = stage_and_publish(&mut ctx, &verified, &staging, image_dir, lock);
    if res.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    res
}

fn check_cancelled(cancelled: &AtomicBool) -> Result<(), SandboxError> {
    (!cancelled.load(Ordering::SeqCst))
        .then_some(())
        .ok_or_else(|| SandboxError::HelperFailed("sandbox operation cancelled because daemon is stopping".into()))
}

fn fetch_verified_manifest(
    agent: &ureq::Agent,
    base: &str,
    cancelled: &AtomicBool,
    require_telemetry: bool,
) -> Result<VerifiedManifest, SandboxError> {
    let raw_manifest = fetch_bytes(agent, &format!("{base}/{IMAGE_MANIFEST_FILE}"), MAX_MANIFEST_BYTES, cancelled)?;
    let raw_sig = fetch_bytes(agent, &format!("{base}/{IMAGE_MANIFEST_SIG_FILE}"), MAX_MANIFEST_BYTES, cancelled)?;
    let sig_text = std::str::from_utf8(&raw_sig)
        .map_err(|_| SandboxError::ImageCorrupt("sandbox manifest signature is not UTF-8".into()))?;

    let key = yori_release::built_in_key()
        .map_err(|e| SandboxError::ImageCorrupt(format!("release signing key unavailable: {e}")))?;
    let comment = yori_release::verify_detached(&key, &raw_manifest, sig_text)
        .map_err(|e| SandboxError::ImageCorrupt(format!("manifest signature check failed: {e}")))?;
    if !comment.starts_with(MANIFEST_COMMENT_PREFIX) {
        return Err(SandboxError::ImageCorrupt("manifest signature has unexpected trusted comment".into()));
    }
    let manifest = parse_and_validate_manifest(&raw_manifest, require_telemetry)?;
    Ok(VerifiedManifest { manifest, raw_manifest, raw_sig })
}

pub(crate) fn parse_and_validate_manifest(
    raw_manifest: &[u8],
    require_telemetry: bool,
) -> Result<ImageManifest, SandboxError> {
    let manifest: ImageManifest = serde_json::from_slice(raw_manifest)
        .map_err(|e| SandboxError::ImageCorrupt(format!("invalid signed image manifest: {e}")))?;
    if manifest.arch != "aarch64" {
        return Err(SandboxError::ImageCorrupt(format!("unexpected manifest arch '{}'", manifest.arch)));
    }
    if !crate::image::base_image_is_current(&manifest.version) {
        return Err(SandboxError::ImageCorrupt(format!(
            "signed image version {} is older than minimum required {}",
            manifest.version,
            crate::image::MIN_BASE_IMAGE_VERSION
        )));
    }
    if require_telemetry && !crate::image::base_image_supports_balloon_telemetry(&manifest.version) {
        return Err(SandboxError::ImageCorrupt(format!(
            "signed image version {} does not support v0.3.0 dynamic memory telemetry (requires 0.3.0+)",
            manifest.version
        )));
    }
    for name in [&manifest.kernel, &manifest.initrd, &manifest.rootfs] {
        if !is_safe_guest_name(name) {
            return Err(SandboxError::ImageCorrupt(format!("unsafe manifest file name '{name}'")));
        }
    }
    Ok(manifest)
}

fn stage_and_publish(
    ctx: &mut DownloadCtx<'_>,
    verified: &VerifiedManifest,
    staging: &Path,
    image_dir: &Path,
    lock: &ImageCacheLock,
) -> Result<VerifiedImageSnapshot, SandboxError> {
    let m = &verified.manifest;
    let items = [
        ("Linux kernel", &m.kernel, &m.kernel_sha256),
        ("initramfs", &m.initrd, &m.initrd_sha256),
        ("Linux system image", &m.rootfs, &m.rootfs_sha256),
    ];
    for (label, name, expected_sha) in items {
        let url = format!("{}/{name}", ctx.base);
        download_verified_file(ctx, &url, &staging.join(name), expected_sha, label)?;
    }
    (ctx.on_progress)(SandboxProgress::indeterminate("Installing verified sandbox image…"));
    write_synced_file(&staging.join(IMAGE_MANIFEST_FILE), &verified.raw_manifest, "manifest")?;
    write_synced_file(&staging.join(IMAGE_MANIFEST_SIG_FILE), &verified.raw_sig, "manifest signature")?;
    crate::config::sync_dir(staging)?;
    check_cancelled(ctx.cancelled)?;
    publish_staging_dir(staging, image_dir, lock)
}

fn write_synced_file(path: &Path, bytes: &[u8], label: &str) -> Result<(), SandboxError> {
    let mut file = File::create(path).map_err(|e| SandboxError::Io(format!("create {label}: {e}")))?;
    file.write_all(bytes).map_err(|e| SandboxError::Io(format!("write {label}: {e}")))?;
    file.sync_all().map_err(|e| SandboxError::Io(format!("sync {label}: {e}")))
}

fn download_verified_file(
    ctx: &mut DownloadCtx<'_>,
    url: &str,
    dst: &Path,
    expected_sha: &str,
    label: &str,
) -> Result<(), SandboxError> {
    fetch_to_file(ctx, url, dst, label)?;
    (ctx.on_progress)(SandboxProgress::indeterminate(format!("Verifying {label} checksum…")));
    let actual = sha256_file(dst).map_err(|e| SandboxError::Io(format!("hash {}: {e}", dst.display())))?;
    if !actual.eq_ignore_ascii_case(expected_sha) {
        return Err(SandboxError::ImageCorrupt(format!(
            "downloaded {} digest mismatch: expected {expected_sha}, got {actual}",
            dst.display()
        )));
    }
    Ok(())
}

fn build_https_agent() -> ureq::Agent {
    let roots = rustls_native_certs::load_native_certs();
    let certificates = roots.certs.iter().map(|der| Certificate::from_der(der).to_owned());
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::from(certificates))
        .unversioned_rustls_crypto_provider(rustls::crypto::ring::default_provider().into())
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .max_redirects(5)
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(CONNECT_TIMEOUT))
        .timeout_per_read(Some(READ_SLICE_TIMEOUT))
        .timeout_recv_body(Some(BODY_TIMEOUT))
        .build()
        .into()
}

fn is_per_read_timeout(err: &std::io::Error) -> bool {
    matches!(err.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock)
        || matches!(
            err.get_ref().and_then(|e| e.downcast_ref::<ureq::Error>()),
            Some(ureq::Error::Timeout(ureq::Timeout::PerRead))
        )
}

fn read_chunk_cancellable(
    reader: &mut dyn Read,
    buf: &mut [u8],
    cancelled: &AtomicBool,
    url: &str,
) -> Result<usize, SandboxError> {
    let mut stalled_since: Option<Instant> = None;
    loop {
        check_cancelled(cancelled)?;
        match reader.read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if is_per_read_timeout(&e) => {
                check_cancelled(cancelled)?;
                let started = *stalled_since.get_or_insert_with(Instant::now);
                if started.elapsed() >= IDLE_STALL_TIMEOUT {
                    return Err(SandboxError::ImageMissing(format!("read {url} stalled: {e}")));
                }
            }
            Err(e) => return Err(SandboxError::ImageMissing(format!("read {url}: {e}"))),
        }
    }
}

fn fetch_bytes(
    agent: &ureq::Agent,
    url: &str,
    max_bytes: u64,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, SandboxError> {
    check_cancelled(cancelled)?;
    let mut resp =
        agent.get(url).call().map_err(|e| SandboxError::ImageMissing(format!("download {url} failed: {e}")))?;
    let mut reader = resp.body_mut().as_reader();
    let mut out = Vec::new();
    let mut buf = [0u8; 8 * 1024];
    loop {
        let n = read_chunk_cancellable(&mut reader, &mut buf, cancelled, url)?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() as u64 > max_bytes {
            return Err(SandboxError::ImageCorrupt(format!("{url} exceeded size limit")));
        }
    }
    Ok(out)
}

fn fetch_to_file(ctx: &mut DownloadCtx<'_>, url: &str, dest: &Path, label: &str) -> Result<(), SandboxError> {
    check_cancelled(ctx.cancelled)?;
    let mut resp =
        ctx.agent.get(url).call().map_err(|e| SandboxError::ImageMissing(format!("download {url} failed: {e}")))?;
    let expected =
        resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<u64>().ok());
    (ctx.on_progress)(SandboxProgress::download_step(label, 0, expected));
    let mut out = File::create(dest).map_err(|e| SandboxError::Io(format!("create {}: {e}", dest.display())))?;
    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; 64 * 1024];
    let (mut total, mut last_bytes, mut last_emit) = (0u64, 0u64, Instant::now());
    loop {
        let n = read_chunk_cancellable(&mut reader, &mut buf, ctx.cancelled, url)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_PAYLOAD_BYTES {
            return Err(SandboxError::ImageCorrupt(format!("{url} exceeded size limit")));
        }
        out.write_all(&buf[..n]).map_err(|e| SandboxError::Io(format!("write {}: {e}", dest.display())))?;
        if total.saturating_sub(last_bytes) >= PROGRESS_STEP_BYTES || last_emit.elapsed() >= PROGRESS_STEP_TIME {
            last_bytes = total;
            last_emit = Instant::now();
            (ctx.on_progress)(SandboxProgress::download_step(label, total, expected));
        }
    }
    (ctx.on_progress)(SandboxProgress::download_step(label, total, expected.or(Some(total))));
    out.sync_all().map_err(|e| SandboxError::Io(format!("sync {}: {e}", dest.display())))
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
