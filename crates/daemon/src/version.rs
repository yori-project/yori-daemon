//! Which build a daemon is, and which builds it hands its terminals to.
//!
//! A *daemon version* (one holder per daemon version) is a
//! build: the release version plus a hash of the binary, so two local
//! `just install` builds of the same version are told apart. Whether one
//! build may take over from another depends on the holder protocol
//! generation and revision, the state format and the release version.

use anyhow::{Context as _, Result};
use std::path::Path;
use yori_proto::BuildInfo;
use yori_proto::legacy::holder;

/// The last of legacy's formats of the files in `YORI_HOME/state/`, which
/// this build reads and says in its build info, as 0.1.1's hand-over check
/// asks; every file it writes is in its file major
/// ([`crate::state::FILE_MAJOR`]). Format 3 added each terminal record's
/// program session; format 4 its Yori
/// session, number and name, and format 5 moved the sessions themselves to
/// `sessions.state`. Format 6 carries the event epoch and `seq` in
/// `restart.state`. Format 7 keeps each session's terminals in
/// `sessions.state`: their keep flag and last known folder, and the exited ones
/// still listed with their last screen. Format 8 marks a terminal written down
/// before its start as pending until it has started. Format 9 keeps who started
/// each terminal: a key, or this machine. Format 10 keeps each saved screen's
/// status records in `restart.state`. Format 11 keeps the program's own
/// record's words, when its state began and which program wrote it in
/// `restart.state`, and the name each terminal's starter was known by in
/// `sessions.state`. Format 12 keeps what each person has seen of a terminal's
/// agent, and the turns it had counted then, in `terminals.state`. Format 13
/// keeps the turn each terminal was last asked at in `restart.state`, and each
/// helper's parent, and whether it outlives it, in `sessions.state`. Format 14
/// keeps the agent's conversation each terminal's program runs in
/// `terminals.state`. Format 15 keeps it in `sessions.state` too, in each
/// terminal's entry written before its start. `restart.state` is the same in
/// formats 2 to 5, in 6 to 9, in 11 and 12 and in 13 to 15, `sessions.state` in
/// 9 and 10, in 11 and 12 and in 13 and 14, and `terminals.state` in formats 5
/// to 11, in 12 and 13 and in 14 and 15.
pub const STATE_FORMAT: u32 = ADOPTED_CONVERSATION_STATE_FORMAT;

/// The state format that keeps what each person has seen:
/// the one place its number is written, as protocol versions are (numbered when
/// it merges).
pub const SEEN_STATE_FORMAT: u32 = 12;

/// The state format that keeps the turn each terminal was last asked at and
/// each helper's parent, built on [`SEEN_STATE_FORMAT`]:
/// the one place its number is written.
pub const ORCHESTRATE_STATE_FORMAT: u32 = 13;

/// The state format that keeps each terminal's conversation, built on
/// [`ORCHESTRATE_STATE_FORMAT`]: the one place its number is written.
pub const CONVERSATION_STATE_FORMAT: u32 = 14;

/// The state format that keeps each terminal's conversation in its
/// sessions file entry as well, built on
/// [`CONVERSATION_STATE_FORMAT`]: the one place its number is written.
pub const ADOPTED_CONVERSATION_STATE_FORMAT: u32 = 15;

/// The version this daemon says (`0.2.0+a1b2c3d`): the binary that
/// starts it says ([`set`]); the crate's release version until then (an
/// in-process daemon's). Not stamped here, so a new commit rebuilds only
/// the binaries, never the daemon.
static VERSION: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Say the version this process's daemons and holders are (what `yori`
/// stamped: `yori_version::stamped!`), before any starts. Only the first
/// counts.
pub fn set(version: &'static str) {
    let _ = VERSION.set(version);
}

/// The version this process says: [`set`]'s, else the crate's.
pub fn current() -> &'static str {
    VERSION.get().copied().unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// The release `version` says (`0.2.0` of `0.2.0+a1b2c3d`): how major 1
/// says a build's release, to clients and to holders alike. Legacy says
/// the whole version.
pub fn release_of(version: &str) -> &str {
    yori_version::Version::parse(version).release
}

/// The build of the binary at `exe`, as this process's version ([`current`]).
pub fn build_of(exe: &Path) -> Result<BuildInfo> {
    let id = std::fs::File::open(exe)
        .and_then(|mut f| hash(&mut f))
        .with_context(|| format!("reading {} to tell which build it is", exe.display()))?;
    Ok(info(&id))
}

/// The build of the binary open as `file`, read from where it is now to
/// its end; `exe` names it in an error.
pub fn build_of_file(file: &mut std::fs::File, exe: &Path) -> Result<BuildInfo> {
    let id = hash(file).with_context(|| format!("reading {} to tell which build it is", exe.display()))?;
    Ok(info(&id))
}

/// Copy the binary open as `from`, from where it is now to its end, to
/// `to`, and say which build the bytes written are: one pass, so the
/// copy is exactly the bytes hashed. `exe` names it in an error.
pub fn copy_build(from: &mut std::fs::File, to: &mut std::fs::File, exe: &Path) -> Result<BuildInfo> {
    let id = yori_build_id::copy(from, to).with_context(|| format!("copying {}", exe.display()))?;
    Ok(info(&id))
}

