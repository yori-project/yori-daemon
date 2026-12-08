# yori-daemon-scenarios

Tests only: the daemon's end of the scenario harness, and
every scenario without app people, run by its own runner, `yori-scenario`.

The harness's core is `yori-scenario` (`crates/scenario`): the world of a
run, process machines, protocol and command-line people, waits, reports and
the runner. This crate adds what only this workspace's daemon, through its
own crates, can do in a run:

- **In-process machines.** `w.machine("studio").in_process()` runs
  `yori_daemon::Daemon` inside the harness, so people join it with an exact
  role (`joins(&m, Role::Editor)`); `.with_process_cap(n)` gives it real
  holder processes, each terminal capped. The core holds such a daemon as
  a kind an end adds (`yori_scenario::DaemonRuntime`).
- **The run's relay.** `w.relay()` starts the relay program, `yori-relay`,
  for the run (through `crates/test-relay`); every machine made after it
  has it as its home relay. `w.meddling_relay()` is the harness's own relay
  that changes, replays or injects packets, `w.stranger(..)` dials a
  machine through its relay from an address of loopback, and `Released` runs a published
  release's relay beside this build (S-137).
- **The daemon's own readers of its files.** At a restart, an update and a
  server's install, the core calls this end's checks of the daemon's lock,
  `update.json` and its name for a build (`DaemonFiles`); each process
  machine's home links to one shared copy of `yori` in the daemon's format
  (`SharedBuild`); and a server's static Linux build is made from this
  workspace. These are the end's hooks (`hooks()`), which its runner gives
  every world, and a test here that makes worlds gives first (a world made
  without them is refused). Its steps that read the daemon's files or log are extension
  traits on the core's `Machine` (`MachineAtRelay`, `MachineProcesses`, …).
- **This workspace's builds, and the relay.** The runner builds `yori`
  here, or takes the one `YORI_BIN` names, and the static Linux build a
  server is given, which it also makes for the app's end's runs:
  `yori-scenario build server` prints its path
  (docs/engineering/scenarios.md, "Running"). The relay is the program
  `YORI_RELAY_BIN` names, else a
  release's `yori-relay` for this system, the latest or the one
  `YORI_RELAY_RELEASE` names, fetched and checked (`yori-scenario fetch
  yori-relay` prints its path); no release before the relay's first has
  one, so such a run says so and runs nothing.
- **One build.** Its manifest holds the One build lines for the daemon's
  crates, and its test `one_build` checks the whole workspace's
  (docs/engineering/testing.md, "One build"). The app's crates' lines are
  the app's end's.

This crate's scenarios' rows are docs/engineering/scenarios.md's "The
daemon's scenarios" section of the catalog.

## Running

```sh
just scenario list                      # its scenarios
just scenario run S-004                 # one id
just scenario run --tag restart         # a tag
just scenario build server              # the static Linux build for servers, its path
just scenario fetch yori-relay          # the relay a run takes with YORI_RELAY_BIN unset, its path
```

The runner's arguments and output are the core's (scenarios.md, "Running").
Its own tests (`tests/`, one binary) check the core through in-process
machines (waits, reports, structure, the answers a terminal gives), the
servers reached by SSH, a killed run leaving no in-process daemon's
programs or relay behind, the catalog and One build.

## How to add a scenario

1. Find or add its row in docs/engineering/scenarios.md, "Catalog", "The
   daemon's scenarios": its id, story, client kinds (`protocol`, `cli`) and
   milestone.
2. Write it in `scenarios/`, in the file of its area, as an async function
   with `#[scenario(id = "S-…", tags = [area, kind, …])]`, its story as the
   doc comment, the row's words. The file starts `use crate::prelude::*;`,
   which brings the core's prelude and this end's steps. A scenario with
   app people is the app's end's: one tagged `app` here fails the catalog
   test.
3. List its static (the function's name in upper case) in
   `scenarios/mod.rs`'s `all()`; one not listed is dead code, which `just
   check` refuses.
4. A step that needs the daemon's own crates goes here, in the extension
   trait of its area (`src/machine/`, or a new trait exported from
   `src/lib.rs` and brought in by the prelude); any other step is the
   core's.
5. See it fail, then pass: `just scenario run S-…`. `cargo test` checks it
   against its catalog row (`tests/catalog.rs`).
