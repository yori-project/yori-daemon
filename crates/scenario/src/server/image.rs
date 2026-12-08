//! The sshd image, built once per host from `fixtures/sshd` and tagged with a
//! hash of what it was built from, so the next run finds it.

use super::container::{docker, prefix};
use super::{DOCKER_WAIT, hex};
use crate::paths;
use anyhow::{Context as _, Result, anyhow};
use sha2::{Digest as _, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

const BUILD_WAIT: Duration = Duration::from_secs(300);

/// The sshd fixtures (`fixtures/sshd`), compiled in: a published core finds
/// no file by its workspace's layout.
const SSHD_CONFIG: &str = include_str!("../../fixtures/sshd/sshd_config");
const DOCKERFILE: &str = include_str!("../../fixtures/sshd/Dockerfile");
const DOCKERFILE_HOST: &str = include_str!("../../fixtures/sshd/Dockerfile.host");
const START: &str = include_str!("../../fixtures/sshd/start");

/// The image's tag, built if this host hasn't got it yet. Once per process;
/// a lock beside its build folder keeps two processes from building it at
/// once.
pub(super) async fn image() -> Result<String> {
    static IMAGE: tokio::sync::OnceCell<std::result::Result<String, String>> = tokio::sync::OnceCell::const_new();
    let made = IMAGE.get_or_init(|| async { build_image().await.map_err(|e| format!("{e:#}")) }).await;
    made.clone().map_err(|e| anyhow!("{e}"))
}

async fn build_image() -> Result<String> {
    let dir = paths::target_dir().join("scenario-builds").join("sshd-image");
    let staging = dir.clone();
    // Copying and hashing files, and the lock: off the async threads.
    let (lock, tag, context) = tokio::task::spawn_blocking(move || -> Result<(std::fs::File, String, PathBuf)> {
        std::fs::create_dir_all(&staging)?;
        let lock = std::fs::File::create(staging.join("lock"))?;
        lock.lock()?;
        let context = staging.join("context");
        let _ = std::fs::remove_dir_all(&context);
        stage(&context)?;
        let tag = format!("{}sshd:{}", prefix(), &hash_dir(&context)?[..16]);
        Ok((lock, tag, context))
    })
    .await??;
    if docker(&["image", "inspect", "--format", "{{.Id}}", &tag], DOCKER_WAIT).await.is_err() {
        let context = context.display().to_string();
        docker(&["build", "--quiet", "--tag", &tag, &context], BUILD_WAIT)
            .await
            .context("building the SSH server's image (fixtures/sshd)")?;
    }
    drop(lock);
    Ok(tag)
}

/// The image's build context in `context`: the host's own OpenSSH server
/// where it has one (nothing then comes from the network), else the
/// Dockerfile that installs Alpine's.
fn stage(context: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(context)?;
    let mut config = SSHD_CONFIG.to_string();
    let host = host_sshd();
    let dockerfile = if host.is_some() { DOCKERFILE_HOST } else { DOCKERFILE };
    std::fs::write(context.join("Dockerfile"), dockerfile)?;
    std::fs::write(context.join("start"), START)?;
    std::fs::set_permissions(context.join("start"), std::fs::Permissions::from_mode(0o755))?;
    if let Some(programs) = host {
        config.push_str(&bundle(context, &programs)?);
    }
    std::fs::write(context.join("sshd_config"), config)?;
    Ok(())
}

/// The host's OpenSSH server programs, by name, if it has them: `sshd`,
/// and `sshd-session` and `sshd-auth` where its version splits them out.
/// Linux only: elsewhere they couldn't run in a Linux container.
fn host_sshd() -> Option<Vec<(&'static str, PathBuf)>> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let sshd = PathBuf::from("/usr/sbin/sshd");
    if !sshd.is_file() {
        return None;
    }
    let mut found = vec![("sshd", sshd)];
    for name in ["sshd-session", "sshd-auth"] {
        let at = ["/usr/lib/openssh", "/usr/libexec/openssh", "/usr/libexec", "/usr/lib/ssh"]
            .iter()
            .map(|d| Path::new(d).join(name))
            .find(|p| p.is_file());
        if let Some(at) = at {
            found.push((name, at));
        }
    }
    Some(found)
}

/// Copy the host's sshd programs into `context/opt/yori-sshd`, with every
/// library they load and the host's loader, and a wrapper for each that
/// runs it through that loader. Returns the sshd_config lines that point
/// sshd at the wrappers.
fn bundle(context: &Path, programs: &[(&'static str, PathBuf)]) -> Result<String> {
    use std::os::unix::fs::PermissionsExt as _;
    let opt = context.join("opt/yori-sshd");
    for sub in ["bin", "real", "lib"] {
        std::fs::create_dir_all(opt.join(sub))?;
    }
    let mut loader = None;
    let mut libs = std::collections::BTreeSet::new();
    for (name, path) in programs {
        std::fs::copy(path, opt.join("real").join(name))?;
        let out = std::process::Command::new("ldd").arg(path).output().context("running ldd")?;
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let line = line.trim();
            // `libc.so.6 => /lib/x86_64-linux-gnu/libc.so.6 (0x…)`, and the
            // loader alone: `/lib64/ld-linux-x86-64.so.2 (0x…)`.
            let path = match line.split_once(" => ") {
                Some((_, rest)) => rest.split(' ').next().unwrap_or_default(),
                None => line.split(' ').next().unwrap_or_default(),
            };
            if !path.starts_with('/') {
                continue;
            }
            if Path::new(path).file_name().is_some_and(|n| n.to_string_lossy().starts_with("ld-linux")) {
                loader = Some(PathBuf::from(path));
            } else {
                libs.insert(PathBuf::from(path));
            }
        }
    }
    let loader = loader.context("ldd named no loader for the host's sshd")?;
    let loader_name = loader.file_name().context("the loader has no name")?.to_string_lossy().into_owned();
    std::fs::copy(&loader, opt.join("lib").join(&loader_name))?;
    for lib in &libs {
        let name = lib.file_name().context("a library has no name")?;
        std::fs::copy(lib, opt.join("lib").join(name))?;
    }
    let mut lines = String::from("# This host's own OpenSSH server, through its loader (Dockerfile.host).\n");
    for (name, _) in programs {
        let wrapper = format!(
            "#!/bin/sh\nexec /opt/yori-sshd/lib/{loader_name} --library-path /opt/yori-sshd/lib \
             --argv0 /opt/yori-sshd/bin/{name} /opt/yori-sshd/real/{name} \"$@\"\n"
        );
        let at = opt.join("bin").join(name);
        std::fs::write(&at, wrapper)?;
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755))?;
        match *name {
            "sshd-session" => lines.push_str("SshdSessionPath /opt/yori-sshd/bin/sshd-session\n"),
            "sshd-auth" => lines.push_str("SshdAuthPath /opt/yori-sshd/bin/sshd-auth\n"),
            _ => {}
        }
    }
    Ok(lines)
}

/// A hash of every file under `dir` (paths and contents, in order).
fn hash_dir(dir: &Path) -> Result<String> {
    let mut files = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d)? {
            let p = entry?.path();
            if p.is_dir() { todo.push(p) } else { files.push(p) }
        }
    }
    files.sort();
    let mut h = Sha256::new();
    for f in files {
        h.update(f.strip_prefix(dir).unwrap_or(&f).to_string_lossy().as_bytes());
        h.update([0]);
        h.update(std::fs::read(&f)?);
    }
    Ok(hex(&h.finalize()))
}
