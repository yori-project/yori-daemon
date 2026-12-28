//! The pieces a step is made of, and how it reads and changes each.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

/// One entry in one file. The file is part of what it is: an agent moved to
/// another settings folder has new parts there.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PartKey {
    /// The item's id.
    pub item: String,
    /// The part's name, unique in its item.
    pub part: String,
    pub file: PathBuf,
}

/// A part a step has now, and the revision of the step that introduced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartSpec {
    pub key: PartKey,
    pub since: u32,
}

/// One thing a step covers here now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    /// As people know it.
    pub name: String,
    pub parts: Vec<PartSpec>,
}

/// What is at a part's place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// Yori's own entry, up to date or not.
    Ours,
    /// It isn't there, and what it belongs to is.
    Absent,
    /// What it belongs to is gone as a whole: an agent's settings folder, once
    /// the agent was uninstalled.
    Uninstalled,
}

/// Why a part isn't as wanted. A value and never words: the app says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// Something else kept changing the file meanwhile.
    ChangedMeanwhile,
    /// The file can't be read, or isn't what its format says.
    Unreadable,
    NotWritable,
    /// A JSON file with comments, which rewriting would lose.
    HasComments,
    /// An entry of that name which isn't Yori's.
    Foreign,
    /// It runs a program that isn't installed.
    NeedsProgram(String),
    /// The folder the link was placed in isn't on PATH; add this line.
    AddToPath(String),
}

impl Reason {
    /// Whether trying again may help. The others are how the person's own
    /// settings are, and are only told.
    pub fn is_failure(&self) -> bool {
        match self {
            Reason::ChangedMeanwhile | Reason::Unreadable | Reason::NotWritable => true,
            Reason::HasComments | Reason::Foreign | Reason::NeedsProgram(_) | Reason::AddToPath(_) => false,
        }
    }
}

/// What the person's terminals have in their environment, as far as a step
/// looks at it.
pub type Environment = BTreeMap<String, OsString>;

/// A step at one place: what it covers there, and what it would write.
pub trait Step: Parts {
    /// Empty where the step doesn't apply.
    fn items(&self) -> Vec<Item>;
    /// What setting it up writes for a part, to show before it is agreed to,
    /// or why the part would be left alone. Never what is in the file: that
    /// may hold secrets.
    fn adds(&self, key: &PartKey) -> Result<String, Reason>;
}

/// How a step reads and changes its parts. Each call must be safe to repeat.
pub trait Parts {
    /// Whether this release has such a part: one a later release wrote is kept
    /// in the record and never touched.
    fn knows(&self, key: &PartKey) -> bool;
    fn look(&self, key: &PartKey) -> Result<Presence, Reason>;
    /// Bring the part to what `revision` of the step says.
    fn write(&self, key: &PartKey, revision: u32) -> Result<(), Reason>;
    /// Take it out if it is Yori's.
    fn take_out(&self, key: &PartKey) -> Result<(), Reason>;
}
