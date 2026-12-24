# yori-scenario

The scenario harness's core: end-to-end
stories with real daemons on isolated scratch machines, and people whose
steps and expectations read like what a person does and sees
(docs/engineering/scenarios.md). It is the published library both ends
build on, and knows neither: it reaches a machine only through the
daemon's interface for tests (the `yori` program, its socket and the files
`yori-net` reads), never through `yori-daemon` or the app.

It holds the world of a run and its watchdog, process machines (`yori
daemon`), protocol people (the daemon's protocol, through `yori-proto`)
and command-line people (the real `yori` in a PTY, read through
`yori-vt`), condition waits, the network shim and the LAN between a run's
machines, servers reached by SSH (its sshd fixtures compiled in, with no
`curl` or `wget`), web servers on a machine's loopback for its forwards, a stand-in release host, the run's release host (every
process of a run fetches releases there, `YORI_RELEASES`), the fetching of
a published release, the transcript,
`story.md` and reports, and the runner each end's binary is
(`runner::command_line`). The catalog checks each end's tests make are
here too (`crate_checks`), so the rules live once.

## The ends

Process machines default to `/bin/sh`. Tests that must avoid login profiles can
select an absolute executable with `w.machine("studio").shell(&fixture_path)`.
The selection follows startup, restart and harness yori commands. Added machine
kinds receive the explicit option in `AddedStart.shell` and must honor it or
refuse it without mutating the process-global environment.
This unpublished `AddedStart` field requires downstream exhaustive literals and
patterns to be updated; it is not a Rust source-compatible struct extension.

- **The daemon's end**, `crates/daemon-scenarios` (`yori-scenario` runner):
  in-process machines, the run's relay, and every scenario without app
  people.
- **The app's end**, the app's `yori-app-scenarios` (`yori-app-scenario` runner):
  app people, the run's display, and every scenario with app people.

## How an end joins the core

An end adds to the core only at these seams, and each is a public trait or
type here:

- **A kind of machine** (`DaemonRuntime`, made by an `AddedKind` that
  `MachineBuilder::added` takes): how its daemon starts, stops, admits a
  person and keeps their grants. An end offers it as an extension trait on
  `MachineBuilder` (the daemon's end's `.in_process()`).
- **A kind of client** (`AddedClient`): what a person of that kind does in
  the steps every person takes (opening a session, typing, taking control,
  seeing a screen, pinning), and what their report keeps. Its own steps are
  extension traits on `Person`.
- **What a world adds** (`Extension`, `World::extension`): a value of the
  end's, ended with the world, every process it starts guarded by the
  watchdog (the run's relay, the display and its apps). Its accessors are
  extension traits on `World` (`w.relay()`, `w.display_pid()`).
- **Hooks into every world** (`EndHooks`): its checks of a daemon's own
  files (`DaemonChecks`), how it places a machine's build (`PlacesBuilds`),
  how it makes a server's static Linux build, and which of its scenarios
  may wait for a later task (`Waiting`: its catalog's `MAY_PEND` and
  `UNBUILT`). A process takes one end's (`use_end_hooks`, which its runner
  calls): a world made before any is refused, and so is a second end's.
  An end that knows none of the daemon's files (`EndHooks::none`) checks
  what the daemon says instead, and its servers get only the build
  `YORI_SERVER_BUILD` names, which must say the run's `yori`'s version.
- **The runner** (`runner::End`): its catalog, the programs its runs use
  and where each comes from (`runner::programs::Program`: a build a
  variable names, else the end's own build or a release's, fetched and
  checked, `runner::Release`, which `fetch <program>` fetches and prints
  the path of), what it does before its runs (the app's end gives the
  run's release host what it serves, `serve_releases`), its
  hooks, and what passes between the ends, by names it gives: what its
  runs need that another end makes (`runner::Need`, which `needs`
  prints), and what it makes for another's (`runner::Build`, which `build
  <name>` makes and prints the path of). Its binary is `fn main` calling
  `runner::command_line`.

An end's scenario files start `use crate::prelude::*;`, a prelude that
re-exports this crate's `yori_scenario::prelude::*` and adds the end's own
traits; the `#[scenario]` attribute (`crates/scenario-macros`) names
`::yori_scenario`, so an end depends on this crate under that name. Each
end's README says how to add a scenario there.

## Tests

`cargo nextest run -E 'package(yori-scenario)'`: the unit tests, and its
own integration tests (`tests/`, one binary) on process machines and
protocol and CLI people: the network shim and a killed harness leaving
nothing behind. The ends test it further through their own kinds.
