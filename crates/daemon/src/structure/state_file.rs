//! The file, `state/structure.state`: what it keeps, read
//! and written atomically and privately within bounds, loaded on start,
//! saved on each change, and sealed for a handover.

use super::{FORMAT, MAX_FILE};
use crate::{Daemon, log};
use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use yori_proto::structure::{check_pins, check_structure};
use yori_proto::{Pinned, Tab, id_address};

/// What `state/structure.state` keeps.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// Each session's tabs, by the session's id, in the order sessions
    /// were started.
    pub sessions: Vec<(u64, Vec<Tab>)>,
    /// The machine's pins and groups.
    pub pins: Vec<Pinned>,
}

impl File {
    /// The sessions' tabs, by session.
    pub fn by_session(self) -> (BTreeMap<u64, Vec<Tab>>, Vec<Pinned>) {
        (self.sessions.into_iter().collect(), self.pins)
    }

    /// Only what is within bounds: a session's tabs or the pins that
    /// aren't (a file edited by hand, say) are left out, saying which.
    pub fn checked(self) -> (File, Vec<String>) {
        let mut problems = Vec::new();
        let sessions = self
            .sessions
            .into_iter()
            .filter(|(id, tabs)| match check_structure(tabs) {
                Ok(()) => true,
                Err(e) => {
                    problems.push(format!("session {}'s tabs are left out: {e}", id_address(*id)));
                    false
                }
            })
            .collect();
        let pins = match check_pins(&self.pins) {
            Ok(()) => self.pins,
            Err(e) => {
                problems.push(format!("the pins are left out: {e}"));
                Vec::new()
            }
        };
        (File { sessions, pins }, problems)
    }
}

/// `state/structure.state` in `home`.
pub fn file(home: &Path) -> PathBuf {
    home.join("state").join("structure.state")
}

/// What reading `structure.state` found.
#[derive(Debug)]
pub enum Loaded {
    /// None there: nothing kept yet.
    None,
    Read(File),
    /// A newer build's (its format): left alone, and nothing is written.
    TooNew(u32),
}

