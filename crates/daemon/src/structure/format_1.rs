//! The structure file at format 1, 0.1.1's: postcard of [`File`], frozen
//! as 0.1.1 wrote it, with legacy's types inside it (`yori_proto::legacy`),
//! so a change to Yori's own types never changes what it reads. Read once,
//! as Yori's own, then as this release's file major's body, and written
//! again at it. Deleted with legacy.

use super::body::{self, FilePins, Read, SessionTabs, StructureFile};
use anyhow::{Context as _, Result};
use serde::{Deserialize, Serialize};
use yori_proto::legacy::structure as legacy;
use yori_proto::structure::tree;
use yori_proto::{Pinned, Tab, id_address};

/// 0.1.1's number for the structure file.
pub const FORMAT: u32 = 1;

/// What 0.1.1's structure file keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct File {
    pub sessions: Vec<(u64, Vec<legacy::Tab>)>,
    pub pins: Vec<legacy::Pinned>,
}

/// What 0.1.1's structure file keeps, as Yori's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Own {
    pub sessions: Vec<(u64, Vec<Tab>)>,
    pub pins: Vec<Pinned>,
}

/// A format-1 body, after its number, as Yori's own.
pub(super) fn decode(bytes: &[u8]) -> Result<Own> {
    let read: File = postcard::from_bytes(bytes).context("decoding a structure file of 0.1.1's")?;
    let sessions = read.sessions.into_iter().map(|(id, tabs)| (id, tabs.into_iter().map(Into::into).collect()));
    Ok(Own { sessions: sessions.collect(), pins: read.pins.into_iter().map(Into::into).collect() })
}

/// A format-1 body read as this release reads its file major's, so what
/// is past the bounds is kept and said alike. A tab whose parts aren't one
/// tree has no form in the file major: it is left out, saying so, and a
/// session left with no tabs with it.
pub(super) fn read(bytes: &[u8]) -> Result<Read> {
    let own = decode(bytes)?;
    let mut left_out = Vec::new();
    let mut sessions = Vec::new();
    for (id, mut tabs) in own.sessions {
        tabs.retain(|tab| match tree(&tab.parts) {
            Ok(_) => true,
            Err(why) => {
                left_out.push(format!("session {}'s tab {} is left out: {why}", id_address(id), id_address(tab.id)));
                false
            }
        });
        if !tabs.is_empty() {
            sessions.push((id, SessionTabs { shown: tabs, ..SessionTabs::default() }));
        }
    }
    let pins = FilePins { shown: own.pins, ..FilePins::default() };
    let file = StructureFile { sessions, pins, ..StructureFile::default() };
    let written = body::write(&file, None)?;
    let mut read = body::read(&written.bytes)?;
    left_out.append(&mut read.unseen);
    read.unseen = left_out;
    Ok(read)
}
