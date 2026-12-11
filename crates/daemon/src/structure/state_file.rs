//! The file, `state/structure.state`: what it keeps, read
//! and written atomically and privately within bounds, loaded on start,
//! saved on each change, and sealed for a handover.

use super::body::{self, KeptStructure, Read, StructureFile};
use super::{FORMAT, MAX_FILE, format_1};
use crate::file_body::say_replaced;
use crate::{Daemon, log};
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use yori_proto::keeping::{FileKind, Lies, NeedsFeatures, NotRead};
use yori_proto::{FileLeftAlone, LeftAlone};

/// `state/structure.state` in `home`.
pub fn file(home: &Path) -> PathBuf {
    home.join("state").join("structure.state")
}

/// The structure file as it lies on disk: 0.1.1's number and the file
/// major.
pub(crate) fn file_kind() -> FileKind {
    let at = |home: &Path| Ok(vec![file(home)]);
    body::schema().file_kind(format_1::FORMAT..=FORMAT, format_1::FORMAT + 1, Lies::Bare { at })
}

/// What reading `structure.state` found.
#[derive(Debug)]
pub enum Loaded {
    /// None there: nothing kept yet.
    None,
    /// At this release's file major.
    Read(Read),
    /// At 0.1.1's number, read as this file major's body would be:
    /// written at this release's file major before the daemon answers
    /// anyone.
    Legacy(Read),
    /// A newer file major (its number): left alone, and nothing is written.
    TooNew(u32),
    /// It needs features this release lacks: left alone, and nothing is
    /// written.
    NeedsFeatures(NeedsFeatures),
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
    decode(u32::from_be_bytes(*format), rest).with_context(|| format!("decoding {}", path.display()))
}

/// A body, `bytes`, after its number, `format`.
fn decode(format: u32, bytes: &[u8]) -> Result<Loaded> {
    if format > FORMAT {
        return Ok(Loaded::TooNew(format));
    }
    if format == format_1::FORMAT {
        return Ok(Loaded::Legacy(format_1::read(bytes)?));
    }
    if format != FORMAT {
        bail!("no release writes a structure file at format {format}");
    }
    match body::read(bytes) {
        Ok(read) => Ok(Loaded::Read(read)),
        Err(NotRead::NeedsFeatures(needs)) => Ok(Loaded::NeedsFeatures(needs)),
        Err(malformed) => Err(malformed.into()),
    }
}

/// Write `structure.state` in `home`, atomically and privately, carrying
/// what the file read had that this release doesn't understand (`kept`;
/// none for a file this daemon didn't read at its file major). Refused
/// past [`MAX_FILE`]. Returns what the file written holds that this
/// release doesn't understand (all the next write carries), and each item
/// kept whole that one of this release's at its key replaced.
pub fn save(home: &Path, structure: &StructureFile, kept: Option<&KeptStructure>) -> Result<body::Written> {
    let written = body::write(structure, kept).context("encoding the structure")?;
    let mut bytes = FORMAT.to_be_bytes().to_vec();
    bytes.extend(&written.bytes);
    if bytes.len() as u64 > MAX_FILE {
        bail!("the structure takes {} bytes, more than the {MAX_FILE} kept", bytes.len());
    }
    crate::state::write_atomic(&file(home), &bytes)?;
    Ok(written)
}

