//! What a machine's home holds of chat, as a
//! scenario checks it: the home's clients keep their chat key and what
//! they kept in its chat folder (`chat/`); everything else under the home
//! is the daemon's, which must hold no message in the clear and no chat
//! key. And the time a home's client noted a session's end, set back as
//! if days had passed (no run waits 30 days).

use crate::machine::Machine;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};

/// How many bytes of `chat/key` are its secret.
const SECRET_LEN: usize = 32;

/// A day, in milliseconds.
const DAY_MS: u64 = 86_400_000;

impl Machine {
    /// The short fingerprint of this machine's device key (`4f2c…a91e`):
    /// how a chat names its device to anyone who has no name for it.
    pub fn fingerprint_short(&self) -> Result<String> {
        Ok(self.device_key()?.public().fingerprint().short())
    }

    /// The id of this machine's session `name` (`#9e3779b97f4a7c15`), as
    /// `yori ls` lists it: what a chat is kept by, and named by once its
    /// session ended.
    pub async fn session_id(&self, name: &str) -> Result<String> {
        let listed = self.yori(&["ls"], std::time::Duration::from_secs(30)).await?;
        let line = listed.stdout.lines().find(|line| line.split('\t').next() == Some(name));
        let id = line.and_then(|line| line.split('\t').next_back()).filter(|id| id.starts_with('#'));
        id.map(String::from).with_context(|| format!("`yori ls` lists no session {name}:\n{}", listed.stdout))
    }

    /// The secret of the chat key this home's clients made, if one did.
    pub fn chat_key_secret(&self) -> Result<Option<Vec<u8>>> {
        let file = self.home().join("chat/key");
        if !file.exists() {
            return Ok(None);
        }
        let bytes = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
        Ok(Some(bytes.get(..SECRET_LEN).context("a chat key file too short")?.to_vec()))
    }

    /// Nothing the daemon keeps here (everything under the home but its
    /// clients' chat folder) holds any of `needles`.
    pub fn daemon_keeps_none_of(&self, needles: &[Vec<u8>]) -> Result<()> {
        let home = self.home();
        for file in files_under(home, &home.join("chat"))? {
            let Ok(bytes) = std::fs::read(&file) else { continue };
            for needle in needles {
                if bytes.windows(needle.len()).any(|window| window == needle.as_slice()) {
                    bail!("{} holds {:?}", file.display(), String::from_utf8_lossy(needle));
                }
            }
        }
        Ok(())
    }

    /// Whether the daemon keeps anything of a chat it relays
    /// (`state/chat-relay/`).
    pub fn relays_a_chat(&self) -> bool {
        self.home().join("state/chat-relay").read_dir().is_ok_and(|mut entries| entries.next().is_some())
    }

    /// Each session this home's clients know ended is set back `days`
    /// days, as if they had passed since.
    pub fn chat_sessions_ended_days_ago(&self, days: u64) -> Result<()> {
        let machines = self.home().join("chat/machines");
        let ended: Vec<PathBuf> = files_under(&machines, Path::new(""))?
            .into_iter()
            .filter(|file| file.file_name().is_some_and(|name| name == "gone"))
            .collect();
        if ended.is_empty() {
            bail!("{}'s home knows of no session that ended", self.name());
        }
        for file in ended {
            let bytes: [u8; 8] =
                std::fs::read(&file)?.try_into().map_err(|_| anyhow::anyhow!("{} isn't a time", file.display()))?;
            let earlier = u64::from_be_bytes(bytes).saturating_sub(days * DAY_MS);
            std::fs::write(&file, earlier.to_be_bytes()).with_context(|| format!("writing {}", file.display()))?;
        }
        Ok(())
    }

    /// The files this home's clients keep of what was said (`kept/`).
    pub fn kept_chat_files(&self) -> Result<Vec<PathBuf>> {
        let machines = self.home().join("chat/machines");
        let all = files_under(&machines, Path::new(""))?;
        Ok(all.into_iter().filter(|file| file.components().any(|part| part.as_os_str() == "kept")).collect())
    }

    /// Nothing this home's clients keep of what was said holds any of
    /// `texts`.
    pub fn keeps_none_of_the_chat(&self, texts: &[&str]) -> Result<()> {
        for file in self.kept_chat_files()? {
            let bytes = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
            if let Some(text) = texts.iter().find(|text| bytes.windows(text.len()).any(|w| w == text.as_bytes())) {
                bail!("{} holds {text:?}", file.display());
            }
        }
        Ok(())
    }
}

/// Every file under `folder`, but under `except`.
fn files_under(folder: &Path, except: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else { return Ok(files) };
    for entry in entries {
        let path = entry?.path();
        if path == except {
            continue;
        }
        match std::fs::symlink_metadata(&path)?.file_type() {
            kind if kind.is_dir() => files.extend(files_under(&path, except)?),
            kind if kind.is_file() => files.push(path),
            _ => {}
        }
    }
    Ok(files)
}
