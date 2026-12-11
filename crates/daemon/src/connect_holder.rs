//! Reaching a holder on its socket in the protocol major it speaks: the
//! major file beside its socket says it, else the records of its terminals,
//! else it is legacy's. Never found by trying one and then another.

use crate::Daemon;
use crate::holder;
use crate::link::{Handshake, Link, Spoken, Unspoken};
use crate::log::log;
use crate::state::LEGACY_MAJOR;
use anyhow::Result;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedReadHalf;
use yori_proto::holder::SPOKEN;
use yori_proto::major::{Major, Majors};

impl Daemon {
    /// Say hello to the holder listening on `path`, over `stream`, in the
    /// major it speaks. One whose major can't be told, or that speaks one
    /// this daemon doesn't, is [`Handshake::Unspoken`], left running.
    pub(crate) async fn connect_holder(&self, path: &Path, stream: UnixStream) -> Handshake<OwnedReadHalf> {
        let major = match self.holder_major(path).await {
            Ok(major) => major,
            Err(e) => return Handshake::Unspoken(Unspoken::never(format!("its protocol major can't be told: {e:#}"))),
        };
        if !spoken(major) {
            let ours = Majors { lowest: Major::Legacy.number(), highest: SPOKEN.highest };
            let why = format!("it speaks protocol major {major}; this daemon speaks {ours}");
            return Handshake::Unspoken(Unspoken::never(why));
        }
        let (r, w) = stream.into_split();
        let shaken = Link::connect(r, w, &self.approach(), major, Some(path.to_path_buf())).await;
        if let Handshake::Spoken(Spoken { link, .. }) = &shaken {
            self.ids_past_records(link);
        }
        shaken
    }

    /// `link`'s next ids come after every id its holder's terminals are
    /// recorded by too, not only those it holds: a start whose request the
    /// holder never read (its connection broke) has a record until its
    /// sweep takes it, and a new start under the same id would be taken
    /// with it.
    fn ids_past_records(&self, link: &Link) {
        let instance = link.hello.instance;
        let recorded = self.records.lock().unwrap().keys().filter(|(i, _)| *i == instance).map(|(_, id)| *id).max();
        if let Some(id) = recorded {
            link.ids_after(id);
        }
    }

    /// The protocol major the holder on `path` speaks: as its major file
    /// says, which whoever listens there now wrote; else as the records of
    /// its terminals keep it; else [`LEGACY_MAJOR`] (a holder of 0.1.1 or
    /// older writes no such file).
    pub(crate) async fn holder_major(&self, path: &Path) -> Result<u32> {
        if let Some(major) = holder::read_major(path).await? {
            return Ok(major.into());
        }
        Ok(self.recorded_major(path).unwrap_or(LEGACY_MAJOR))
    }

    /// The major the records of the terminals on `path` keep, if any does.
    /// Records that disagree (a pid one holder had, and a later holder of
    /// another major has now) are said in the log, and the highest is
    /// taken: only a daemon of this flow writes a major in a record, and the
    /// later holder is the one this flow started.
    fn recorded_major(&self, path: &Path) -> Option<u32> {
        let name = path.file_name().map(PathBuf::from);
        let records = self.records.lock().unwrap();
        let majors: BTreeSet<u32> = records.values().filter(|r| r.socket == name).map(|r| r.holder_major).collect();
        let taken = majors.last().copied()?;
        if majors.len() > 1 {
            let path = path.display();
            let earlier: Vec<String> = majors.range(..taken).map(u32::to_string).collect();
            let said = format!("{} and {taken}", earlier.join(", "));
            log!(
                self.config.log,
                "yori: the records of the holder on {path} say protocol majors {said}; taking {taken}"
            );
        }
        Some(taken)
    }
}

/// The holder protocol majors this build's daemon speaks: legacy's, whose
/// holders it reaches at legacy's revision, and those after it. A
/// hand-over's successor says its own from here.
pub(crate) fn spoken_majors() -> impl Iterator<Item = u8> {
    std::iter::once(Major::Legacy.number()).chain(SPOKEN.lowest..=SPOKEN.highest)
}

/// Does this build's daemon speak the holder protocol major `major`?
fn spoken(major: u32) -> bool {
    u8::try_from(major).is_ok_and(|major| spoken_majors().any(|spoken| spoken == major))
}

#[cfg(test)]
mod tests;