/// A build with the given id and this crate's version and formats: for
/// daemons that don't run from a binary of their own (in-process ones).
/// Its holder protocol in legacy's terms, as 0.1.1's hand-over check asks:
/// this build speaks legacy's generation 1 at revision 9 to the holders of
/// 0.1.1 and older.
pub fn info(build: &str) -> BuildInfo {
    BuildInfo {
        version: current().into(),
        build: build.into(),
        generation: holder::GENERATION,
        holder_revision: holder::REVISION,
        state_format: STATE_FORMAT,
    }
}

/// Why `running` won't hand its terminals over to `successor`, if it won't.
///
/// Saved state only moves forward: the successor must be the same protocol
/// generation (or it can't speak to the running holders), must speak at
/// least the same holder revision, read at least the same state format,
/// and be the same release version or newer. Another build of the same
/// version (a local rebuild) is always fine.
pub fn refusal(running: &BuildInfo, successor: &BuildInfo) -> Option<String> {
    if successor.generation != running.generation {
        return Some(format!(
            "{successor} is holder protocol generation {}, and this daemon's holders are generation {}: \
             its terminals can't move to it",
            successor.generation, running.generation
        ));
    }
    if successor.holder_revision < running.holder_revision {
        return Some(format!(
            "{successor} speaks an older holder protocol (revision {} < {})",
            successor.holder_revision, running.holder_revision
        ));
    }
    if successor.state_format < running.state_format {
        return Some(format!(
            "{successor} reads an older state format ({} < {})",
            successor.state_format, running.state_format
        ));
    }
    if semver(&successor.version) < semver(&running.version) {
        return Some(format!("{successor} is older than the running {running}"));
    }
    None
}

/// What a daemon says as it refuses to hand over or restart onto
/// `successor`: why ([`refusal`]), and that `--force` restarts anyway.
pub fn refused(running: &BuildInfo, successor: &BuildInfo) -> Option<String> {
    refusal(running, successor).map(|why| format!("{why}; use --force to restart onto it anyway"))
}

/// `1.2.3` as numbers; anything after `-` or `+` is ignored, and a part
/// that isn't a number counts as 0.
fn semver(v: &str) -> (u64, u64, u64) {
    let core = v.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.').map(|p| p.parse().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

/// The build id of what `f` reads from where it is now ([`yori_build_id`]).
fn hash(f: &mut std::fs::File) -> std::io::Result<String> {
    yori_build_id::hash(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(version: &str, id: &str) -> BuildInfo {
        BuildInfo { version: version.into(), ..info(id) }
    }

    #[test]
    fn a_rebuild_or_a_newer_version_is_accepted() {
        let running = build("0.1.0", "aaaaaaaaaaaa");
        assert_eq!(refusal(&running, &build("0.1.0", "bbbbbbbbbbbb")), None);
        assert_eq!(refusal(&running, &build("0.1.0", "aaaaaaaaaaaa")), None);
        assert_eq!(refusal(&running, &build("0.2.0", "cccccccccccc")), None);
        assert_eq!(refusal(&running, &build("0.10.0", "cccccccccccc")), None);
    }

    #[test]
    fn an_older_build_is_refused() {
        let running = build("0.2.0", "aaaaaaaaaaaa");
        let why = refusal(&running, &build("0.1.9", "bbbbbbbbbbbb")).unwrap();
        assert!(why.contains("older than the running 0.2.0"), "{why}");
        let older_state = BuildInfo { state_format: STATE_FORMAT - 1, ..build("0.2.0", "b") };
        assert!(refusal(&running, &older_state).unwrap().contains("older state format"));
        let older_holders = BuildInfo { holder_revision: holder::REVISION - 1, ..build("0.2.0", "b") };
        assert!(refusal(&running, &older_holders).unwrap().contains("older holder protocol"));
    }

    #[test]
    fn another_generation_is_refused_either_way() {
        let running = build("0.1.0", "aaaaaaaaaaaa");
        let next = BuildInfo { generation: holder::GENERATION + 1, ..build("1.0.0", "b") };
        let why = refusal(&running, &next).unwrap();
        assert!(why.contains("generation 2") && why.contains("can't move"), "{why}");
        assert!(refusal(&next, &running).is_some());
    }

    #[test]
    fn a_build_id_follows_the_bytes() {
        let dir = std::env::temp_dir().join(format!("yori-version-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::write(&a, b"the same bytes, more than eight of them").unwrap();
        std::fs::write(&b, b"the same bytes, more than eight of them").unwrap();
        assert_eq!(build_of(&a).unwrap().build, build_of(&b).unwrap().build);
        std::fs::write(&b, b"the same bytes, more than eight of them!").unwrap();
        assert_ne!(build_of(&a).unwrap().build, build_of(&b).unwrap().build);
        assert_eq!(build_of(&a).unwrap().build.len(), 12);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
