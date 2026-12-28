//! `setup.state`: what this machine's owner agreed to have set up, and what
//! Yori wrote for it.
//!
//! Its kind isn't among those a hand-over's successor must read
//! ([`super::file_kinds`]): a release without it ignores the file and loses
//! nothing but keeping what was set up up to date.

use super::file::{Found, Loaded, read_file, write_file};
use crate::file_body::file_body;
use crate::wire::yori::files::m1 as wire;
use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt as _, OsStringExt as _};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use wire::setup_file as file;
use yori_proto::keeping::{FileBody, Kept};
use yori_setup::{Failure, PartKey, Pending, Reason, Wanted, Written};

/// Each step's record, by its id.
pub(crate) type Steps = BTreeMap<String, Wanted>;
pub(crate) type SetupKept = Option<Kept<wire::SetupFile>>;

const MAX_FILE: u64 = 4 << 20;

pub(crate) fn setup_file(home: &Path) -> PathBuf {
    home.join("state").join("setup.state")
}

fn body() -> &'static FileBody<wire::SetupFile> {
    static BODY: OnceLock<FileBody<wire::SetupFile>> = OnceLock::new();
    BODY.get_or_init(file_body)
}

pub(crate) fn load_setup(home: &Path) -> Result<Loaded<Steps, SetupKept>> {
    let path = setup_file(home);
    Ok(match read_file(&path, MAX_FILE, body())? {
        None => Loaded::None,
        Some(Found::Legacy(number, _)) => bail!("no release writes {} in format {number}", path.display()),
        Some(Found::LeftAlone(why)) => Loaded::LeftAlone(why),
        Some(Found::Read(read, kept)) => {
            let steps = read.steps.into_iter().map(|step| (step.id.clone(), wanted(step))).collect();
            Loaded::Read { value: steps, kept: Some(kept) }
        }
    })
}

/// Written atomically, with what a later release wrote carried in.
pub(crate) fn save_setup(home: &Path, steps: &Steps, kept: &mut SetupKept) -> Result<()> {
    let steps = steps.iter().map(|(id, wanted)| wire_step(id, wanted)).collect();
    write_file(&setup_file(home), MAX_FILE, body(), kept, &wire::SetupFile { required: Vec::new(), steps })?;
    Ok(())
}

fn wanted(step: file::Step) -> Wanted {
    let pending = match file::Pending::try_from(step.pending) {
        Ok(file::Pending::Unspecified) => None,
        Ok(file::Pending::SetUp) => Some(Pending::SetUp),
        Ok(file::Pending::Remove) => Some(Pending::Remove),
        Ok(file::Pending::Retry) => Some(Pending::Retry),
        // A later release's reason: doing it again is always safe.
        Ok(file::Pending::Refresh) | Err(_) => Some(Pending::Refresh),
    };
    let written = |part: file::Part| {
        let state = if part.taken_out { Written::TakenOut } else { Written::There };
        (key(part.item, part.part, part.file), state)
    };
    Wanted {
        agreed: step.agreed,
        declined: step.declined,
        pending,
        caller: step.caller.into_iter().map(|said| (said.name, OsString::from_vec(said.value))).collect(),
        change: 0,
        parts: step.parts.into_iter().map(written).collect(),
        removed_items: step.removed_items.into_iter().collect(),
        failures: step.failures.into_iter().filter_map(failure).collect(),
        untold: step.untold.into_iter().collect(),
    }
}

fn key(item: String, part: String, file: Vec<u8>) -> PartKey {
    PartKey { item, part, file: OsString::from_vec(file).into() }
}

fn list_key(key: &PartKey) -> Vec<u8> {
    let pieces = [key.item.as_bytes(), key.part.as_bytes(), key.file.as_os_str().as_bytes()];
    pieces.into_iter().flat_map(|piece| piece.iter().copied().chain([0])).collect()
}

/// None for a reason a later release gave: the next look finds this one's own.
fn failure(failure: file::Failure) -> Option<Failure> {
    let reason = match file::Reason::try_from(failure.reason).ok()? {
        file::Reason::Unspecified => return None,
        file::Reason::ChangedMeanwhile => Reason::ChangedMeanwhile,
        file::Reason::Unreadable => Reason::Unreadable,
        file::Reason::NotWritable => Reason::NotWritable,
        file::Reason::HasComments => Reason::HasComments,
        file::Reason::Foreign => Reason::Foreign,
        file::Reason::NeedsProgram => Reason::NeedsProgram(failure.program),
        file::Reason::AddToPath => Reason::AddToPath(failure.line),
    };
    Some(Failure { key: key(failure.item, failure.part, failure.file), reason })
}

