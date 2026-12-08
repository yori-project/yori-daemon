//! The end `yori-scenario` runs: every scenario of the daemon's end (all but
//! the app's end's); `yori` built here, or the build
//! `YORI_BIN` names; the relay program `YORI_RELAY_BIN` names, else the
//! latest release's (or the one `YORI_RELAY_RELEASE` names), fetched and
//! checked; before the runs, the static Linux build a server is
//! given; in every world, the daemon's own checks of its files, its shared
//! build and its server build ([`hooks`]); and for the app's end's runs,
//! that static build (`yori-scenario build server`).

use crate::builds::{prepare_server_build, server_build_for_others, server_build_saying, workspace};
use crate::daemon_files::DaemonFiles;
use crate::shared_build::SharedBuild;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use yori_scenario::EndHooks;
use yori_scenario::runner::programs::{Origin, Program};
use yori_scenario::runner::{Build, End, Release, build_yori};

/// What this end's runner calls itself, and the end its hooks are.
const RUNNER: &str = "yori-scenario";

/// The end `yori-scenario` runs.
pub fn end() -> End {
    let yori = Program::yori(Origin::Built(|| build_yori(&workspace())));
    End {
        name: RUNNER,
        catalog: crate::all,
        programs: vec![yori, relay()],
        before_runs: |scenarios, ready| {
            prepare_server_build(scenarios, yori_in(ready));
            Ok(())
        },
        hooks: hooks(),
        needs: Vec::new(),
        builds: vec![Build { name: "server", built: |ready| server_build_for_others(yori_in(ready)) }],
    }
}

/// The relay program, `yori-relay`: the build `YORI_RELAY_BIN` names, else
/// a release's ([`Release::relay`]).
fn relay() -> Program {
    Program {
        name: "yori-relay",
        named_by: yori_test_relay::RELAY_BIN_VAR,
        needed: |_| true,
        origin: Origin::Released(Release::relay()),
        used: yori_test_relay::use_program,
    }
}

/// `yori`, among the programs ready for a run: every run of this end uses
/// it, so it is always there.
fn yori_in<'a>(ready: &'a [(&'static str, PathBuf)]) -> &'a Path {
    ready.iter().find(|(name, _)| *name == "yori").map(|(_, path)| path.as_path()).expect("every run uses yori")
}

/// The daemon's end's hooks into every world:
/// its checks of the daemon's own files, the run's one shared copy of
/// `yori`, the static Linux build for servers made from this workspace, and
/// which of its scenarios may wait ([`crate::WAITING`]).
/// The runner gives them to its worlds; a test that makes worlds of its own
/// gives them with `yori_scenario::use_end_hooks`.
pub fn hooks() -> EndHooks {
    EndHooks {
        end: RUNNER,
        checks: Some(Arc::new(DaemonFiles)),
        builds: Some(Arc::new(SharedBuild)),
        server_build: Some(server_build_saying),
        waiting: crate::WAITING,
    }
}