impl Daemon {
    /// On start: the structure the last daemon kept. One at 0.1.1's number
    /// is written at this release's file major before anything is
    /// answered; one of a newer file major or needing a feature this
    /// release lacks is left alone (every edit refused, saying so); one
    /// that can't be read is moved aside, and sessions start with no
    /// structure.
    pub(crate) async fn load_structure(&self, home: &Path) {
        let reading = home.to_path_buf();
        let loaded = tokio::task::spawn_blocking(move || load(&reading)).await;
        match loaded.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(Loaded::None) => {}
            Ok(Loaded::Read(read)) => self.kept_structure(home, read),
            Ok(Loaded::Legacy(read)) => {
                self.convert_structure(home, &read).await;
                self.kept_structure(home, read);
            }
            Ok(Loaded::TooNew(format)) => self.leave_structure_alone(home, LeftAlone::NewerMajor(format)),
            Ok(Loaded::NeedsFeatures(needs)) => self.leave_structure_alone(home, LeftAlone::Lacks(needs.lacking)),
            Err(e) => self.set_structure_aside(home, e),
        }
    }

    /// The structure `read` is the sessions' from now on, what it keeps
    /// unseen said in the log, and what it had that this release doesn't
    /// understand carried by every write.
    fn kept_structure(&self, home: &Path, read: Read) {
        let not_understood = read.kept.not_understood();
        if not_understood > 0 {
            let items = crate::file_body::not_understood_items(not_understood);
            log!(self.config.log, "yori: {} holds {items}: kept unseen", file(home).display());
        }
        for why in &read.unseen {
            log!(self.config.log, "yori: {}: {why}", file(home).display());
        }
        *self.state_files.structure.writing.lock().unwrap() = Some(read.kept);
        self.sessions.lock().unwrap().kept_structure(read.file);
    }

    /// A structure file read at 0.1.1's number, written at this release's
    /// file major now. A write that fails leaves the old file, read and
    /// converted again at the next start.
    async fn convert_structure(&self, home: &Path, read: &Read) {
        let writing = home.to_path_buf();
        let (structure, kept) = (read.file.clone(), read.kept.clone());
        let written = tokio::task::spawn_blocking(move || save(&writing, &structure, Some(&kept))).await;
        match written.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(written) => say_replaced(&self.config.log, "the structure", &written.replaced),
            Err(e) => log!(
                self.config.log,
                "yori: {}: read in 0.1.1's format, and couldn't be written in this release's ({e:#}); it is read and \
                 converted again at the next start",
                file(home).display()
            ),
        }
    }

    /// The structure file is left as it is, for `why`: never written, and
    /// every edit refused, saying so.
    fn leave_structure_alone(&self, home: &Path, why: LeftAlone) {
        self.state_files.structure.left_alone.store(true, Ordering::SeqCst);
        let why = match self.note_left_alone(FileLeftAlone { kind: body::kind(), why }) {
            LeftAlone::NewerMajor(format) => {
                format!("is a later release's (file major {format}; this release reads {FORMAT})")
            }
            LeftAlone::Lacks(lacking) => format!("needs features this release lacks ({})", lacking.join(", ")),
        };
        // Told to members too: no path of this machine's in it.
        let why = format!("this machine's structure file {why}, so it is left as it is");
        log!(
            self.config.log,
            "yori: {}: {why}; every session's tabs are shown side by side, read-only",
            file(home).display()
        );
        self.sessions.lock().unwrap().structure_left_alone(why);
    }

    /// A structure file that can't be read (`e`) is moved aside; if it
    /// can't be moved, it is left alone.
    fn set_structure_aside(&self, home: &Path, e: anyhow::Error) {
        match crate::state::set_aside(&file(home)) {
            Ok(aside) => {
                self.note_set_aside(&body::kind(), Some(&aside));
                log!(
                    self.config.log,
                    "yori: the structure can't be read ({e:#}); moved it to {}, and sessions start with no tabs",
                    aside.display()
                )
            }
            Err(moving) => {
                self.note_set_aside(&body::kind(), None);
                self.state_files.structure.left_alone.store(true, Ordering::SeqCst);
                let why = "this machine's structure file can't be read, nor moved aside".to_string();
                log!(
                    self.config.log,
                    "yori: the structure can't be read ({e:#}) nor moved aside ({moving:#}): {}",
                    file(home).display()
                );
                self.sessions.lock().unwrap().structure_left_alone(why);
            }
        }
    }

    /// Write the structure file (off the async threads), unless this daemon
    /// has no home, has handed over, or the file is left alone. Changes
    /// that come while a write is waiting to start need none of their own:
    /// it writes the newest.
    pub(crate) fn save_structure(&self) {
        if self.config.home.is_none() || self.state_files.structure.left_alone.load(Ordering::SeqCst) {
            return;
        }
        if self.state_files.structure.due.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        // Under the sessions' lock (`on_structure`), so never waited for
        // here: a runtime that is shutting down simply doesn't write.
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn_blocking(move || {
                if let Some(d) = me.upgrade() {
                    d.state_files.structure.due.store(false, Ordering::SeqCst);
                    d.save_structure_now();
                }
            });
        } else {
            self.state_files.structure.due.store(false, Ordering::SeqCst);
        }
    }

    /// [`Daemon::save_structure`], now: one write at a time, of the newest.
    pub(crate) fn save_structure_now(&self) {
        let Some(home) = &self.config.home else { return };
        if self.state_files.structure.left_alone.load(Ordering::SeqCst)
            || self.state_files.structure.sealed.load(Ordering::SeqCst)
        {
            return;
        }
        let Some(_writing) = self.writes.begin() else { return };
        let mut carried = self.state_files.structure.writing.lock().unwrap();
        if self.state_files.structure.sealed.load(Ordering::SeqCst) {
            return;
        }
        let (kept, mark) = self.sessions.lock().unwrap().structure_file();
        self.write_structure(home, &kept, mark, &mut carried);
    }

    /// Write `structure`, taken at `mark`, carrying `carried`: once it is
    /// written, what it holds is what the next write carries, and the
    /// sessions it dropped are forgotten.
    fn write_structure(&self, home: &Path, structure: &StructureFile, mark: u64, carried: &mut Option<KeptStructure>) {
        match save(home, structure, carried.as_ref()) {
            Ok(written) => {
                say_replaced(&self.config.log, "the structure", &written.replaced);
                *carried = Some(written.kept);
                self.sessions.lock().unwrap().structure_written(mark);
            }
            Err(e) => log!(self.config.log, "yori: the structure couldn't be kept: {e:#}"),
        }
    }

    /// A handing-over daemon writes the structure for the last time: the
    /// next daemon owns the file from now on. Edits are refused from the
    /// moment what is written is taken, under the sessions' lock, so an edit
    /// either is in the last write or is refused (never answered `Done` and
    /// lost).
    pub(crate) fn seal_structure(&self) {
        let writing = self.writes.begin();
        let mut carried = self.state_files.structure.writing.lock().unwrap();
        let (kept, mark) = {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.seal_structure();
            sessions.structure_file()
        };
        let writes = !self.state_files.structure.left_alone.load(Ordering::SeqCst)
            && !self.state_files.structure.sealed.load(Ordering::SeqCst);
        if let (Some(home), true, Some(_)) = (&self.config.home, writes, &writing) {
            self.write_structure(home, &kept, mark, &mut carried);
        }
        self.state_files.structure.sealed.store(true, Ordering::SeqCst);
    }

    /// A handover that failed: this daemon takes edits and writes the
    /// structure again.
    pub(crate) fn unseal_structure(&self) {
        self.state_files.structure.sealed.store(false, Ordering::SeqCst);
        self.sessions.lock().unwrap().unseal_structure();
        self.save_structure();
    }
}
