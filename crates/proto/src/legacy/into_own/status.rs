//! The daemon's status, each way: legacy's is Yori's own without the files
//! left alone or set aside, which legacy has no place for, so Yori's own is said in
//! legacy as legacy's ([`crate::DaemonStatus`]).

use crate::legacy::daemon_status::STATE_FORMAT;
use crate::legacy::holder::{GENERATION, REVISION};
use crate::legacy::{BuildInfo, DaemonStatus, EndedTerminal, HolderInfo, TerminalStatus};

impl From<DaemonStatus> for crate::DaemonStatus {
    fn from(s: DaemonStatus) -> crate::DaemonStatus {
        crate::DaemonStatus {
            build: build_of(s.build),
            pid: s.pid,
            holders: s.holders.into_iter().map(Into::into).collect(),
            terminals: s.terminals.into_iter().map(Into::into).collect(),
            lost: s.lost,
            ended: s.ended.into_iter().map(|e| crate::EndedTerminal { name: e.name, code: e.code }).collect(),
            left_alone: Vec::new(),
            set_aside: Vec::new(),
        }
    }
}

impl From<crate::DaemonStatus> for DaemonStatus {
    fn from(s: crate::DaemonStatus) -> DaemonStatus {
        DaemonStatus {
            build: legacy_build(s.build),
            pid: s.pid,
            holders: s.holders.into_iter().map(Into::into).collect(),
            terminals: s.terminals.into_iter().map(Into::into).collect(),
            lost: s.lost,
            ended: s.ended.into_iter().map(|e| EndedTerminal { name: e.name, code: e.code }).collect(),
        }
    }
}

/// A build as legacy says it in a status: its version says the release,
/// and the commit and whether the release pipeline built it when it says
/// them (`0.1.1+a1b2c3d`), as 0.1.1's daemons do.
fn build_of(b: BuildInfo) -> crate::Build {
    let version = yori_version::Version::parse(&b.version);
    crate::Build { release: version.release.to_string(), build: b.build, made: version.made() }
}

/// `b` as legacy says it, by its release alone, with the numbers 0.1.1
/// reads in a status: this build speaks 0.1.1's holder generation and
/// revision, and reads its state format.
fn legacy_build(b: crate::Build) -> BuildInfo {
    BuildInfo {
        version: b.release,
        build: b.build,
        generation: GENERATION,
        holder_revision: REVISION,
        state_format: STATE_FORMAT,
    }
}

impl From<crate::BuildInfo> for BuildInfo {
    fn from(b: crate::BuildInfo) -> BuildInfo {
        BuildInfo {
            version: b.version,
            build: b.build,
            generation: b.generation,
            holder_revision: b.holder_revision,
            state_format: b.state_format,
        }
    }
}

impl From<HolderInfo> for crate::HolderInfo {
    fn from(h: HolderInfo) -> crate::HolderInfo {
        let HolderInfo { build, version, generation, revision, pid, terminals, current, problem } = h;
        crate::HolderInfo { build, version, generation, revision, pid, terminals, current, problem }
    }
}

impl From<crate::HolderInfo> for HolderInfo {
    fn from(h: crate::HolderInfo) -> HolderInfo {
        let crate::HolderInfo { build, version, generation, revision, pid, terminals, current, problem } = h;
        HolderInfo { build, version, generation, revision, pid, terminals, current, problem }
    }
}

impl From<TerminalStatus> for crate::TerminalStatus {
    fn from(t: TerminalStatus) -> crate::TerminalStatus {
        let TerminalStatus { name, holder, approximate, unreachable } = t;
        crate::TerminalStatus { name, holder, approximate, unreachable }
    }
}

impl From<crate::TerminalStatus> for TerminalStatus {
    fn from(t: crate::TerminalStatus) -> TerminalStatus {
        let crate::TerminalStatus { name, holder, approximate, unreachable } = t;
        TerminalStatus { name, holder, approximate, unreachable }
    }
}