fn wire_step(id: &str, wanted: &Wanted) -> file::Step {
    let pending = match wanted.pending {
        None => file::Pending::Unspecified,
        Some(Pending::SetUp) => file::Pending::SetUp,
        Some(Pending::Remove) => file::Pending::Remove,
        Some(Pending::Retry) => file::Pending::Retry,
        Some(Pending::Refresh) => file::Pending::Refresh,
    };
    let part = |(key, written): (&PartKey, &Written)| file::Part {
        id: list_key(key),
        item: key.item.clone(),
        part: key.part.clone(),
        file: key.file.as_os_str().as_bytes().to_vec(),
        taken_out: *written == Written::TakenOut,
    };
    let variable =
        |(name, value): (&String, &OsString)| file::Variable { name: name.clone(), value: value.as_bytes().to_vec() };
    file::Step {
        id: id.into(),
        agreed: wanted.agreed,
        declined: wanted.declined,
        pending: pending.into(),
        parts: wanted.parts.iter().map(part).collect(),
        removed_items: wanted.removed_items.iter().cloned().collect(),
        untold: wanted.untold.iter().cloned().collect(),
        failures: wanted.failures.iter().map(wire_failure).collect(),
        caller: wanted.caller.iter().map(variable).collect(),
    }
}

fn wire_failure(failure: &Failure) -> file::Failure {
    let (reason, program, line) = match &failure.reason {
        Reason::ChangedMeanwhile => (file::Reason::ChangedMeanwhile, "", ""),
        Reason::Unreadable => (file::Reason::Unreadable, "", ""),
        Reason::NotWritable => (file::Reason::NotWritable, "", ""),
        Reason::HasComments => (file::Reason::HasComments, "", ""),
        Reason::Foreign => (file::Reason::Foreign, "", ""),
        Reason::NeedsProgram(program) => (file::Reason::NeedsProgram, program.as_str(), ""),
        Reason::AddToPath(line) => (file::Reason::AddToPath, "", line.as_str()),
    };
    file::Failure {
        id: list_key(&failure.key),
        item: failure.key.item.clone(),
        part: failure.key.part.clone(),
        file: failure.key.file.as_os_str().as_bytes().to_vec(),
        reason: reason.into(),
        program: program.into(),
        line: line.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktrees::scratch::Scratch;
    use yori_setup::{Answer, Environment};

    #[test]
    fn everything_known_of_a_step_is_read_back_as_written() {
        let home = Scratch::new();
        std::fs::create_dir_all(home.path().join("state")).unwrap();
        assert!(matches!(load_setup(home.path()).unwrap(), Loaded::None));
        let at = |part: &str| key("a".into(), part.into(), b"/not-utf8-\xff".to_vec());
        let reasons = [
            Reason::ChangedMeanwhile,
            Reason::Unreadable,
            Reason::NotWritable,
            Reason::HasComments,
            Reason::Foreign,
            Reason::NeedsProgram("jq".into()),
            Reason::AddToPath("export PATH=\"$HOME/.local/bin:$PATH\"".into()),
        ];
        let mut full = Wanted {
            agreed: 2,
            declined: 3,
            parts: [(at("tools"), Written::There), (at("hook"), Written::TakenOut)].into(),
            removed_items: ["b".to_string()].into(),
            failures: reasons
                .into_iter()
                .map(|reason| Failure { key: at(&format!("{reason:?}")), reason })
                .collect::<Vec<_>>(),
            untold: ["c".to_string()].into(),
            caller: [("PATH".to_string(), OsString::from_vec(b"/not-utf8-\xff".to_vec()))].into(),
            ..Wanted::default()
        };
        let mut kept = None;
        for pending in [None, Some(Pending::SetUp), Some(Pending::Remove), Some(Pending::Retry), Some(Pending::Refresh)]
        {
            full.pending = pending;
            let mut declined = Wanted::default();
            declined.answer(Answer::NotNow, 1, Environment::new());
            declined.change = 0;
            let steps: Steps = [("agents".to_string(), full.clone()), ("later".to_string(), declined)].into();
            save_setup(home.path(), &steps, &mut kept).unwrap();
            assert_eq!(load_setup(home.path()).unwrap().value().unwrap(), steps);
        }
    }
}
