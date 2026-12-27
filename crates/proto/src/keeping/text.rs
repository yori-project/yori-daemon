//! Text files, in JSON: the keys a struct doesn't know and the enum values
//! this release can't read, kept as they were and written back, and the
//! file's `required` features checked before anything else of it is read.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

use super::not_read::{NeedsFeatures, NotRead};

/// The keys of a JSON object that its struct doesn't know, kept to be
/// written back with it: `#[serde(flatten)] other: OtherKeys` on every
/// struct, and every enum variant with named fields, of a text file that
/// is rewritten, so a known variant's data keeps its unknown keys too.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OtherKeys(#[serde(deserialize_with = "sorted")] BTreeMap<String, Value>);

// OtherKeys historically wrote every object in sorted order, even when
// nested. Keep that contract independent of serde_json's feature set.
fn sorted<'de, D: serde::Deserializer<'de>>(input: D) -> Result<BTreeMap<String, Value>, D::Error> {
    let mut keys = BTreeMap::<String, Value>::deserialize(input)?;
    for value in keys.values_mut() {
        value.sort_all_objects();
    }
    Ok(keys)
}

/// An enum's value in a text file, or, when this release can't read it (a
/// variant it doesn't know, or one it knows that is malformed), the value
/// as it was: written back unchanged and never acted on. On every enum of
/// a text file that is rewritten.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OrUnknown<T> {
    Known(T),
    Unknown(Value),
}

impl<T> OrUnknown<T> {
    /// The value, when this release can read it.
    pub fn known(&self) -> Option<&T> {
        match self {
            OrUnknown::Known(value) => Some(value),
            OrUnknown::Unknown(_) => None,
        }
    }
}

/// The features a text file requires, `"required": [...]` beside its own
/// keys (none when it has no such key).
#[derive(Deserialize)]
struct Required {
    #[serde(default)]
    required: Vec<String>,
}

/// A text file read as `T`, once its `required` features are all among
/// those this release `knows`: else it is refused, so the file is left
/// alone. Its required features are read first, so a file a later
/// release changed the meaning of is never read as `T`.
pub fn read_json<T: DeserializeOwned>(text: &str, knows: &[&str]) -> Result<T, NotRead> {
    NeedsFeatures::check(&required_in_json(text)?, knows).map_err(NotRead::NeedsFeatures)?;
    serde_json::from_str(text).map_err(malformed)
}

/// The features the text file `text` requires.
pub(super) fn required_in_json(text: &str) -> Result<Vec<String>, NotRead> {
    let Required { required } = serde_json::from_str(text).map_err(malformed)?;
    Ok(required)
}

fn malformed(error: serde_json::Error) -> NotRead {
    NotRead::Malformed(error.to_string())
}
