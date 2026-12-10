//! This machine's relay key: the key its
//! chat relay signs its requests to remove a device with, and nothing
//! else. Made once for a home and kept beside `device.key`, as private as
//! it is (0600, never read through a symlink, never logged), and outside
//! `chat/`, the folder of a home's own chat keys, which no daemon opens. It
//! opens no message: whoever reads it can ask a chat's devices to remove one,
//! which shows to all of them as this machine's doing.

use super::disk::{Disk, Read};
use super::session_chat::Keys;
use std::path::Path;
use std::sync::Arc;
use yori_chat::{RelayKey, SECRET_LEN};
use yori_net::{DeviceKey, Secret};

/// The relay key's file in a home: the key's 32 secret bytes.
pub(crate) const KEY_FILE: &str = "chat-relay.key";

/// The home's relay key, through `disk`: read, or made and written if it
/// has none. With no home, one that lasts as long as the daemon. `Err`
/// says why the home has none that can be used, and never anything of what
/// the file holds: the file is left as it is.
pub(super) fn load_or_make(home: Option<(&Path, &dyn Disk)>) -> Result<RelayKey, String> {
    let Some((home, disk)) = home else { return RelayKey::generate().map_err(|e| e.to_string()) };
    // What a write that died left: it may hold a key that was never the home's.
    clean_temps(disk, home);
    let path = home.join(KEY_FILE);
    // Read; if there is none, make one; if one appeared meanwhile, read that.
    for _ in 0..2 {
        match disk.read(&path, SECRET_LEN as u64) {
            Read::Bytes(bytes) => return read(bytes),
            Read::Unreadable(why) | Read::NoFile(why) => return Err(format!("{KEY_FILE} can't be read: {why}")),
            Read::Missing => {
                let key = RelayKey::generate().map_err(|e| e.to_string())?;
                match write_new(disk, &path, key.secret().expose()) {
                    Ok(true) => return Ok(key),
                    Ok(false) => {}
                    Err(e) => return Err(format!("{KEY_FILE} couldn't be written: {e}")),
                }
            }
        }
    }
    Err(format!("{KEY_FILE} exists but can't be read"))
}

/// `bytes` as the new file `path`, lasting: a temp file written and synced,
/// linked to `path`, which fails if something has that name (a rename
/// would replace it), then its folder synced. Whether it was written.
pub(super) fn write_new(disk: &dyn Disk, path: &Path, bytes: &[u8]) -> std::io::Result<bool> {
    let temp = path.with_file_name(format!(".{KEY_FILE}.{}.tmp", std::process::id()));
    let linked = disk.write_synced(&temp, bytes).and_then(|()| disk.link(&temp, path));
    let _ = disk.remove(&temp);
    match linked {
        Ok(()) => disk.sync_dir(home_of(path)).map(|()| true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Remove the temp files of relay keys whose writer is gone, best effort:
/// what is left is tried again at the next start.
fn clean_temps(disk: &dyn Disk, home: &Path) {
    let Ok(entries) = disk.list(home) else { return };
    let ours = |name: &str| name.starts_with(&format!(".{KEY_FILE}.")) && crate::state::is_stale_temp(name);
    for entry in entries.iter().filter(|entry| ours(&entry.name)) {
        let _ = disk.remove(&home.join(&entry.name));
    }
}

fn home_of(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

fn read(bytes: Vec<u8>) -> Result<RelayKey, String> {
    let secret: [u8; SECRET_LEN] =
        bytes.try_into().map_err(|_| format!("{KEY_FILE} isn't a relay key: it isn't {SECRET_LEN} bytes"))?;
    RelayKey::from_secret(&Secret::new(secret)).map_err(|e| format!("{KEY_FILE} can't be used: {e}"))
}

/// `key` as the relay key of the machine `device_key` names.
pub(super) fn bound(key: RelayKey, device_key: &DeviceKey) -> Arc<Keys> {
    let identity = key.bind(device_key);
    Arc::new(Keys { key, identity })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_relay::disk::OnDisk;
    use crate::worktrees::scratch::Scratch;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn a_home_keeps_one_relay_key_private_and_reads_it_back() {
        let scratch = Scratch::new();
        let made = load_or_make(Some((scratch.path(), &OnDisk))).unwrap();
        let file = scratch.path().join(KEY_FILE);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let again = load_or_make(Some((scratch.path(), &OnDisk))).unwrap();
        assert_eq!(again.public(), made.public());
        assert!(format!("{made:?}").contains("[secret]"));
    }

    #[test]
    fn a_relay_key_that_cant_be_used_is_left_as_it_is_and_said_without_its_bytes() {
        let scratch = Scratch::new();
        let file = scratch.path().join(KEY_FILE);
        std::fs::write(&file, b"too short").unwrap();
        let why = load_or_make(Some((scratch.path(), &OnDisk))).unwrap_err();
        assert!(why.contains("isn't 32 bytes") && !why.contains("too short"), "{why}");
        assert_eq!(std::fs::read(&file).unwrap(), b"too short");
    }

    #[test]
    fn a_daemon_with_no_home_has_a_relay_key_of_its_own() {
        let (one, other) = (load_or_make(None).unwrap(), load_or_make(None).unwrap());
        assert_ne!(one.public(), other.public());
    }
}
