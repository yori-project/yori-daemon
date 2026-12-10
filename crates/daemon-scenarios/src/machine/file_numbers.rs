//! The number each file a machine's daemon keeps of its state and history
//! says it is at, read from its header as the architecture's
//! "Persistence" lays it out, not by the daemon's own readers: every
//! `state/*.state` file and every screen (`state/screens/*.screen`) begins
//! with it (a big-endian `u32`), and every history file
//! (`state/history/*.log`, typing entries' too) with `yorihist` and then it.

use anyhow::{Context as _, Result, bail};
use std::collections::BTreeMap;
use std::path::Path;
use yori_scenario::Machine;

/// What a history file begins with, before its number.
const HISTORY_MAGIC: &[u8] = b"yorihist";

/// The structure file, whose number is its own; every other state file's
/// is the state files' number.
const STRUCTURE_FILE: &str = "structure.state";

/// The number a release writes each kind of file at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileNumbers {
    /// `restart.state`, `terminals.state` and `sessions.state`.
    pub state: u32,
    /// `structure.state`.
    pub structure: u32,
    /// Each saved screen.
    pub screen: u32,
    /// Each history file.
    pub history: u32,
}

/// The numbers a machine's daemon keeps its files at.
pub trait MachineFileNumbers {
    /// Every one of its daemon's state files, screens and history files is
    /// at the number `numbers` gives its kind, its sessions and terminals
    /// files among them, and none was set aside as unreadable
    /// (`.corrupt-<seconds>`). Checked at once, never waited for: a daemon
    /// writes a file it converted before it answers anyone.
    fn keeps_every_file_at(&self, numbers: FileNumbers) -> Result<()>;
}

impl MachineFileNumbers for Machine {
    fn keeps_every_file_at(&self, numbers: FileNumbers) -> Result<()> {
        let what = format!("keeps every state, screen and history file at the numbers {numbers:?}");
        let checked = read_numbers(self.home()).and_then(|found| all_at(&found, numbers));
        self.steps().record_now(self.name(), what, checked)
    }
}

/// Each file's kind and the number it says, by its path in the home.
type FoundNumbers = BTreeMap<String, (Kind, u32)>;

/// A kind of file, by where it is.
#[derive(Debug, Clone, Copy)]
enum Kind {
    State,
    Structure,
    Screen,
    History,
}

impl Kind {
    /// The number `numbers` gives this kind.
    fn wanted(self, numbers: FileNumbers) -> u32 {
        match self {
            Kind::State => numbers.state,
            Kind::Structure => numbers.structure,
            Kind::Screen => numbers.screen,
            Kind::History => numbers.history,
        }
    }
}

/// Every file of `found` is at the number `numbers` gives its kind, and
/// the sessions and terminals files are among them.
fn all_at(found: &FoundNumbers, numbers: FileNumbers) -> Result<()> {
    for needed in ["state/sessions.state", "state/terminals.state"] {
        if !found.contains_key(needed) {
            bail!("there is no {needed}");
        }
    }
    let other: Vec<_> = found
        .iter()
        .filter(|(_, (kind, number))| *number != kind.wanted(numbers))
        .map(|(path, (_, number))| format!("{path} at {number}"))
        .collect();
    if !other.is_empty() {
        bail!("these are at another number: {}", other.join(", "));
    }
    Ok(())
}

/// The kind and number of every state file, screen and history file in
/// `home`.
fn read_numbers(home: &Path) -> Result<FoundNumbers> {
    let mut found = FoundNumbers::new();
    for (dir, ends, magic) in
        [("state", ".state", &b""[..]), ("state/screens", ".screen", b""), ("state/history", ".log", HISTORY_MAGIC)]
    {
        for name in names_in(&home.join(dir))? {
            if name.contains(".corrupt-") {
                bail!("{dir}/{name} was set aside as unreadable");
            }
            if name.starts_with('.') || !name.ends_with(ends) {
                continue;
            }
            let path = format!("{dir}/{name}");
            found.insert(path.clone(), (kind_of(dir, &name), number_of(&home.join(&path), magic)?));
        }
    }
    Ok(found)
}

/// The kind of the file `name` in the home's folder `dir`.
fn kind_of(dir: &str, name: &str) -> Kind {
    match dir {
        "state" if name == STRUCTURE_FILE => Kind::Structure,
        "state" => Kind::State,
        "state/screens" => Kind::Screen,
        _ => Kind::History,
    }
}

/// The names of the files in `dir`, none if it isn't there.
fn names_in(dir: &Path) -> Result<Vec<String>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", dir.display())),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    Ok(names)
}

/// The number `path` says it is at: the big-endian `u32` after `magic`.
fn number_of(path: &Path, magic: &[u8]) -> Result<u32> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(magic.len() as u64 + 4).read_to_end(&mut bytes)?;
    let Some(rest) = bytes.strip_prefix(magic) else { bail!("{} doesn't begin with {magic:?}", path.display()) };
    let number = rest.get(..4).with_context(|| format!("{} is too short to say its number", path.display()))?;
    Ok(u32::from_be_bytes(number.try_into()?))
}
