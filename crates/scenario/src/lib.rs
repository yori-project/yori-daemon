//! The scenario harness's core: end-to-end stories with real daemons on
//! isolated scratch machines, and people whose steps and expectations read
//! like what a person does and sees (see docs/engineering/scenarios.md).
//!
//! It owns: the [`World`] of one run (scratch root, machines, people, the
//! transcript and `story.md`) and what an end adds to it ([`Extension`]),
//! [`Machine`]s in process and in-process modes, [`Person`]s with a protocol
//! client, at the real `yori` command line in a PTY, or with a client of a
//! kind an end adds ([`AddedClient`]: the app's end's app people), condition
//! waits with timeouts, scenarios that wait for a later task ([`Waiting`]),
//! scenario registration ([`scenario`]), [`run`], the folder each run writes
//! (`target/scenarios/<id>/<timestamp>/`: a failed run's report, a pass's
//! story and summary), the [`runner`] each end's runner is (selection,
//! parallel runs, its output, the `fast` time budget), and the [`Net`]
//! between a run's machines: a loopback UDP shim that adds latency, loss and
//! partitions. Each scenario crate's tests check it by the
//! same rules ([`crate_checks`]).
//!
//! Isolation rules it enforces: every machine's home is under one scratch
//! root `/tmp/yori-<random>`, everything it starts gets `YORI_HOME`, it
//! only stops processes it started, and a watchdog stops those if the
//! harness itself dies. There is no sleep anywhere: every wait is for a
//! condition, woken by messages (or a CLI person's terminal output) arriving.

#![warn(missing_docs)]

mod across;
mod answers;
mod build_placing;
mod builds_said;
mod chat_home;
mod cli;
mod client;
pub mod crate_checks;
mod daemon_checks;
mod end_hooks;
mod extension;
pub mod fetching;
pub mod holders;
pub mod killed_harness;
mod lan;
mod machine;
mod middle;
mod net;
mod paths;
mod pending;
mod person;
mod release_build;
mod release_host;
mod release_serving;
mod report;
mod run;
mod run_release_host;
pub mod runner;
mod scratch;
mod screen;
mod server;
mod slice;
mod stand_ins;
mod story;
mod transcript;
mod wait;
mod watchdog;
mod web_server;
mod world;

pub use across::TRANSPORT;
pub use answers::Answering;
pub use build_placing::PlacesBuilds;
pub use client::secs;
pub use daemon_checks::DaemonChecks;
pub use end_hooks::{EndHooks, use_end_hooks};
pub use extension::Extension;
pub use machine::builds::{Preparing, builds_dir, next_build_of, remove_builds, write_executable};
pub use machine::runtime::{AddedHolders, AddedKind, AddedStart, DaemonRuntime, Grants, StartAdded};
pub use machine::starting::tmp_dir;
pub use machine::{Machine, MachineBuilder, Mode, Said, a_client_on_loopback, forwards_listen_at, has_exited};
pub use middle::Mallory;
pub use net::{
    Counts, FLOWS, LINKS, LOWEST_PORT, Link, LinkEnd, LinkRecord, MAX_DELAY, MAX_PARTITION, Net, NetRecord,
    QUEUE_BYTES, QUEUE_DATAGRAMS,
};
pub use paths::{
    YORI_BIN, built_alongside, set_by_cargo_for_its_package, target_dir, use_yori, version_of, yori_binary,
};
pub use pending::Waiting;
pub use person::added_client::{AddedClient, PinDrag};
pub use person::{
    BuilderParts, ChatRead, FileRead, Forward, Invite, Pane, Person, PersonBuilder, Program, Removal, Run, Shows,
    StartedServer, Terminal, typing,
};
pub use release_host::ReleaseHost;
pub use report::{PASS_SUMMARY, PASSES_KEPT, REPORT_SCHEMA, REPORTS_KEPT};
pub use run::{Outcome, Pending, RunOptions, SCENARIO_TIMEOUT, Scenario, ScenarioFuture, Skipped, run, run_with};
pub use run_release_host::{RunReleaseHost, ServedReleases, serve_releases};
pub use server::{
    ACCOUNT, DOCKER_PREFIX_VAR, NEED_DOCKER_VAR, SERVER_BUILD_VAR, Server, ServerBuilder, SshSetup, reaches_servers,
    says_version, server_build_version, server_build_wanted, use_server_build,
};
pub use slice::MachineSlice;
pub use stand_ins::{EDITOR_OPENED, FAKE_AGENT, FAKE_EDITOR};
pub use transcript::{
    AppRecord, ClientKind, MachineRecord, PersonRecord, ScreenRecord, Step, StepResult, Steps, Transcript,
};
pub use wait::{CHECK_TIMEOUT, Expect, PROCESS_TIMEOUT, PROMISE_HEADROOM, poll, promised};
pub use watchdog::Tracker;
pub use web_server::WebServer;
pub use world::World;
pub use yori_proto::Role;
pub use yori_scenario_macros::scenario;

/// What a scenario file needs: `use yori_scenario::prelude::*;`.
pub mod prelude {
    pub use crate::{
        Answering, CHECK_TIMEOUT, Forward, Link, Machine, Person, Program, Removal, Role, Server, Shows, Terminal,
        WebServer, World, promised, scenario,
    };
    pub use anyhow::Result;
    pub use std::time::Duration;
    pub use yori_proto::{AgainstDefault, AgentNeeds, AgentState, BranchOutcome};
}