/// Read `structure.state` in `home`. One that can't be decoded is an
/// error (the caller moves it aside).
pub fn load(home: &Path) -> Result<Loaded> {
    let path = file(home);
    match std::fs::metadata(&path) {
        Ok(m) if m.len() > MAX_FILE => {
            bail!("{} is {} bytes, more than the {MAX_FILE} a daemon reads", path.display(), m.len())
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Loaded::None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    }
    let bytes = std::fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
    let Some((format, rest)) = bytes.split_first_chunk::<4>() else {
        bail!("{} is too short to have a format version", path.display());
    };
    let format = u32::from_be_bytes(*format);
    if format > FORMAT {
        return Ok(Loaded::TooNew(format));
    }
    let read: File = postcard::from_bytes(rest).with_context(|| format!("decoding {}", path.display()))?;
    Ok(Loaded::Read(read))
}

/// Write `structure.state` in `home`, atomically and privately. Refused
/// past [`MAX_FILE`].
pub fn save(home: &Path, kept: &File) -> Result<()> {
    let mut bytes = FORMAT.to_be_bytes().to_vec();
    bytes.extend(postcard::to_stdvec(kept).context("encoding the structure")?);
    if bytes.len() as u64 > MAX_FILE {
        bail!("the structure takes {} bytes, more than the {MAX_FILE} kept", bytes.len());
    }
    crate::state::write_atomic(&file(home), &bytes)
}

impl Daemon {
    /// On start: the structure the last daemon kept. One in a newer format
    /// is left alone (every edit refused, saying so); one that can't be
    /// read is moved aside, and sessions start with no structure.
    pub(crate) async fn load_structure(&self, home: &Path) {
        let reading = home.to_path_buf();
        let loaded = tokio::task::spawn_blocking(move || load(&reading)).await;
        match loaded.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(Loaded::None) => {}
            Ok(Loaded::Read(kept)) => {
                let (kept, problems) = kept.checked();
                for p in problems {
                    log!(self.config.log, "yori: {}: {p}", file(home).display());
                }
                self.sessions.lock().unwrap().kept_structure(kept);
            }
            Ok(Loaded::TooNew(format)) => {
                self.structure_left_alone.store(true, Ordering::SeqCst);
                // Told to members too: no path of this machine's in it.
                let why = format!(
                    "this machine's structure file is a newer build's (format {format}; this build reads \
                     {FORMAT}), so it is left as it is"
                );
                log!(
                    self.config.log,
                    "yori: {}: {why}; every session's tabs are shown side by side, read-only",
                    file(home).display()
                );
                self.sessions.lock().unwrap().structure_left_alone(why);
            }
            Err(e) => match crate::state::set_aside(&file(home)) {
                Ok(aside) => log!(
                    self.config.log,
                    "yori: the structure can't be read ({e:#}); moved it to {}, and sessions start with no tabs",
                    aside.display()
                ),
                Err(moving) => {
                    self.structure_left_alone.store(true, Ordering::SeqCst);
                    let why = "this machine's structure file can't be read, nor moved aside".to_string();
                    log!(
                        self.config.log,
                        "yori: the structure can't be read ({e:#}) nor moved aside ({moving:#}): {}",
                        file(home).display()
                    );
                    self.sessions.lock().unwrap().structure_left_alone(why);
                }
            },
        }
    }

    /// Write the structure file (off the async threads), unless this daemon
    /// has no home, has handed over, or the file is left alone. Changes
    /// that come while a write is waiting to start need none of their own:
    /// it writes the newest.
    pub(crate) fn save_structure(&self) {
        if self.config.home.is_none() || self.structure_left_alone.load(Ordering::SeqCst) {
            return;
        }
        if self.structure_due.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        // Under the sessions' lock (`on_structure`), so never waited for
        // here: a runtime that is shutting down simply doesn't write.
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn_blocking(move || {
                if let Some(d) = me.upgrade() {
                    d.structure_due.store(false, Ordering::SeqCst);
                    d.save_structure_now();
                }
            });
        } else {
            self.structure_due.store(false, Ordering::SeqCst);
        }
    }

    /// [`Daemon::save_structure`], now: one write at a time, of the newest.
    pub(crate) fn save_structure_now(&self) {
        let Some(home) = &self.config.home else { return };
        if self.structure_left_alone.load(Ordering::SeqCst) || self.structure_sealed.load(Ordering::SeqCst) {
            return;
        }
        let Some(_writing) = self.writes.begin() else { return };
        let _one = self.writing_structure.lock().unwrap();
        if self.structure_sealed.load(Ordering::SeqCst) {
            return;
        }
        let kept = self.sessions.lock().unwrap().structure_file();
        if let Err(e) = save(home, &kept) {
            log!(self.config.log, "yori: the structure couldn't be kept: {e:#}");
        }
    }

    /// A handing-over daemon writes the structure for the last time: the
    /// next daemon owns the file from now on. Edits are refused from the
    /// moment what is written is taken, under the sessions' lock, so an edit
    /// either is in the last write or is refused (never answered `Done` and
    /// lost).
    pub(crate) fn seal_structure(&self) {
        let writing = self.writes.begin();
        let _one = self.writing_structure.lock().unwrap();
        let kept = {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.seal_structure();
            sessions.structure_file()
        };
        let writes = !self.structure_left_alone.load(Ordering::SeqCst) && !self.structure_sealed.load(Ordering::SeqCst);
        if let (Some(home), true, Some(_)) = (&self.config.home, writes, &writing)
            && let Err(e) = save(home, &kept)
        {
            log!(self.config.log, "yori: the structure couldn't be kept: {e:#}");
        }
        self.structure_sealed.store(true, Ordering::SeqCst);
    }

    /// A handover that failed: this daemon takes edits and writes the
    /// structure again.
    pub(crate) fn unseal_structure(&self) {
        self.structure_sealed.store(false, Ordering::SeqCst);
        self.sessions.lock().unwrap().unseal_structure();
        self.save_structure();
    }
}
