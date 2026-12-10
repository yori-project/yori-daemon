//! The file beside a holder's socket that says the protocol major it
//! speaks: written by the holder before it listens, read by a daemon before
//! it says anything to it, and removed with the holder once it is gone.

use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use yori_proto::major::Major;

/// The protocol major a holder of this build speaks, and says in its
/// [`major_file`].
pub const THIS_MAJOR: Major = Major::One;

/// The file beside a holder's socket (`<pid>.major` beside `<pid>.sock`)
/// that says the protocol major it speaks, in decimal digits and a line's
/// end, written before it listens: how a daemon knows how to reach a
/// holder before saying anything to it. Whoever listens on the socket now
/// wrote it, so it goes before any record of the socket's terminals. A
/// holder of 0.1.1 or older writes none, so none means legacy. Never in
/// the socket's name, which 0.1.1's tools read as a pid.
pub fn major_file(socket: &Path) -> PathBuf {
    socket.with_extension("major")
}

/// Listen on `socket` as a holder of this build: [`major_file`] written
/// first, then the socket bound, both private (0600). A file left there
/// by an earlier holder that died is replaced.
pub fn listen(socket: &Path) -> Result<tokio::net::UnixListener> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let major = major_file(socket);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(&major)
        .with_context(|| format!("writing {}", major.display()))?;
    writeln!(file, "{}", THIS_MAJOR.number()).with_context(|| format!("writing {}", major.display()))?;
    let listener =
        tokio::net::UnixListener::bind(socket).with_context(|| format!("opening the socket {}", socket.display()))?;
    std::fs::set_permissions(socket, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

/// The protocol major [`major_file`] says the holder on `socket` speaks:
/// `None` if there is no such file (a holder of legacy). One that can't be
/// read, or doesn't hold a major, is an error.
pub async fn read_major(socket: &Path) -> Result<Option<u8>> {
    let path = major_file(socket);
    let text = match tokio::fs::read_to_string(&path).await {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let major = text.trim().parse().with_context(|| format!("{} holds no major", path.display()))?;
    Ok(Some(major))
}

/// Remove the socket of a holder that is gone (nobody listens on it), and
/// its [`major_file`] if that is no newer than the socket: a holder that
/// took the dead one's pid writes its file before it listens, and keeps
/// it. With no socket left to compare, the file stays until a daemon
/// starts ([`remove_strays`]).
pub fn remove_dead(socket: &Path) {
    let socket_made = modified(socket);
    let _ = std::fs::remove_file(socket);
    let major = major_file(socket);
    if modified(&major).is_some_and(|made| socket_made.is_some_and(|socket_made| made <= socket_made)) {
        let _ = std::fs::remove_file(major);
    }
}

/// Remove each [`major_file`] among `entries` (a holders folder's) with no
/// socket beside it: its holder is gone, or never listened.
pub fn remove_strays(entries: &[PathBuf]) {
    let strays = entries.iter().filter(|p| p.extension().is_some_and(|x| x == "major"));
    for major in strays.filter(|p| !entries.contains(&p.with_extension("sock"))) {
        let _ = std::fs::remove_file(major);
    }
}

/// When `path` (not what it links to) was last changed, if it is there.
fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::symlink_metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests;
