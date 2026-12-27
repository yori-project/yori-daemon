//! What released builds drop of `trust.json`, kept beside it.
//! Every build before relays (to v0.4.33) reads format 1, keeps only
//! the fields it knows of each entry, and writes the store again at its next
//! change, so running one even once would lose a device's or member's
//! `through_relay`, a machine's relay, what it told and its letters, an
//! invite's `anywhere`. So each write of the store also writes what a released
//! build would drop, entry by entry, in a file of its own no released build
//! reads or writes; and `trust.json` carries a mark ([`MARKED`]) a released
//! build drops too. Read without the mark, the store was written by a released
//! build: what was kept is put back to each entry still there that is the same
//! entry (its key and when it was added; an invite's id, session and salt),
//! only fields it lacks. Trust is never widened: no entry comes back that
//! the released build removed, nor a field to an entry made since.

use anyhow::{Context as _, Result};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

/// The side file, beside `trust.json`.
pub const ASIDE_FILE: &str = "trust-aside.json";

/// The mark `trust.json` carries while this build wrote it (its `aside`).
pub(super) const MARKED: u32 = 1;

/// The side file's own format.
const FORMAT: u64 = 1;

/// One kind of entry in the store.
struct Kind {
    /// Its list in `trust.json`.
    list: &'static str,
    /// The fields of it every released build reads, and so keeps: all
    /// else is kept aside.
    released: &'static [&'static str],
    /// What makes it the same entry, for good: what is kept is put back
    /// only to an entry that matches it exactly.
    identity: &'static [&'static str],
}

/// The entries, as the last release before relays (v0.4.33) reads them.
const KINDS: [Kind; 4] = [
    Kind {
        list: "devices",
        released: &["key", "name", "added", "since", "last_seen"],
        identity: &["key", "added", "since"],
    },
    Kind { list: "members", released: &["key", "name", "since", "sessions"], identity: &["key", "since"] },
    Kind {
        list: "machines",
        released: &["key", "name", "addresses", "gives", "since", "refused", "ssh", "last_seen"],
        identity: &["key", "since"],
    },
    Kind {
        list: "invites",
        released: &["id", "session", "role", "expires", "uses", "code", "salt", "tag", "failures"],
        identity: &["id", "session", "salt"],
    },
];

/// The side file in `home`.
pub fn aside_file(home: &Path) -> PathBuf {
    home.join(ASIDE_FILE)
}

/// What a released build would drop of `trust`, `trust.json` as this
/// build writes it: the side file's bytes.
pub(super) fn of(trust: &[u8]) -> Result<Vec<u8>> {
    let store: Value = serde_json::from_slice(trust).context("the trust store just encoded")?;
    let mut kept = Map::new();
    kept.insert("format".into(), FORMAT.into());
    for kind in &KINDS {
        let entries = store.get(kind.list).and_then(Value::as_array).into_iter().flatten();
        kept.insert(kind.list.into(), entries.filter_map(|entry| kept_of(entry, kind)).collect());
    }
    // The original side file sorted every object, including nested entries.
    let mut kept = Value::Object(kept);
    kept.sort_all_objects();
    let mut bytes = serde_json::to_vec_pretty(&kept)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// What a released build drops of `entry`, with what makes it the same
/// entry; none when it drops nothing.
fn kept_of(entry: &Value, kind: &Kind) -> Option<Value> {
    let fields = entry.as_object()?;
    let kept: Map<String, Value> =
        fields.iter().filter(|(field, _)| !kind.released.contains(&field.as_str())).map(clone).collect();
    let mut aside = Map::new();
    aside.insert("entry".into(), identity(fields, kind));
    aside.insert("kept".into(), Value::Object(kept.clone()));
    (!kept.is_empty()).then_some(Value::Object(aside))
}

/// What makes `fields` the entry it is.
fn identity(fields: &Map<String, Value>, kind: &Kind) -> Value {
    Value::Object(fields.iter().filter(|(field, _)| kind.identity.contains(&field.as_str())).map(clone).collect())
}

fn clone((field, value): (&String, &Value)) -> (String, Value) {
    (field.clone(), value.clone())
}

/// A store with what was kept aside put back.
pub(super) struct Restored {
    pub(super) bytes: Vec<u8>,
    /// How many entries had fields put back.
    entries: usize,
}

impl Restored {
    /// What the daemon's log says of it.
    pub(super) fn said(&self) -> String {
        format!(
            "a Yori from before relays wrote this store: what it can't keep was put back from {ASIDE_FILE} to {} \
             entr{} still there",
            self.entries,
            if self.entries == 1 { "y" } else { "ies" }
        )
    }
}

/// `trust` (`trust.json` as found) with what `aside` (the side file)
/// kept put back, when a released build wrote it (it lacks the mark):
/// `None` when this build wrote it, or nothing was put back.
pub(super) fn restored(trust: &[u8], aside: &[u8]) -> Result<Option<Restored>> {
    let Ok(mut store) = serde_json::from_slice::<Value>(trust) else { return Ok(None) };
    if store.get("aside").is_some() {
        return Ok(None);
    }
    let kept: Value = serde_json::from_slice(aside).context("it isn't JSON")?;
    if kept.get("format").and_then(Value::as_u64) != Some(FORMAT) {
        anyhow::bail!("it isn't in format {FORMAT}");
    }
    let entries: usize = KINDS.iter().map(|kind| put_back(&mut store, &kept, kind)).sum();
    if entries == 0 {
        return Ok(None);
    }
    Ok(Some(Restored { bytes: serde_json::to_vec(&store)?, entries }))
}

/// Put back to each of `kind`'s entries in `store` what `kept` holds for
/// the same entry: how many had something put back.
fn put_back(store: &mut Value, kept: &Value, kind: &Kind) -> usize {
    let (Some(entries), Some(held)) =
        (store.get_mut(kind.list).and_then(Value::as_array_mut), kept.get(kind.list).and_then(Value::as_array))
    else {
        return 0;
    };
    let mut put = 0;
    for aside in held {
        let (Some(same), Some(fields)) = (aside.get("entry"), aside.get("kept").and_then(Value::as_object)) else {
            continue;
        };
        let entry = entries.iter_mut().filter_map(Value::as_object_mut).find(|entry| identity(entry, kind) == *same);
        let Some(entry) = entry else { continue };
        for (field, value) in fields.iter().filter(|(field, _)| !kind.released.contains(&field.as_str())) {
            entry.entry(field.clone()).or_insert_with(|| value.clone());
        }
        put += 1;
    }
    put
}

#[cfg(test)]
mod tests;
