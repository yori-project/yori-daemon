//! A history file's header requires every feature its entries need: an
//! entry needing one the header lacks writes the whole file again with
//! it, never appended, and a typing entries' file's header holds what its
//! entries need. No kind of entry needs a feature yet, so an entry here is
//! written as needing one, as a later kind of entry would be.

use super::*;
use crate::history::body;
use crate::history::on_disk::{Left, Unread, typing_whole, whole_file};
use std::collections::BTreeSet;
use yori_proto::keeping::{NeedsFeatures, WrittenRecord};

fn inbox() -> BTreeSet<String> {
    BTreeSet::from(["inbox".to_string()])
}

/// `what`, numbered `number`, written as an entry needing `inbox`.
fn needing_inbox(number: u64, what: Happened) -> (HistoryEntry, WrittenRecord) {
    let entry = HistoryEntry { number, at: 5, what };
    let written = WrittenRecord { required: inbox(), ..body::write_entry(&entry) };
    (entry, written)
}

/// The file at `path` is left alone by this build for needing `inbox`.
fn needs_inbox(path: &Path) {
    let Err(Unread::Left(Left::NeedsFeatures(needs))) = read_file(path) else {
        panic!("{} reads as if it needed nothing", path.display())
    };
    assert_eq!(needs, NeedsFeatures { lacking: vec!["inbox".to_string()] });
}

#[tokio::test]
async fn an_entry_needing_a_feature_its_files_header_lacks_writes_the_whole_file_again_with_it() {
    let home = Scratch::new();
    let h = History::new(Some(&home.0), Events::new(), quiet(), test_clock(10).0);
    h.load();
    h.people(7, "api", vec![(kai(), Role::Editor)]);
    written(&h).await;
    let path = file(&dir(&home.0), 7);
    let plain = read_file(&path).unwrap();
    assert!(plain.header.unwrap().required().is_empty());
    let whole = {
        let mut inner = h.inner.lock().unwrap();
        let next = inner.sessions[&7].next;
        inner.sessions.get_mut(&7).unwrap().next += 1;
        let (entry, written) = needing_inbox(next, Happened::Left { who: kai() });
        h.keep(&mut inner, 7, entry, written);
        whole_file(&inner.sessions[&7])
    };
    written(&h).await;
    assert_eq!(std::fs::read(&path).unwrap(), whole, "the whole file, its header requiring inbox");
    needs_inbox(&path);
    // Its header holds the feature now: the next entry is appended.
    h.people(7, "api", vec![(alice(), Role::Owner)]);
    written(&h).await;
    let after = std::fs::read(&path).unwrap();
    assert!(after.len() > whole.len() && after.starts_with(&whole), "appended after it");
}

#[test]
fn a_typing_entries_file_requires_what_its_entries_need_and_no_more() {
    let home = Scratch::new();
    std::fs::create_dir_all(dir(&home.0)).unwrap();
    let path = typing_file(&dir(&home.0), 7);
    let mut log = SessionLog::new("api");
    let (entry, written) = needing_inbox(1, typed(None, kai(), 1));
    log.typing.push_back(Stored::written(entry, written));
    std::fs::write(&path, typing_whole(&log).unwrap()).unwrap();
    needs_inbox(&path);
    // The feature goes with the last entry that needed it.
    log.typing.clear();
    log.typing.push_back(Stored::new(HistoryEntry { number: 2, at: 5, what: typed(None, kai(), 1) }));
    std::fs::write(&path, typing_whole(&log).unwrap()).unwrap();
    assert!(read_file(&path).unwrap().header.unwrap().required().is_empty());
}
