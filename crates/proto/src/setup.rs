//! What Yori may set up on a machine once its owner agrees (`setup`, major 1
//! only). The daemon says how each step stands and does the work; a client
//! shows it and says what the owner answered.

/// The most answers in one request, and steps in one listing.
pub const MAX_STEPS: usize = 64;
/// The most items named in one answer.
pub const MAX_ITEMS: usize = 256;

/// The caller's own `PATH` and the variables that move agents' settings:
/// heeded only from a client on the daemon's machine.
pub type CallerEnvironment = Vec<(String, Vec<u8>)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// How the steps stand, now and at each change.
    Watch,
    /// What setting up a step would write, for a caller with `environment`.
    Plan { step: String, environment: CallerEnvironment },
    /// Kept all together, or not at all.
    Answer {
        answers: Vec<StepAnswer>,
        /// These answers are carried out with it, and no others are.
        environment: CallerEnvironment,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepAnswer {
    pub step: String,
    /// The step's as the person was shown it.
    pub revision: u32,
    pub answer: Answer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    SetUp,
    NotNow,
    Remove,
    Retry,
    /// Take these items out and leave them out.
    Undo(Vec<String>),
    /// The notices of these items were shown.
    Told(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// Unasked, with id 0, at each change once watched.
    Steps(Vec<Step>),
    Plan(Plan),
    /// An answer was of a revision that isn't the daemon's: none was kept.
    StepChanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub revision: u32,
    /// English, for an app that doesn't know the step's id.
    pub title: String,
    pub line: String,
    /// Whether it may ask to be set up, or is only offered.
    pub asks: bool,
    pub standing: Standing,
    pub items: Vec<Item>,
    /// Items added by themselves that no owner was told about.
    pub untold: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    NeedsSetup,
    Working,
    Failed,
    /// With `more`, able to do more than was agreed to.
    SetUp {
        more: bool,
    },
    NotNow,
    /// One a later daemon tells.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub problems: Vec<Problem>,
}

/// A part that isn't as wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub part: String,
    pub file: String,
    pub reason: Reason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    ChangedMeanwhile,
    Unreadable,
    NotWritable,
    HasComments,
    /// An entry of that name which isn't Yori's.
    Foreign,
    NeedsProgram(String),
    /// The folder the link was placed in isn't on PATH; add this line.
    AddToPath(String),
    /// One a later daemon tells.
    Unknown,
}

/// What a yes to a step would do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// The step's, for the answer to name.
    pub revision: u32,
    pub parts: Vec<PlannedPart>,
    /// What would be left as it is, and why: only items with such a part.
    pub left_alone: Vec<Item>,
    /// What the daemon adds by itself soon after: its later looks go by the
    /// login shell, which has some of the step's files elsewhere than the
    /// caller. Empty when both have them in the same places.
    pub also: Vec<PlannedPart>,
}

/// Only what Yori writes: never what is in the file now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPart {
    pub item: String,
    pub part: String,
    pub file: String,
    /// The text itself, as it would stand in a file with nothing else in it.
    pub adds: String,
}
