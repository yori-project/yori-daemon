# Scenario testing: how agents check their own work

Status: **Agreed**

A scenario is an end-to-end story with real processes: one or more
machines, each running its own daemon, and people using real clients. The
scenario says what each person does and what each must then see. It's how
an agent proves a feature works the way a person would experience it,
without a person watching.

**The rule:** a task isn't done until its scenarios pass.

**Scenarios are user stories, not bug reports**. Keep
them few:

- Every scenario is a row in the catalog below, describing behaviour a
  person would notice. The catalog only grows through a gate the owner
  has locked.
- A bug is fixed and proven by the **smallest test that catches it** (a unit
  or daemon integration test). If only an end-to-end check can catch it,
  add a check to the existing scenario for that story. Never add a
  scenario for one bug.
- Prefer one scenario that walks a whole story over several that each
  check one step.

## Concepts

| Harness word | What it is |
|---|---|
| `World` | One scenario run: a temp root, the machines and people in it, the network between them, and the transcript. |
| Scratch root | The run's one temp directory, `/tmp/yori-<random>`. Every machine's home is inside it (the harness refuses any other); it is deleted after the run. |
| `Machine` | An isolated daemon with its own `YORI_HOME` under the scratch root. **Process** mode runs the real daemon binary; **in-process** mode runs the daemon inside the harness so protocol people can join with an exact role (Viewer, Editor) before networking exists; it also listens on its Unix socket as `yori daemon` does (everyone there is an owner), so CLI people use it like a real machine. The shipped binary never gets a way to claim a role. Stopped at the end of the run. |
| Watchdog | A tiny child process that kills the run's daemons and holders and deletes its scratch root if the harness itself dies. |
| `Person` | An actor with a name, identity and one or more clients. |
| App person | A person using the real app through its automation socket, on the run's display server. |
| Display server | The run's own Xvfb (Linux), which every app of the run opens its window on; never the one you're looking at. |
| Client kinds | **protocol** (fast, speaks `yori-proto` directly), **cli** (the real `yori` binary in a PTY, read through `crates/vt`), **app** (the native app via its automation socket, from M5b; part 1 of the app is checked by smoke checks instead). |
| `Program` | What a terminal runs in a scenario: `Shell` (`/bin/sh`) or `Cat`, always with a clean environment. |
| `Net` | The run's network: a userspace UDP shim on loopback, the only path between two machines, whose links add latency, jitter, loss and partitions. Its seed is in the story and the report. See "Across the network". |
| Pending | A run of a scenario that needs something a later task builds (S-037 needed the network transport until it was built): it ends before any step, neither passed nor failed (`PEND`). |
| Skipped | A run of a scenario this host can't run (S-036 where there is no Docker, S-137 where no release runs): neither passed nor failed (`SKIP`), saying why. Only a scenario tagged `ssh` or `released` may be skipped. |
| `Server` | A run's server reached by SSH: a Docker container running sshd, made for the run and removed at its end (and by the watchdog if the harness dies). Not a machine: it has no daemon of the harness's, only what `yori connect` installs there. |
| Step | One thing a person does (`types`, `asks_to_drive`) or checks, recorded with its timing and result. |
| Expectation | A condition on what a person sees, awaited with a timeout: screen text, presence, driver, title, an error, a refusal. |
| Transcript | Every step of a run and what each person was shown. `story.md` and failure reports are written from it. |
| Run folder | The folder every run leaves in `target/scenarios/<id>/<timestamp>/`: a failure report, or a pass's `story.md` and one-line `summary.txt`. The last 5 failures and the last 5 passes of an id are kept, counted apart. See "What's kept". |
| Failure report | The run folder of a failed run: `report.json`, `story.md`, each person's screens, titles and presence, and each machine's home with its daemon log. See "When a scenario fails". |

## Writing a scenario

Scenarios are Rust async functions in an end's `scenarios/` folder, one
file per area (`sharing.rs`, `control.rs`, `network.rs`, `agents.rs`): a
scenario with app people in the app's end, whose files
start `use crate::prelude::*;`, every other in
`crates/daemon-scenarios/scenarios/`, whose files start the same way: each
end's prelude is the core's, `yori_scenario::prelude`, with its own steps.
Each has a catalog id, tags and a one-line story (its doc comment), which
must say what its catalog row (in its end's catalog, the daemon's under
"Catalog") says
(case and a final full stop aside).

```rust
use crate::prelude::*;

/// S-004: an editor asks, the driver hands over.
#[scenario(id = "S-004", tags = ["fast", "control", "protocol"])]
async fn editor_asks_and_driver_hands_over(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;

    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.attach(&t).await?;
    kai.attach(&t).await?;

    alice.types(&t, "echo from-alice-$((40+2))\r").await?;
    kai.sees(&t, "from-alice-42").await?;

    kai.types(&t, "echo ignored\r").await?; // Kai watches: dropped
    kai.asks_to_drive(&t).await?;
    alice.is_asked_by(&kai, &t).await?;
    // Asking doesn't move control: Alice's keys, typed after she was
    // asked, still reach the program.
    alice.types(&t, "echo still-alice-$((1+2))\r").await?;
    kai.sees(&t, "still-alice-3").await?;
    alice.drives(&t).await?;
    alice.hands_over(&t, &kai).await?;
    kai.drives(&t).await?;
    alice.is_watching(&t).await?;

    kai.types(&t, "echo from-kai-$((6*7))\r").await?;
    alice.sees(&t, "from-kai-42").await?;
    alice.never_saw(&t, "ignored")?;
    Ok(())
}
```

Then list it in `scenarios/mod.rs`. The `#[scenario]` attribute
(`crates/scenario-macros`) turns the function into a `pub(crate) static`
named after it in upper case (`EDITOR_ASKS_AND_DRIVER_HANDS_OVER`); one
that isn't listed is dead code, which `just check` refuses. Tags are lower
case. One of them is the client kind the scenario uses (`protocol`, `cli`
or `app`), which the catalog sync test checks against the row. `fast`
marks quick cases for `just scenarios fast`. All run in the coordinator's soak (testing.md, "Where tests run"). A `fast`
scenario takes under 5 s (`yori_scenario::runner::FAST_BUDGET`): one
that takes longer is flagged by the runner (see "Running"); make it
quicker or drop the tag.

**Machines.** `w.machine("studio").await?` runs the real `yori daemon`;
everyone who joins it is an owner, as on a real machine's socket.
`w.machine("studio").in_process().await?` (the daemon's end's,
`crates/daemon-scenarios`) runs the daemon inside the harness, so `w.person("kai").joins(&studio, Role::Editor)` can give an exact
role. Use in-process machines for scenarios with viewers or editors, and
process machines when the story is owners only. The harness is their
transport (D18): an owner is granted Owner of the machine; a viewer or an
editor a grant of their role in each session they join (attach to, end
or list a terminal of), added as they do, as an invite would. A person's
`start` makes a session of that name with one terminal (`demo/1`), which
the story calls by the session's name; `starts_another(&t, program)` (a
protocol person) starts another terminal in `t`'s session, which the story
calls by its address (`pair/2`).
`w.machine("studio").with_process_cap(32).await?` is an in-process machine
whose programs run in real `yori holder` processes (in the machine's own
slice, when there is a user manager), each terminal capped at that many
processes: a tiny test cap the harness sets in the daemon's config, which
the shipped `yori` has no switch for (S-029; testing.md, Safety).
`studio.has_cgroups()` says whether its terminals get cgroups of their
own (Linux with a user manager) or the per-user fallback.
`studio.processes_of(&t, pid)` is what `t`'s program (`pid`, printed with
`echo $$`) runs in the session it leads, as `ps` shows anyone on the
machine: `are_at_most(n)` and `are_all_gone()` check it at once, and
whatever is still running from it when the run ends is ended.

**CLI people.** `w.person("alice").cli().owner_on(&studio)` is someone at
the real `yori` command line. Each command they run (`yori new`, `yori
attach`, `yori ls`, `yori kill`) opens its own window: an 80x24 PTY running
the real binary with the machine's `YORI_HOME` and a clean environment,
read on its own thread into `crates/vt`, so their screen and window title
are exactly what a person would see. The same steps press the CLI's real
keys: `asks_to_drive` and `takes` are Ctrl-] t, `hands_back` Ctrl-] r,
`detach` Ctrl-] d (it waits for `[detached]` and for `yori` to exit), and
`hands_over` Ctrl-] y, which hands to whoever asked, so the step first
checks their title shows that person asking. `start` is `yori new`, which
attaches them too; `start` and `attach` return once the title says who
drives (the CLI passes keys on only from then). `ends` is `yori kill`, `removes` is `yori rm`, and
the listing checks run `yori ls`, again only after one of their terminal
windows shows something new. Who drives and who is here are read from the
title (`yori pair · kai drives · with kai, bob · ^] ? keys`, with the
program's own title after the session when it set one: `yori pair · make ·
kai drives · ...`); `is_refused`
looks at notes in the title and at what a command printed as it gave up.

The local socket makes everyone an owner, so a CLI person is always one.
For a story with roles, use an in-process machine with protocol people as
the editors and viewers, and CLI people as its owners:

```rust
/// S-004: an editor asks, the driver hands over.
#[scenario(id = "S-004", tags = ["fast", "control", "cli"])]
async fn editor_asks_and_driver_hands_over_at_the_command_line(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?; // the real yori, in a PTY
    let kai = w.person("kai").joins(&studio, Role::Editor).await?; // over the protocol

    let t = alice.start(&studio, "pair", Program::Shell).await?; // `yori new pair`: attached, drives
    kai.attach(&t).await?;
    kai.asks_to_drive(&t).await?;
    alice.is_asked_by(&kai, &t).await?; // her title: "... kai asks to drive: ^] y ..."
    alice.hands_over(&t, &kai).await?; // presses Ctrl-] y
    alice.sees_driver(&t, &kai).await?; // her title: "yori pair · kai drives · ..."
    kai.types(&t, "echo from-kai-$((6*7))\r").await?;
    alice.sees(&t, "from-kai-42").await?; // on her real screen
    Ok(())
}
```

A CLI person's windows are process groups the watchdog guards, killed and
reaped when the run ends. They run `yori` only while the machine's daemon
is up: with no daemon answering, `yori` would start one of its own that the
harness didn't start (`yori stop`, which never starts one, is
the exception: the harness runs it, through `studio.yori`, whether a
daemon is up or not).
A process machine's daemon can restart (S-023):
`studio.restarts_onto_a_new_build()` does what `just install` does: a copy
of `yori` whose build salt differs (another build that behaves the same)
runs `yori restart`; the machine then runs that build.
`studio.daemon_crashes()` SIGKILLs the daemon (nothing is saved) and
`studio.daemon_starts_again()` starts it on the latest build. Programs keep
running in their holders throughout. People's protocol connections end
with the daemon (they don't reconnect; `yori attach` does), so the story
continues with someone joining afterwards. Holders outlive daemons, so the
machine stops them too when the run ends, and the watchdog kills them if
the harness dies (their record is `holders/<pid>.sock` in the scratch home).
When a person restarts the daemon from inside a terminal (`yori restart`,
or `studio.install_command()`, what `just install` runs, typed into it),
the daemon that starts isn't the harness's: once the restart has said it's
done, `studio.takes_on_its_restarted_daemon()` takes it on. Copies of the
binary for new builds, and the scratch install dir, go on disk under
`target/scenario-builds/`, not in `/tmp`, and so do the copies the
machine's daemons keep for their holders (the scratch home's `builds/` is
a link to `home-builds/` there).
When a person stops the daemon (`yori stop`, S-138),
`studio.daemon_stopped_cleanly()` waits for the harness's own child to
exit by itself and stops guarding it, signalling nothing: it fails unless
the daemon exited 0, not by a signal, its `daemon.sock` is gone and its
lock is free (the daemon's end checks the lock). Then
`studio.runs_yori_starting_its_daemon(&["ls"])` runs a `yori` that starts
a daemon, with what the run gives every daemon (its network, its release
host, its slice), and takes that daemon on as it does one `yori restart`
started; or `studio.daemon_starts_again()` starts it. A machine whose
daemon is a release's, fetched and checked by its end, is
`w.machine("studio").running(released.yori())`: its daemon, its holders,
its daemon started again and its CLI people run that `yori`, a copy
installed in the machine's scratch install folder (`bin/` beside its
builds), as a person installs a release; a CLI person given
`.cli_running(&yori)` runs that one instead, whatever the machine's.
`.started_by_its_service_manager()` starts its daemon as the user unit or
launch agent `yori connect` writes does (`yori daemon --service`), every
time, so asked to restart it restarts in place, keeping its pid.
`studio.installs_as_an_update(&yori)` installs another `yori` there as
`yori update` installs a release it has fetched and checked: a copy beside
the installed one is asked `yori restart --check`, then renamed over it,
and the installed `yori restart` run, both of which must succeed; the
harness then takes on the daemon, the same process restarted in place
where its service manager started it, else the one the restart started,
and checks that it runs the build installed: the build id the copy's
`yori --version` says.
Before `yori restart --check`, the copy's `yori --version` must read as every
release's `yori update` reads it: `yori <release> (<commit>)`, or
`(<commit>, local build)`. Every restart the harness runs or is told of
(`restarts_onto_a_new_build`, `takes_on_its_restarted_daemon`, an update)
takes the daemon on the same way, in place or a new process, as the
machine was started.
`studio.refuses_restarting_onto(&yori, &["--force"])` runs that `yori`'s
`yori restart --force` and expects it refused: it ends with neither 0 nor
3 (no daemon to hand over to), and the same daemon, by pid and build,
answers afterwards; it returns what was said, for its words. One that
isn't refused, or that leaves another daemon answering, fails the step,
that daemon taken on first so nothing outlives the run.
The daemon's end reads the number each of its state files, screens and
history files says it is at, by their headers as the architecture's
"Persistence" lays them out: `studio.keeps_every_file_at(FileNumbers {
state, structure, screen, history })?` checks at once that each is at its
kind's number, the sessions and terminals files among them, and fails on
a file set aside as unreadable.

**Releases.** No run's daemon ever asks the real releases' host: the
harness writes `check_for_updates = false` in every machine's and
server's `config.toml`. A scenario about noticing a release (S-119)
starts a stand-in host, `w.release_host()`: a web server on loopback
with nothing published, which counts what each machine asks it for.
`studio.sets_check_for_updates(true)` then
`studio.looks_for_releases_at(&host)` restarts studio's daemon (before
anyone joins) fetching from it and checking with its key
(`YORI_RELEASES`, `YORI_RELEASE_KEY`). `host.publishes_a_newer_release()`
makes a release one patch newer the latest (only its checksum list and
signature, which is all a check fetches; its version is returned),
`host.publishes_a_release_signed_by_another_key()` one no machine can
check, `host.is_checked_again_by(&studio)` waits until studio's daemon
has finished a check begun after now, and
`host.was_never_asked_by(&build)?` checks at once. Those stand-ins are
for a debug build (only it takes `YORI_RELEASE_KEY`), and they publish
nothing to install.

**The run's release host** (`run_release_host.rs`) is
where every process the run starts for a machine (its daemons, its CLI
people's `yori`, the app) fetches releases from: each is given
`YORI_RELEASES` naming it (`machine.releases_env()`), so nothing of a run
reaches the real releases' host after the runner's own fetch. It starts
with the run's first machine, on loopback, and serves what the runner
fetched and checked before any run (`serve_releases`), laid out as the
releases' host lays them out: the release of a released `yori` the run
uses, under `download/v<version>/` (with its static Linux build when a
scenario reaches a server), and the latest release for a story that
installs one (S-120), which becomes its latest (`latest/download/`) when
`w.run_release_host()?.publishes_the_latest_release()` says so. A story
that runs a pinned release's `yori connect` has the host serve that
release too, under its version: `w.run_release_host()?.serves(released.its_files())`,
with `Released::fetched_with_its_server_build(version)` (the daemon's end)
fetching its static Linux build beside its `yori`. A release
build checks what it fetches with the key built into it, so the release
checks itself. S-120's machines each
`runs_the_latest_release_stamped_older()`: their daemons restart (`yori
restart`) onto the latest release's own `yori`, its version stamp
rewritten in place to the release before it written as long
(`release_build.rs`: `0.4.38` to `0.4.37`, `0.4.10` to `0.3.10`). Release
order decides nothing, so the stamp keeps no daemon from taking over,
and no `--force` is said. The update then installs the real release from
the run's host.
`studio.is_updated_and_reached_again()` waits for the update its daemon
was asked for, takes on the daemon it restarted onto, and has the
run's network reach it where it listens now. A protocol person
`is_told_the_latest_release(Some(&version))` (or `None`: told that none
is known), `still_knows_the_latest_release_as(&version)?` and
`was_told_of_no_release()?`; a command-line person
`sees_yori_version_say(text)` and `sees_yori_version_say_no_release_is_out()`
(no line says a release is out, whatever else `yori --version` says of
itself, its build among it).

**Programs.** `Program::Shell` is `/bin/sh` with `env -i`, `PS1='$ '` and
`HOME` and `YORI_HOME` set to the machine's scratch home; `Program::Cat` is
`cat` with the same environment. `Program::Default` names no program, so
the daemon starts its user's shell (`yori new <name>` alone): on a process
machine that is `/bin/sh`, from the daemon's clean environment; it's
refused on an in-process machine, whose daemon would start your own shell.
Every person's window is 80x24 until they resize it.

**Steps** do what a person does: `start`, `starts_another`, `tries_to_start` (when it should
be refused), `attach`, `detach`, `types`, `asks_to_drive`, `takes`,
`hands_over`, `hands_back`, `ends`, `resizes_window(&t, cols, rows)`. At
the command line `resizes_window` resizes their window's PTY (so `yori`
hears SIGWINCH) and the terminal they read it in, as dragging the window's
edge would; a protocol person sends `Resize`. A step inside a terminal
needs the person attached to it.

**Protocol people speak this build's protocol version.** Each person's connection
attaches each terminal on a channel of its own (attaching another keeps
the first attached, as the app will), sends a terminal's steps on its
channel, and grants its credit back as it feeds what it was sent to their
screen; `detach` closes the channel, and a terminal that ends has its
channel closed for them. `stops_reading(&t)` makes their client stall on
one terminal, as on a slow link: what arrives for it waits unread and no
credit goes back, so the daemon soon stops sending it; `resumes_reading`
reads what waited and catches up. `is_redrawn` waits until they were sent
a redraw after falling behind, and `was_never_shown_torn_output` checks
at once that, from each redraw on, the numbered lines (`seq`) they were
shown follow one another without a gap (S-020).

**Watching a machine's sessions** (S-021). `subscribes(&machine)` opens a
second connection for the person's app, subscribed to the machine's
sessions: a snapshot, then every event, applied to what it lists, each
seq checked (an owner sees every one, so each is one more than the last;
one repeated, missing or going back is noted). `loses_connection` drops
it, keeping what it was told; `reconnects` connects again and resumes
after the last event it had. `is_told_of(&t)`, `is_told_gone(&t)` and
`is_told_title(&t, title)` wait for what it lists;
`agrees_with_a_fresh_snapshot` waits until it has got as far as a
snapshot the harness takes on a connection of its own, and compares the
two. `was_resumed`, `missed_events_in_the_same_epoch` (a planned
restart), `sees_a_new_epoch` (a crash) and `was_told_every_event_in_order`
check at once. `sees_terminal_listed` and `sees_terminal_not_listed`
subscribe the person's own connection afresh (their grant may give them
more by then) and wait on what its events say. A member who joined
across the network (`joins_with`) subscribes on the one connection they
have to that machine.

**Agents in the listing** (S-070). Over that
subscription, attaching nothing: `is_told_agent(&t, state, needs, turn)`
(`None`: no record), `is_told_agent_says(&t, title, msg)` (the record's
words), `is_told_agent_held(&t, from, to)` (`since`, in seconds) and
`is_told_started_by(&t, name, you)` wait for what the listing says of
`t`; `was_never_told_of(&t)` checks at once that no snapshot or event
ever named `t`'s session.

**Orchestration** (S-074, S-075, S-076). Process machines
(their terminals' `PATH` has the run's `yori`). S-074: inside the stand-in
agent's terminal, `helper` starts helpers (one named `t` with a task, one
of it, one `--outlive`); the listing says each one's parent and starter
and no tab holds it; the parent's end ends all but the one that outlives
it; Kai, an Editor from kai-box, runs a shell in the session whose `yori
run` helper is his to `yori kill`, while `yori kill` of Alice's terminal,
`yori read` of another session and `yori new` are each refused (exit 1);
outside every terminal `yori run` exits 2; a planned restart keeps the
links. S-075: the harness runs `yori` outside every terminal
(`Machine::yori`, its exit code and output, `Said`) to `send` and `wait`,
checking each exit code and `--json` object, a non-reporter waited on
until Ctrl-C ends it, and `wait --helpers` from inside a terminal. S-076:
Alice's agent is a shell in `api`; she types into `api/2` (`cat`) as it
sends (her keys back to back: a pause between them a busy machine
stretched past the quiet second would let the text in between), and the
text lands after her keys; a program that turns
bracketed paste and cursor-key mode on (`cat -v`) shows the paste
bracketed and `up` as `^[OA`; with Kai driving the send is refused (exit
1, `driven_by`); with nobody driving it is delivered and nobody drives
after; `yori read --history 50` prints text only; Mia, a Viewer, reads
(`Person::reads`) and is refused sending (`Person::sends_as_an_agent`).
None is tagged `fast`: each waits on real time (quiet moments, turns).

**Exec, files and put** (S-026…S-028; `person/remote.rs`). A protocol
person runs commands and reads and writes files on their machine without
a terminal: `runs(&machine, argv)` (waits for its end),
`starts_running(&machine, argv)` and `starts_running_with(..., timeout,
stdin)` (carry on while it runs) return a `Run`; `was_shown(&run, text)`,
`was_shown_on_stderr`, `sees_it_end`, `sees_it_exit_with(&run, code)`,
`sees_it_time_out` and `sees_its_output_cut` wait on what its channel
says; `pid_of(&run)` reads the pid it printed first (`echo $$`), for
`machine.processes_of_run(&run, pid)` (`are_all_gone` at once, or
`end_soon`, which waits, after `hangs_up` closes the person's app).
Every command gets `HOME` (the machine's scratch home), `SHELL=/bin/sh`
and `PATH=/usr/bin:/bin`. `writes_file`, `reads_file` (its `stamp()` for
`tries_to_write_file(..., stamp)`), `sees_file(&machine, path, bytes)`,
`edits_file`/`tries_to_edit_file(&machine, path, &[(old, new)])` and
`sees_listed(&machine, folder, names)` take paths relative to the
machine's home; uploads send their bytes only within the credit the
daemon grants back. `puts(&t, name, bytes)` returns where the file
landed, `tries_to_put` is for a refusal, and `machine.has_private_file`
and `has_no_file_at` check it in the scratch home. A machine's `TMPDIR`
(where puts go) is its home's `tmp/`. `is_told_the_daemon_can("exec")`
checks the capability its `Welcome` listed.

**S-026…S-028 notes.** On one machine through the
protocol (another machine from M4). **S-026** (a process machine): a
command given input prints to both outputs and exits 3; one writing
1.5 MB to stdout is cut at exactly 1 MiB, the rest dropped, and still
exits 0; one that outlives its 1 s timeout is ended with the background
job it started (nothing left in its session); one still running when
Alice closes her app ends with what it started. **S-027** (a process
machine): a file written, read and edited (two edits in order);
an edit with one old text missing refuses both and changes nothing; a
write only if unchanged since Alice read it is refused once Bob has
written it, and Bob's text stays; 3 MiB written and read back whole,
under the credit both ways; the home's listing holds the files, the
hidden one too. **S-028** (an in-process machine, for roles): Alice puts
a file next to her terminal, it is private (0600 in 0700) and the shell
there reads it at the path she was given; the same name again takes the
next one; Kai, an editor, is refused until he drives it, then may; Vera,
a viewer, is refused; once the terminal has ended it stays listed and a
put is refused (`has ended`), its folder still there, and removing it
(`Remove`) removes its folder. Each also has a
member by key code: Kai (S-026, S-027) and Ken (S-028), each at a
machine of their own (an in-process `desk`), join a session as editors and
are refused running a command (`only an owner of this machine can run
commands`), editing a file (`… can edit files`) and putting a file while
not driving (`only an owner or the driver`).

**Across the network** (`src/net.rs`,
`src/across.rs`, `person/across.rs`). Machines reach each other only
through the run's network, `w.net()`: a userspace UDP shim on loopback,
with no root, no traffic control and no namespaces, which works on Linux
and the Mac alike. `w.net().between(&laptop, &studio)?` is
the link between two machines (made the first time it is asked for, in
either order; it starts clean and lasts the run). For each end it has a
**front**, a socket on `127.0.0.1` at a port the OS picks:
`link.address_of(&studio)?` is where the laptop reaches studio, and the
link passes what arrives there on, from a socket of its own per sender (a
**flow**), to wherever studio's daemon listens, and studio's answers back.
A machine dialing another is given that address and no other, so what the
link does is what the network did:

- `link.latency(d)?` and `link.jitter(d)?` delay each way (a round trip is
  twice the latency), at most 10 s together; jitter never reorders.
- `link.loss(percent)?` drops that share of each way's datagrams, at
  random from the run's seed (the same datagrams of the same traffic for
  a given seed).
- `link.rate(bits_per_second)?` puts a bottleneck on each way: datagrams
  pass it one after another at that rate, with their IP and UDP headers,
  before their latency, and what comes faster waits in the way's queue.
  `link.waits_at_the_bottleneck(&studio)?` says how long what studio
  sends now would wait there: exact, however busy the host is.
- `link.partition()?` cuts both ways and `link.partition_from(&studio)?`
  only what studio sends; `link.heal()?` lets datagrams through again
  (latency and loss stay), and `link.clear()?` takes everything off.
  Everything that arrives while cut is dropped, and so is anything still
  queued that falls due meanwhile. `link.partitions_for(d).await?` cuts
  both ways for `d`, then puts each way back as it was (a one-way cut
  stays): the one step whose time is the network's,
  not a wait for something to happen.
- **Port unreachable** (Linux). A machine
  that is up with no daemon listening answers "port unreachable", and
  the link passes that on as a router would. The answer travels the link
  as that machine's datagrams do: behind what it sent before (a daemon's
  close arrives first), delayed by the way's latency, lost with its loss,
  dropped by a cut. When it falls due, and the machine still refuses a
  byte the link sends it then, that machine's front closes, so the OS
  answers everything sent to its address "port unreachable" itself (the
  address stays the link's, held by a socket that takes nothing). It
  opens again at once when either way is cut (a partition says nothing,
  whatever was refused before it; healed, the machine is asked again),
  and once a byte the link sends the machine every 25 ms is no longer
  refused: it listens again. A sender whose own path died hears nothing
  from a closed front. What a userspace link can't do: a closed front
  refuses every datagram at once, so after the first refusal the ones
  that follow are neither delayed nor lost with the link's loss; and the
  first datagram to a machine that just stopped listening is lost in
  silence. On the Mac, where a socket isn't told, nothing changes: the
  front stays open and silent.
- Each way queues at most 1024 datagrams or 4 MiB, and drops past that as
  a router's full queue does. A front has at most 32 flows (the least
  recently used goes for a new sender) and a run at most 16 links.
- `link.counts(&laptop)?` is what happened to what the laptop sent:
  `arrived`, `delivered`, `lost`, `cut`, `overflowed`, `unreachable` (the
  other end listened nowhere), `refused` (it came from one of the
  network's own sockets, or answered through a flow from anywhere but
  that end's address); `link.until(&laptop, within, |c| ...)` waits on
  them, and `link.cut_more_than(n)?` (a step) checks the link cut
  something, so the traffic went through it. No end may listen at one of
  the network's own sockets: nothing loops. The story and `report.json` have every link's counts.

Each change is a step of the run (`laptop ↔ studio 50 ms of latency each
way`). The story starts with the seed, `Network: seed N`, and
`YORI_SCENARIO_SEED=N` runs with it again; a value that isn't a number
stops the run before it starts.

Every machine's home gets a `config.toml` before its daemon starts,
written by the harness (an in-process machine reads it too, and keeps its
device key and trust store there; `studio.network_settings().await?` is
what its daemon runs with): `[network] listen = ["127.0.0.1"]`, and with
`w.machine("studio").idle_timeout(Duration::from_secs(3))` its
`idle_timeout` and a keepalive of half that (S-037). Where a daemon listens
for other machines it says in `Net` (`yori net`), as `ip:port`;
`studio.learns_its_endpoint().await?` reads it, and from then on the
run's links pass what reaches studio there (`studio.endpoint()`). A
daemon that says it listens on anything but loopback fails the run, and
so does one that is up and doesn't say: it is asked after every start of
a daemon (the first, a restart, a start after a crash or a reboot) and
again when the machine stops.

People across it: `w.person("alice").on(&laptop).connects_to(&studio)`
is Alice at the laptop, connected to studio's daemon as one of its owners
(the laptop must be trusted there: `bob.trusts_the_machine(&laptop)`,
the `TrustAdd` request `yori trust add` sends, by the laptop's own device
key). The harness asks studio where it listens, takes the link's address
for it and dials that with the laptop's key (`across::dial`); from then on
every step and check is the same as for someone at studio. A protocol
person notices the connection itself: `is_on_the_same_connection()`
(checks at once: it never ended), `sees_the_connection_end()` (the daemon
hung up, or the idle timeout ended it), `reconnects_to(&studio)` (their
app connects again, attaches its terminals again and is redrawn),
`never_saw_nobody_drive(&t)` (on their connection now, somebody always
drove it: D26), and
`was_never_redrawn(&t)` (since attaching, everything came live).
`times_the_echo_of(&t, marker)` types a marker and records, as a step of
its own, how long its echo took (recorded, not judged).

The transport is built: `across::dial` dials the link's address
for the other machine with the dialing machine's device key, expecting
the other's, on a loopback socket of its own (crates/net's dialer binds
loopback for a loopback address), with an idle timeout of 5 s and a
keepalive of 1 s of its own (the shorter of the two ends' timeouts holds),
and the stream it hands the protocol client keeps the QUIC connection
open and reads a refusal's reason as its error. Every scenario daemon,
process or in-process, listens on `127.0.0.1` at a port the OS picks
(`YORI_TEST_ANY_PORT`, with `YORI_TEST_STARTED`, which the harness alone sets; an in-process one
through `Config::any_port`), while someone may be let in, said in `Net` as
`ip:port`. `reconnects_to` dials again (asking
studio where it listens first, with a growing wait until the check's
time is up), takes what the old client showed of each terminal (so
`was_shown_an_exact_screen` and the torn-output checks see both), and
attaches each again. Also: `studio.listens_on_no_port()`,
`bob.sees_connected_from(&laptop)` (its `yori net`),
`let the_apps = bob.connections_from(&laptop)` (where each connection
from the laptop's key comes from, at least one) and
`bob.sees_closed(&laptop, &the_apps)` (none of those listed any more,
whatever else from the laptop still is) and
`w.person("mallory").on(&desk).is_refused_by(&studio, reason)`. `w.needs_the_transport()?`
is a no-op now.

**Invites and joining** (`person/invites.rs`). An
owner invites with `alice.invites(&t, Role::Editor)` (`invites_for(&t,
role, d)` for a code that works for `d`): a protocol person sends `Invite`
and waits on its channel, a CLI person runs `yori invite <session> --role
<role>` in a window of its own and reads the code off its screen; either
way the step returns an `Invite` with its `code()`.
`w.person("kai").on(&laptop).joins_with(&invite, &t)` is Kai, at the
laptop, joining `t`'s session with that code through the run's link: as a
protocol person (as the client crate joins) the harness dials studio on
`yori-pair` with the laptop's key, proves the code and runs the exchange;
at the command line (`.cli().on(&laptop)`) it runs `yori join <code>
--name kai`, which finds studio on the run's LAN by the code's tag (at the
link's address), in a window that then shows `t`. Both
people compare the six digits on their screens and say yes only if they
match (the inviter checks the joiner's fingerprint too); then the joiner is
a member with the invite's role, and a CLI joiner's later commands name the
machine (`--on studio`, inserted after the command's name). Every
machine's `config.toml` names it as the story does (`name = "studio"`), so
that is the name it offers and the joiner's home records it under.
`alice.sees_the_invite_end(&invite, "it expired")` waits for the invite to
end saying that; `carol.waits_on(&invite)` has another owner confirm who
joins with a live invite from now on (`InviteWait`), as after a daemon
restart ended the connection that invited, and returns the invite as
hers to confirm; `w.person("kai").on(&laptop).is_refused_joining(&studio,
code, reason)` tries a code and is refused; `alice.removes_member(&kai)`
is `yori trust rm kai --yes` (`Untrust`); `alice.sees_members_trusted(&[
"kai"])` is what `yori trust ls` lists, and `alice.sees_member_trusted_as(
&kai, &t, Role::Editor)` his role there; `alice.reads_the_session_history_of(
&t)` (a protocol owner) is the newest page of the session's history
(`SessionHistory`); `kai.is_refused_reconnecting_to(
&studio, reason)` dials again with his key and is refused. A CLI person's
`starts_another(&t, program)` is `yori new --in <session>`, its address
read off the window's title (`yori pair/2 on studio · …`).

**Servers by SSH** (`src/server.rs`,
`person/ssh.rs`, `fixtures/sshd`). `w.server("studio").reached_from(&laptop)`
is a server the laptop reaches by SSH as `alice@studio`: a container of a
small image built once per host (Alpine, OpenSSH's server, one user
`alice`, no systemd and no glibc, so only a static build runs there). Where
the host has an OpenSSH server of its own (the dev server) the image is
built from `Dockerfile.host`, which copies that sshd in with its
libraries and loader, so nothing comes from the network; elsewhere from
`Dockerfile`, which installs Alpine's. Each run's
container has its own Docker network that reaches nothing outside the
host (no masquerading), `--memory 1g`, `--pids-limit 512`, `--cpus 2` and
no new privileges, an init that reaps orphans (`--init`, as a real server's does: without it a daemon or holder that exits stays a zombie under sshd), and publishes its SSH port and its daemon's UDP port
on `127.0.0.1` only; the watchdog removes both if the harness dies
(`+container`, `+network`). Its host key and alice's authorized key are
made for the run in the scratch root and copied in before it starts
(never on a command line), with the `config.toml` her daemon will read
there: its port, which is the run's link's front for studio, and `lan =
false`. So the laptop's QUIC reaches it only through the run's link
(`laptop ↔ studio`, passing on to the published port).

People reach it with the real `ssh` through the run's wrapper,
`<root>/ssh/ssh` (every CLI window has it as `YORI_SSH`): `ssh -F
<root>/ssh/config`, whose key and known hosts are the run's and which
names no agent, never `~/.ssh`; host keys are checked as ssh does by
default (`StrictHostKeyChecking ask`), so the person answers its question
in the PTY. Without Docker the scenario is skipped (`skipped: no Docker`),
unless `YORI_SCENARIO_NEED_DOCKER` is set (the dev server), when it fails;
Docker names start with `YORI_SCENARIO_DOCKER_PREFIX` (`yori-scenario-`
otherwise). The image stays for the next run, tagged by a hash of what it
was built from.

`laptop.has_the_server_builds()` puts this code's static Linux build in
the laptop's home's servers folder, where a local `yori connect` looks
(`.local/share/yori/servers/linux-<arch>/yori`): `$YORI_SERVER_BUILD`,
which must say the version of the `yori` the run uses, or, on the daemon's
end, the one its runner builds before it runs an `ssh` scenario where
Docker is (`cargo build --release -p yori --target
<arch>-unknown-linux-musl`, as `just server-builds` does; one that fails
fails S-036, saying why). The app's end builds none: with the variable
unset its step fails ("Running", "Between the ends"). Under a released `yori` (its `--version` reads as
released, whatever named it) nothing is placed: a released `yori connect`
sends its release's static Linux build and ignores the servers folder, so
the step says the laptop fetches that build from the run's release host,
which serves it as the runner fetched it, and the server's checks
(`runs_the_build_from`, `server_build_version`) expect that file's SHA-256
and the commit its release's signed list names. A server has no fetcher:
the image leaves out `curl` and busybox's `wget`, and the step that makes
a server fails if `command -v` finds either there (each asked on its
own: busybox's ash stops at the first name it doesn't find), so a
released `yori connect` fetches the build on the laptop and copies it over
SSH, never handing the server an address on the laptop's loopback. The
harness test that needs one (`crates/daemon-scenarios/tests/ssh.rs`, S-996)
builds it the same way before its scenario starts
(`yori_daemon_scenarios::build_server_yori`; cargo builds nothing when nothing
changed), so it never meets one of an earlier commit, which would be
built afresh inside the scenario, nor skips for want of one; without the
musl target it is skipped, saying why. Every scenario that reaches a
server is tagged `ssh` (`tests/catalog.rs` checks it), since the runner
goes by the tag: S-095 once wasn't, so after a commit its run built the
static build inside the scenario, a minute of a run whose steps took
5 s (#172). The step says how long it took, so a build made there shows
as that step's time. Whichever it is, it must say the
version of the `yori` the run uses, as `yori connect` sends no other, read
from that binary itself (`yori --version`, `paths::version_of`), never the
harness's own: the checkout may move to another commit while tests run, and
`yori` be built again with it. A build that says another version is built
again with `YORI_COMMIT` set to that `yori`'s commit (the daemon's end's
`server_build_saying`, in `crates/daemon-scenarios/src/builds.rs`), and a
stand-in build (`laptop.has_as_server_build(|version| …)`) is made from
that version too. `laptop.gets_new_server_builds()` adds one to its salt (another build that
behaves the same, each time). Alice's steps: `connects_over_ssh(&studio)` (`yori
connect alice@studio`), `is_asked_about_the_host_key_of(&studio)` (ssh's
question, with studio's fingerprint, which she compares),
`trusts_the_host_key()`, `is_shown_the_plan_to_install_on(&studio)`,
`is_shown_the_plan_to_update(&studio)`, `is_shown_what_removing_ends(&[…])`,
`confirms_the_plan()` and `answers("n")`, `is_told(text)` (after the
question she answered), `is_told_it_installed_and_connected_to(&studio)`
(and `…_updated_…`), `removes_yori_from(&studio)` (`--uninstall`),
`starts_on_the_server(&studio)` (`yori new --on studio`, in the session
named after her home there) and `attaches_on_the_server(&studio, &t)`.
Studio's checks read the container itself (`docker exec`):
`has_no_yori`, `runs_the_build_from(&laptop)` (the binary's SHA-256, and
that its daemon runs it: the build id its `yori --version` says is the one
the daemon line of `yori holders` names, the harness's core's check for
every end; a build that says none, 0.1.2 and earlier under a released
`yori`, is checked by its SHA-256 alone, and the step says so),
`lets_in_exactly(&laptop)` (added by SSH, no
member, no machine), `is_as_it_was` (alice's home as it was before Yori,
her shell's history aside; nothing of hers running; nothing of hers
outside her home); the laptop's `dials_exactly_the_server(&studio)`.
`studio.fakes_a_user_manager()` puts stand-ins for `systemctl --user` and
`loginctl` in the container (the harness tests' user unit and lingering):
`enable --now` runs the unit's `ExecStart` (`%h` its home) in a session of
its own and keeps its pid as the unit's main process, which
`runs_its_daemon_as_the_units_main_process()` checks the daemon still is.

**Tabs, splits and pins** (`person/structure.rs`). Without
app people, protocol people stand in for an app: their first
structure step or check subscribes their connection, which then follows
every event, so another device's change reaches them as an event, not a
fresh snapshot. Steps, each naming terminals as the story calls them:
`opens(&t)` (the app opens `t`'s session, which has no tabs yet, and gives
it its first, its terminals side by side: `Arrange::Begin`),
`opens_a_tab(&t)`, `splits_beside(&t, &new)` and `splits_below(&t, &new)`
(the pane showing `t`, the new pane showing `new`), `closes_the_pane_of(&t)`,
`tries_to_split(&pane, &new)` (a pane as they saw it earlier, for
`is_refused`), `pins(&machine, folder)` and `drags_pin_onto(&machine,
folder, onto)` (folders under the machine's home, which
`machine.has_folders(&[…])` makes). Checks: `sees_layout(&t, layout)`,
the session written as the story reads it, each tab in brackets, a split
side by side as `a | b` and one above the other as `a / b`, nested in
parentheses (`[api/1 | (api/2 / api/3)] [api/4]`); `sees_pane_of(&t)`
(returns the pane), `sees_no_pane_of(&t)`, `sees_the_same_layout_as(&other,
&t)` (the same tabs, panes and ids) and `sees_pins(&machine, pins)`
(`Group [src/api, src/docs], src/web`). Someone already in the story
connecting from another machine of theirs is the same person on another
device, called after it (`w.person("alice").on(&desktop).connects_to(&studio)`
is `alice at desktop`), with that device's key.

App people, people using the real app, are the app's end's: the app's own
scenarios doc describes them and the stories they are in.

Stories set up as a pairing leaves machines with
`w.pairs(&laptop, &studio)`: studio lets the laptop's key
in (`yori trust add` there) and the laptop dials studio
(`yori machines add`) at the run's link's address for it, run by the
harness before anyone uses them. Every process machine's daemon, and so
every terminal and command on it, runs with `GIT_CONFIG_GLOBAL` and
`GIT_CONFIG_SYSTEM` set to `/dev/null`, so git never reads the host's
settings; `w.machine("studio").without("git")` is a machine whose `PATH`
(its daemon's, its terminals', its commands') is a scratch folder in its
home with every program of `/usr/bin` and `/bin` but git, which its
login profile (`.profile` in that home) sets again after the host's
`/etc/profile`, which may put `/usr/bin` back (a Mac's does).

**S-122 to S-127 notes.** In `scenarios/chat.rs` (S-122,
S-124), `scenarios/chat_kept.rs` (S-123, S-126) and
`scenarios/chat_writers.rs` (S-125, S-127), with `person/chat.rs` and
`chat_home.rs`. Process machines, each person a CLI person at a machine
of their own (`cli().on(&laptop).joins_with`), so each is a home with
its own chat folder, and the session's machine relays across the run's
network. A window following the chat (`follows_the_chat`: `yori chat
<session> --follow`, where `sees_in_the_chat` looks, its rows joined)
stands for a person's app open on it: while it runs, their home's client
lets in whoever its invite let in and passes them the chat.
`says_in_the_chat`, `is_refused_in_the_chat(why)`, `reads_the_chat`
(`--json`'s objects), `lists_the_chat_devices` and `lets_into_the_chat`
(`--add … --yes`) run `yori chat` as the person's own script would, at
the machine they're at (`--on` the session's), so exit codes and
`--json` are exact. In every story Alice is at studio, the session's
machine, so its own device lets each newcomer in, and that welcome is
never joined by itself: each newcomer stops at its offer and
accepts it as a person would. `is_offered_the_chat_by_its_machine`
checks the offer is shown apart, in its words ("the machine that relays
pair's chat (…) wants to let this home in: accepting lets it read"),
with studio's fingerprint and how to accept it, and that nothing of the
chat reads there yet: `yori chat --json` is refused `offered`, reading
no message, and nothing said in it so far is in their window or anything
their home keeps (`keeps_none_of_the_chat`);
`accepts_the_machines_offer` runs `yori chat <session> --accept
<fingerprint>`, which ends once their home is in. S-122: Alice opens the
chat (an owner's device does), Kai and Bo, invited by her, are let in:
Kai by her open chat, Bo, her chat closed, by her `yori invite` itself,
which passes him the chat and says so before it ends; each reads nothing
until he accepts, then all three read each other, Kai what she said
while he was offered, Bo the chat from before him too. S-123: after they
chat, and after Kai's chat was closed while Alice wrote (his next `yori
chat` reads it, in order), nothing under either home but the clients'
`chat/` holds a message's words or either home's chat key, though
studio's daemon keeps the chat it relays (`daemon_keeps_none_of`,
`relays_a_chat`). S-124: Kai, Bo and the tower each read nothing of the
chat while offered it, then, accepted, Bo reads all said before him and
the tower the chat so far; each join shows in everyone's chat by the
device's fingerprint (`(you)` in its own); Kai's role taken away while
his chat is closed, everyone sees him leave, his next `yori chat` is
refused and his home never holds what was said after; the tower, trusted
on studio by hand (`w.pairs`, as `yori connect` does), waits until Alice
lists it waiting and lets it in by hand (her chat closed, and `yori chat
--add`'s connection cut as it passes the chat on,
`YORI_TEST_CHAT_CUT_PASS`: it waits for studio and ends once the tower
has all of it). S-125: a member with a role in another session only is
refused writing to this one as for a session he may not see
(`no_session`); an editor nobody let in yet (Alice's chat closed) is
refused as waiting; once Alice's chat is open again, it and a Viewer are
let in, each accepts studio's offer, and the Viewer writes and is read.
A chat key its device didn't sign is refused by every device in
`crates/chat`'s tests (`keys.rs`, `talk.rs`'s forged messages and bindings), which no
client of Yori's can be made to write. S-126 at the command line:
Alice's laptop, trusted on studio by hand, let in by her and accepting
studio's offer, closes its chat; what she writes meanwhile is there when
it opens again; the session ends, its chat says so, and its kept chat is
still read by the session's id until, as if 31 days had passed
(`chat_sessions_ended_days_ago`, which sets back the time its client
noted the end), the next look deletes it. S-127 at the command line: Kai
reads Alice's message with `--json`, by name and fingerprint; in Alice's
own terminal on studio (started by studio's own user), `yori chat`
sends, marked as from that terminal by the title it set; in a terminal
Kai started on studio it is refused in words saying why, nothing
sent; `yori history` holds none of it. **In the app** (`person/at_app/chat.rs`):
S-126's Lee opens his app on the laptop only after Alice wrote (its
sidebar the rail, so the panel has room open: a window without it
closes the panel), and its chat panel shows what came while it was
closed; S-127's Kai, his app on the same home as his command line (its
sidebar the rail too), opens the panel and reads what was said (his
count goes to 0, as the machine counts it), collapses it, which closes
it, and Alice's next message
is a count of 1 and a notification "studio in pair"; opened again it is
read, and both go. Tagged `chat`, `network`, `cli`, `app`; milestone
M8b.

**S-135 notes.** Pairing's client adds the paired device to every chat
of that machine's sessions it is in. In `scenarios/chat.rs`, with `person/pairing.rs` and
`person/chat.rs`. Alice, at studio, keeps her session's chat open and
opens a pairing window there (`yori pair`); Dee, at the tower, pairs
with studio from the command line (`yori pair --nearby`), both
comparing the code. Alice's `yori pair` remembers the tower as let into
every session on studio before it says it paired, as the app's pairing
does, so her chat lets the tower in by itself once Dee's chat waits
there, with nobody using `--add`. Studio's own device let it in, so
Dee's home is offered the chat, apart, and reads nothing of it until she
accepts; then she reads what Alice said before the tower
paired and they write to each other. Tagged `chat`, `network`, `cli`;
milestone M8b.

**S-137 notes.** In `scenarios/released.rs`, tagged `released`. It runs
release 0.4.38, the last before the relay was untangled, beside this build:
`crates/daemon-scenarios/src/released.rs` fetches it once, through the runs'
fetcher (`crates/scenario/src/fetching.rs`, under a temporary name renamed
into place once it checks), into
`${XDG_CACHE_HOME:-~/.cache}/yori/releases/0.4.38` and checks it with the
release key built into `yori-release` every run, never a stand-in. With
no network it uses the cache, and fails saying why if the release isn't
there. Where no release runs (any system but Linux x86_64 and aarch64 and
macOS on Apple silicon), it is skipped, saying so.
- Its first run starts that release's `yori relay` on loopback with a key
  of its own. Two machine ends of this build (`yori-relay-client`) reach it
  by its pin: one listens, the other dials, and a packet passes each way.
- Its second run, a released daemon dialing through this build's relay,
  is the relay's own test now, in its repository, against release
  0.4.38's daemon and the latest's. It ran beside it here, and was seen failing with a relay that
  refuses every dial, before the run went.
- It is seen failing with `ToRelay::Dial`'s two fields written in the
  other order (in the relay protocol crate, `yori-relay-protocol`): a
  relay of 0.4.38 reads this build's dials wrong, and this build's relay reads the
  release's wrong, so both runs (now this run and the relay's own test)
  fail (and the fixed-byte test,
  `frames_are_the_bytes_releases_before_wrote`, with them). Writing a
  version other than 2 still fails both runs, but only because the
  release's relay and machine check it: this build's relay and
  machines no longer read it, which their own tests show, so it no longer tells
  this build's frames from the release's.

**S-138 notes.** In `scenarios/stopping.rs`. Alice, at the command line,
has a terminal on studio running a program that prints `tick-<n> pid-<its
pid>` each second. Outside every terminal, `yori stop` prints the stopped
line with the daemon's pid and exits 0; the harness's own child has
exited 0 by itself (`daemon_stopped_cleanly`: not by a signal), its
socket is gone and its lock is free. A second `yori stop` says `no daemon
running in <home>` and exits 0. A `yori ls` then starts a daemon, which
the harness takes on, and Alice sees the terminal listed; Bob attaches,
is told its screen was rebuilt (approximate: a stop saves nothing), and
sees the same program, by its pid, still printing. Tagged `restart`,
`cli`; milestone M9c.
- Its **released** run, tagged `released` too (skipped where no release
  runs, as S-137): studio's daemon, the harness's child, and so its holder
  are the latest release's (`Released::latest()`, fetched and checked as
  S-137's release is), and so is Alice's `yori` there. This build's `yori stop` stops it with the same
  checks, and the release's daemon, started again, adopts the terminal.
- Seen failing with `yori stop` sending SIGTERM in place of SIGINT (both
  runs: the daemon ended by a signal), and, in `crates/yori/tests/stop.rs`,
  with it signalling a daemon that listens before it has taken the
  connection (the starting daemon's test).

**S-139 notes.** In `scenarios/legacy_update.rs`, tagged `restart`,
`released` and `protocol` (skipped where no release runs, as S-137), with
`machine/updates.rs` (`installs_as_an_update`) and, in the daemon's end,
`src/machine/file_numbers.rs`. Studio runs release 0.1.1, pinned
(`Released::fetched`), not the latest: its protocols are legacy, the
protocol major before major 1. Alice, an owner, starts a terminal running
a shell that prints a line of its own, its pid and how the line ends
(`pid-<pid> end-6`: a pid read once the line is whole, and matched with
its end, so a longer pid never passes for it), and another whose shell
prints a line and exits (so its last screen is kept); Bob, a protocol
person at the laptop, joins the first session as an editor with a key
code and watches. Alice reads the session's history: the terminal's start
and Bob's join, and makes another invite to it, as a viewer, which nobody
uses yet. Studio's state files, screens and histories are read by their
headers as `docs/architecture.md` ("Persistence") lays them out: all at
0.1.1's numbers (state 15, structure 1, screens 15, history 2). Then this
build is installed as 0.1.1's `yori update` installs a release once it
has fetched and checked it (0.1.1 is a release build: it takes only a
release signed by the real release key, so no run can serve it this
build; the fetch and checks are 0.1.1's own code, unchanged): this
build's `yori --version` first line reads as `yori <release> (<commit>)`
(or `(<commit>, local build)`), its `yori restart --check` exits 0, and
its `yori restart` succeeds, neither with `--force`. At once, with
nothing waited for (a daemon writes what it converted before it answers
anyone), every state file, screen and history file is at this build's
numbers, each kind's next (state 16, structure 2, screens 16, history 3).
Then Carol, an owner, sees Bob still a member, an editor there, the
history holding every entry it held, and the ended terminal listed; she
attaches to it and reads its kept last screen, exact. Alice's other
invite is still live: Carol waits on it, and Dee, at a third machine,
joins with its key code as a viewer. Carol attaches and sees the same
program, by its pid, with its screen exact, and types into it; Bob
connects again and is shown it exact too. `yori holders` lists 0.1.1's
holder, known by the commit 0.1.1's signed list names (before the version
moves this build says 0.1.1 too), which keeps the terminal running.
Tagged `restart`, `released`, `protocol`; milestone M9d.
- Run twice: studio's daemon started as the harness starts one (0.1.1
  hands over to a new process, which `yori restart` starts), and started
  by its service manager (`started_by_its_service_manager`, `yori daemon
  --service`: 0.1.1 restarts in place onto this build, keeping its pid).
- `yori connect` from a machine of this build, the other way 0.1.1 takes
  it, is S-140's `yori connect` run. The app's Update, its chats and its
  layout are the app's scenarios'; this end drives no app.
- What it doesn't hold yet, and why each waits:
  - A holder older than holder revision 9: every published release's
    holders (0.1.0's and 0.1.1's) speak revision 9, so no run can start
    one. The daemon's tests hold it: a holder of legacy that a test plays
    at revisions 9, 5 and 1, adopted by a daemon with no `.major` file to
    go by, handed over to the next, which drives it, sending nothing past
    its revision (`tests/restart/holder_majors.rs`); a holder of legacy
    released from revision 4 on and running commands from 5 on, and one
    that hangs up between its terminals and where they started reached
    again (`link`'s unit tests); 0.1.1's records read as holders of
    legacy by the state files' golden tests.
  - History at format 1: 0.1.1 writes format 2 only. Its reader is held
    by the golden bytes captured from 0.1.1 and by the history files'
    task.
  - Chat relay files: written only when a session chat goes through a
    relay, and their next numbers are their files' task's; they join this
    story in the round that finishes it, once that task has given them.
  - Pins and tabs: the structure file's number is checked here; what it
    holds, kept across the crossing, joins this story in the round that
    finishes it, with the structure and pins task.

**S-147 notes.** In `scenarios/ports.rs`, tagged `fast`, `ports` and
`protocol`. Alice owns the in-process studio and starts `dev`, a shell;
Kai joins it as an editor; both attach. Neither is told a port. Alice
starts `yori-fake-server` in the shell: its port is told to her within a
second (the promise; the story waits five times it), in her
subscription's listing. Then nothing happens for two seconds, and the
daemon's count of lookups (`Daemon::port_lookups`, for tests only, in no
protocol) stays put, though the server's end is watched; the count is
read after two lookups' delay, for the lookups the server's output began.
Kai is told no ports, in his listing or a fresh one, and his `Ports` is
refused in the daemon's words; Alice's `Ports` lists the server's port.
She ends it from a second terminal (`kill <pid>`, so nothing is typed
into `dev`'s shell): it is told gone within a second.

**S-140 notes.** In `scenarios/legacy_together.rs` and
`scenarios/legacy_connect.rs`, tagged `released` and `cli` (skipped where
no release runs, as S-137), and each run as its parts need: `network`,
`restart`, `ssh`. Release 0.1.1 is pinned. A refusal to go back is
expected in words naming the release this build's daemon runs, "this
machine runs Yori <release>, whose files 0.1.1 can't read: install 0.1.2
or later", the release read from this build's version as the daemon reads
it (0.1.2 once the version moves, 0.1.1 before).
Run five times:
- Pairing both ways: studio runs 0.1.1, the laptop this build; Bob, at
  studio's command line, runs 0.1.1's `yori` (his `yori --version` says
  so), Alice at the laptop's this build's. Bob opens a pairing window and
  Alice pairs the laptop with it, found nearby, and starts and drives a
  terminal there from the laptop; then Alice opens one and Bob pairs
  studio with it, and starts and drives a terminal there. Each machine's
  daemon runs the exchange, so both daemons of each release pair, as the
  one that dials and as the one dialed.
- Pairing both ways through a relay, with no other path between the two
  machines, once through each relay a machine of 0.1.1 meets, both
  started by the run: the deployed one (relay release 0.1.0, pinned),
  which speaks legacy alone, and the latest (the run's relay: the latest
  relay release, or the build `YORI_RELAY_BIN` names or the release
  `YORI_RELAY_RELEASE` names, which name it alone), which speaks major 1
  too. At each, a machine of 0.1.1 and one of this build, made once the
  relay runs, each with its owner at its command line (studio and Bob,
  the laptop and Alice; then workshop and Carol, the notebook and Dee):
  the 0.1.1 owner opens a pairing window for anywhere, and once the relay
  listens for that machine, the other pairs at the `y1:` address it
  shows and starts and drives a terminal there; then the reverse, once
  the relay listens for both. The 0.1.1 machine reaches each relay in
  legacy, this build's in the newest major the relay speaks, and the
  relay carries what they say to each other unread. While the latest is
  older than relay 0.2.0, the first that speaks major 1, it speaks legacy
  alone as the deployed one does: its half is left out, and the story
  says so where it would be.
- Joining both ways: Alice, at studio (0.1.1), invites someone to a
  session there as an editor, and Kai, at the laptop, joins it with this
  build's `yori join` and sees what she types; Bob, at the laptop,
  invites, and Dee, at studio, joins with 0.1.1's.
- Each release's command line with the other's daemon, on one machine:
  first this build's client crate connects to each daemon and settles
  legacy with studio's (0.1.1) and major 1 with the laptop's (this
  build); then Kai runs this build's `yori` at studio (0.1.1's daemon),
  Dee 0.1.1's at the laptop (this build's daemon), each given it with
  `cli_running`; each starts a terminal, types into it, detaches and
  attaches again.
  Then 0.1.1's `yori restart` at the laptop, and `yori restart --force`,
  are refused in those words (`refuses_restarting_onto`), and Dee's
  terminal runs on.
- `yori connect` both ways, with a server (the SSH bootstrap's container):
  the laptop runs 0.1.1, and the run's release host serves release 0.1.1
  with its static Linux build (`RunReleaseHost::serves`), which 0.1.1's
  `yori connect` sends a server. Bob, at the laptop's command line
  (0.1.1's), installs 0.1.1 on studio and starts a terminal there; Alice,
  at the same command line given this build's `yori`, updates studio to
  this build, told the terminal is kept, and attaches to it; Bob's
  `yori connect` again plans to put 0.1.1 back and is refused in those
  words, and studio still runs this build, whose terminal Bob's 0.1.1
  command line reaches.
- What it doesn't hold yet, and why each waits:
  - The app's part (a 0.1.1 app with this build's daemon and the
    reverse): the app's scenarios'; this end drives no app.
  - Moving between releases: it joins with the task that brings pairing,
    joining and moving into major 1, which gives moving its legacy
    speaker.
  - `--force` through `yori update` and `yori connect`: 0.1.1's `yori
    update` can't be pointed at this build (it takes only the real
    release key), and with `--force` it runs exactly the `yori restart
    --force` refused here; 0.1.1's `yori connect` passes no `--force`.

**S-142 to S-146, S-148 and S-149 notes.** In `scenarios/forwards.rs`,
with `person/forwards.rs` in the harness's core; tagged `network` and
`cli` (S-146 `restart` too). Every machine of a run is on this host, so
a machine's servers (`WebServer`, served by the harness at `127.0.0.1`
or `::1` on a port the system picks) are reached at the host's loopback,
which every machine shares, and a run's daemons listen for their
forwards at one address alone (`forwards_listen_at`, set with
`YORI_TEST_FORWARD_ADDRESS`): `127.0.0.2` on Linux, so a machine's port
is free here as it is on a device of its own; elsewhere `127.0.0.1`,
where a server at `::1` leaves its port free (S-145 and S-148 use those). A browser
is a TCP connection to that address: a request, half-closed, and the
page read to its end. Studio and the laptop pair on the run's LAN
(S-144: through the run's relay alone), Bob at studio's command line,
Alice at the laptop's.
- **S-149.** Alice forwards studio's server and opens its page, listed
  as listening. Kai joins a session on studio with a key code from the
  desk (a member there), and his forward is refused in studio's words,
  `only an owner of this machine can open its ports`; none is listed at
  the desk. (A member's port listing is the ports' task's, S-147.)
- **S-142.** Servers at `127.0.0.1` and `::1`, on ports of their own:
  each is forwarded and its page opened.
- **S-143.** The link between the two is a hotel's Wi-Fi, as gate M8f's
  shaped link is: 20 Mbit/s and 30 ms each way. Alice, at the laptop,
  also connects to studio across it with the protocol (`alice at
  laptop`) and types into a shell there for 10 s, a short word at a
  time, each waited for on her screen, the link idle; then Bob's agent
  serves a 1 GiB file on studio, Alice forwards it and her browser
  downloads it, and she types for 10 s more beside the download, which
  goes the way her echoes come. The download carries at least a quarter
  of the link meanwhile, and, at the 99th percentile, nothing waits
  ahead of an echo at the link's bottleneck more than 25 ms and no echo
  takes more than 70 ms longer than alone (gate M8f, Q4: the slow tests'
  bounds). With the forward on the usual congestion control it fails
  (574 ms waited, an echo of 643 ms against 70 alone).
- **S-144.** Through the relay, the page is opened; studio's daemon
  restarts in place, which closes every connection to it, the forward's
  too; once it is at its relay again, the next page is served on a new
  forward connection. Each page goes through the relay: it passes packets
  between the two as it is opened, the forward connection being all that
  goes between them. Neither daemon's log holds the forward's machine
  and port, where it listens here, or the page, nor a line about
  forwards that holds either port, even bare.
- **S-145.** A free port is forwarded at the same port here; another
  program here holds the next server's port on every IPv4 address (the
  wildcard address, as many a dev server binds; bound without listening,
  so studio, on this host too, finds nothing at `127.0.0.1` there and
  reaches its server at `::1`), so its forward listens at
  one the system picks and `yori forward` says that port is taken. Every
  socket listening at either port here is on loopback, as the system
  says (`/proc/net/tcp`, `tcp6`; Linux only).
- **S-146.** `yori forward` has returned, so the forward is the laptop
  daemon's from the start. The server stops: a page is refused at once
  (a reset well under a connection's idle timeout) and the list says
  not listening; it starts again at its port and is reached. The
  laptop's daemon, started by its service manager from the `yori`
  installed there, takes another build installed as `yori update` does
  and restarts in place onto it (keeping its pid): the forward is listed
  at the same port here and serves the page. `--stop` ends it: nothing listens
  there, and none is listed.
- **S-148.** Each refused in the daemon's words, none held after:
  `nothing listens on studio:<port>` (the server stopped), `port <port>
  is taken here` (`--local` at a port another program holds on every
  IPv4 address), `no
  machine is called "nowhere"`, and `studio isn't answering` once
  studio's daemon has crashed. A member's refusal is S-149's.

**S-115, S-117, S-118 and S-121 notes.** In `scenarios/worktrees.rs`, with `person/worktrees.rs` and
`person/worktree_sizes.rs`: the protocol's part of each story, what the
worktrees tab is drawn from, asked for as the app asks (protocol 35: a
protocol person is listed only what can be cleaned up). The app's part
(the icon, the tab, the dialog; S-116 whole) is the app's scenarios'.
Every repository is made in the
machine's scratch home by its owner running git there through `exec`
(no one's own git settings: their home is the scratch home). S-118 has
no `cli` kind (Yori's command line has no worktrees
command). Worktrees
are named by their path from the home. `lists_worktrees`,
`sees_repository` (a repository is listed only while it has a linked
worktree, and never with its own main checkout among its worktrees;
asked for again until it is listed, since a
repository made after the daemon's search shows only after its next,
which an ask starts once the last is `worktree_search_age` old: 1 s on
the short timers), `sees_no_repository` (neither it nor its main
checkout is listed), `sees_worktree` (its branch, its counts against the
default branch and the branch whose merge base it is compared with,
what is uncommitted, and made and last committed to within the run,
against the daemon's own `now`), `sees_terminal_working_in`,
`sees_no_worktree`, `removes_worktree` (what became of its branch; the
list asked for next must have a greater `generation`),
`is_told_sizes_once_measured(machine, paths)` (one `Worktrees`: its
answer lists exactly `paths`, none with a size; then, with nothing sent,
a second `WorktreeList` under the same id with every size: their bytes)
and
`tries_to_list_worktrees` and `tries_to_remove_worktree`, followed by
`is_refused`. S-115: a repository deep in the home with a linked
worktree elsewhere in it and a terminal started there; a worktree made
in a known repository shows at the next ask, a new repository with a
worktree after the next search. S-117: a merged worktree goes with its
branch; one with a
change not committed and one with a submodule are refused in git's
words with nothing changed, then removed with `force`; an unmerged
branch is kept, saying why; the main checkout is refused whatever is
asked, and with no linked worktree left nothing of its repository is
listed. S-118: an editor of a shared session (so an in-process machine)
is refused both requests. S-121: a
repository with two linked worktrees, one holding 2 MB of build output
(random bytes, which no file system stores in less), and one with none:
one ask lists the two, unmeasured, then their sizes come unasked, the
bigger at least its 2 MB; the repository without a linked worktree and
every main checkout are never listed.
Tagged `fast`, `worktrees`, `protocol`; milestone M5l.

**Answering terminals.** The harness's own terminal answers nothing,
unlike a real one. `w.person("alice").answering(Answering { first, rest
})` puts a CLI person in one that answers what `yori attach` asks (each
palette entry, the default colours, DECRQM, DECRQSS, the device
attributes): the first answer a window gives after `first`, every later
one after `rest`, in order, written to the PTY like keys. With
`terminal_has_answered(&t)` a story waits until every answer is in.
S-004's cli variant answers late (`rest` 2.5 s, past the 2 s in which a
terminal that answered nothing is given up on): what Alice types meanwhile
arrives intact, and no answer reaches her shell.
`crates/daemon-scenarios/tests/answers.rs` does the same with the keys that are
easy to get wrong (Alt-Enter, Alt-Backspace, Esc, then Ctrl-] d). Steps that have a reply (`start`, `attach`,
`detach`, `ends`) wait for it and fail if refused.

**Expectations** wait for a condition: `sees`, `drives`, `is_watching`,
`is_asked_by`, `sees_driver`, `sees_nobody_driving`, `sees_members` (who
watches the terminal, its driver among them),
`sees_size(&t, cols, rows)` (its latest `Presence` says that size, its
driver's), `sees_listed_as(&who, &[watching], &[driving])` (the session's
member list says exactly which terminals `who` watches and drives; both
protocol people only),
`sees_title` (their window title contains a text: yori's at the command
line, the program's for a protocol person), `sees_ended`, `is_refused` (the person's latest step was refused with that
reason), `sees_terminal_listed`, `sees_terminal_not_listed`,
`sees_screen_marked_approximate` (after a crash), `terminal_has_answered`
(an answering terminal has sent every answer). Each returns
as soon as it holds, and `.within(Duration::from_secs(20))` overrides its
timeout. `sees_in_holders(text)` (at the command line: `yori holders`
says `text`) returns what it printed. `never_saw`, `was_never_asked`,
`was_never_sent_a_clipboard_read` and `was_shown_an_exact_screen` check
at once. `sees` looks at
the visible screen; `never_saw` and `was_never_sent_a_clipboard_read` at
everything the person was ever shown in that terminal (the latter by
feeding it to a terminal that counts the clipboard reads asked of it).

Guidelines:

- **Write it from the user's side.** Steps are things a person does;
  expectations are things a person sees. No reaching into daemon internals.
- **Every wait has a timeout**: 10 s per check by default (overridable per
  step), 60 s per scenario. It fails with what *was* seen. Anything that
  starts or stops a process waits up to 60 s instead
  (`PROCESS_TIMEOUT`, daemon-testing.md "Sharing the machine"): a `yori`
  command run to its end (`yori kill`, `yori machines`, the harness's
  own), a window's `yori` attaching, its first words or its exit
  (`yori new`, `attach`, `join`, `pair`, `invite`, Ctrl-] d), `yori ls`
  and `yori holders` checked by running them, a terminal started (its
  holder and program) or a command run (`Exec`), an app quitting, the
  processes of a run ending, and a daemon's or holder's exit. A promise
  of time across devices ("within a second") is waited for five times
  over, at most a check's 10 s (`.within_promise(d, promise)`, or
  `promised(d)` on one clock from the action), with what is promised
  named beside it: a real clock on a loaded machine also counts the harness
  looking and the app drawing, and five times still fails what the
  promise rules out (a later refresh, a retry, a timeout). A product
  timer a step waits out is given as its own time and a check's
  (`expires + CHECK_TIMEOUT`), and an instant it is measured from is
  taken before the action when it bounds from below. A restart onto a
  new build (`yori restart`, and the old daemon's exit after it hands over)
  has up to 60 s, since it copies, hashes and syncs whole builds to disk,
  which a busy machine takes well over 10 s to do. The 60 s are the
  story's: the time the harness spends getting `yori` ready for a run
  (building it if it must, the static server build an SSH scenario
  installs when the runner didn't make one, and the one copy of it every home links to,
  made by a process's first machine: read, hashed, copied and synced, 300
  MB for a debug build) is left out of it, and out of the runner's own
  deadline (`run::within_budget`, `machine::time_preparing`). A run of
  S-072 under load once spent 38 s on it before its first daemon started.
- **There is no sleep step.** Every wait is for a condition.
- **Use unique markers** in typed text (`from-kai`), and shell arithmetic
  (`$((40+2))`) when you need to tell the echo of the command from its output.
- **Negative checks run after a positive one that is causally later.** To
  show "Kai's keys were dropped", send them, then send something that does
  arrive, then check the dropped text never appeared. The positive check
  must be caused by something that happened after the daemon handled the
  dropped keys: keys from two people travel on separate connections, so
  put a round trip on the first person's connection (an answer to a
  request, such as `sees_terminal_listed`) between their dropped keys and
  the other person's typing. The same goes for "still drives" or "still
  running": show it with keys typed after the event, not with the latest
  presence, which may predate it.
- **Same scenario, several client kinds** where it matters: a behaviour that
  works over the protocol but not in the CLI or app is still broken. Write
  the other kind as a second function with the same id and that kind's tag
  (S-004 has `editor_asks_and_driver_hands_over` and
  `editor_asks_and_driver_hands_over_at_the_command_line`); `run S-004`
  runs both.

## Running

```sh
just scenarios                                       # every scenario
just scenarios fast                                  # the ones tagged fast
just scenario list                                   # ids, names, tags, stories (--json: one object each)
just scenario run S-004                              # one id (every scenario with it)
just scenario run S-001 S-004                        # several ids
just scenario run --tag control                      # a tag
just scenario run --all --json                       # everything, machine-readable
just scenario run S-004 --repeat 20                  # stress a new scenario
just scenario run --all --jobs 4                     # runs at once (default: half the CPUs)
just scenario build server                           # the static Linux build for servers, its path
just scenario fetch yori-relay                       # the relay a run takes with YORI_RELAY_BIN unset, its path
```

`yori-scenario` runs the daemon's scenarios. `just scenario <args>`
builds it as `just check`'s test build built it, in one `cargo build
--workspace` with `yori`, and runs it with a copy of that `yori` and the
relay program `$YORI_RELAY_BIN` names, else a release's
(`scripts/with-test-yori.sh`), in a capped scope (`scripts/scenario.sh`;
docs/engineering/testing.md, "One build"), so straight after `just check`
it compiles nothing. It exits 0 when every run passed, 1 when one failed,
2 when nothing ran (bad arguments, an id or tag it doesn't hold, a
program it couldn't have). `cargo run -p yori-daemon-scenarios --
<args>` runs the same runner, but resolves features for it alone, so it
first builds a runner of its own, a minute or so.

**Between the ends.** An end's runner may need what another end makes:
`needs <ids> | --tag <tag> | --all` prints one name a line of what that
selection's runs here need (nothing when they need nothing; exit 0, or 2
for bad arguments or an id or tag it doesn't hold), and `build <name>`
makes one of this end's builds for another's runs. The app's end makes no
static Linux build: under a local `yori` its servers get the one
`$YORI_SERVER_BUILD` names, and its `needs` says `server` when its runs
need it. This runner makes it:

- `yori-scenario build server` prints the path of the static Linux build
  that says the version of its `yori` (`$YORI_BIN`, else built here),
  asking cargo for it as `just check` does (`scripts/test-builds.sh`:
  `cargo build --release -p yori --target <arch>-unknown-linux-musl`), so
  after `just check` nothing compiles; built again with that `yori`'s
  commit when the checkout says another. Its path alone goes to stdout, cargo's
  messages to stderr. Exit 0; 1 when it couldn't be built (no musl
  target, say), saying why; 2 for bad arguments.

A runner hides the command it has nothing for: this one's `needs`, as it
needs nothing from another end.

`run` takes ids, or one `--tag`, or `--all`: exactly one of those. An id
or tag that names no scenario is an error and nothing runs; it never
falls back to running everything. `--repeat N` runs each selected
scenario N times; every run happens, and a failure doesn't stop the
others. `--jobs N` runs up to N at once, each on its own thread with its
own runtime and scratch root. `list` shows each scenario's function name
too, because the client kinds of one story share its id. `cargo test`
does not run scenarios.

**Every run ends as a result.** A panic in the harness outside the
scenario (setup, cleanup, writing the story) is a failed run with the
panic's message. A run still going 15 s after the 60 s scenario limit
(a scenario that blocks its thread instead of waiting, so the limit
inside its runtime can't stop it) is a failed run, "still going ... and
didn't stop; it was abandoned"; the runner moves on, and when it exits,
the abandoned thread ends with it and the harness watchdog stops what
that run started. The runner waits for that deadline on its results
channel; it doesn't sleep.

**The binary under test.** Before it runs anything, `run` builds `yori`
(`cargo build --workspace --bin yori`, `--release` for a release runner:
the `yori` `just check`'s test build made, built again only where the
code changed since) and process
machines run exactly the binary cargo reports it built, so they test the
current code, never one an earlier build left in some target directory.
The build goes into the target directory the runner itself was
built in (so `cargo run --target-dir X` builds into `X`), or cargo's
default when it isn't in one. Set `$YORI_BIN` to test a particular
`yori` instead; nothing is built then, and it must be an executable
file. That is the daemon's end; the app's end builds no `yori` and takes
it from a release the same way when `$YORI_BIN` is unset (the latest
joint release's, or the one `$YORI_DAEMON_RELEASE` names). The daemon's
end runs the relay `$YORI_RELAY_BIN` names, else the latest relay
release's `yori-relay` for this system (or the one `$YORI_RELAY_RELEASE`
names), from the relay's own releases, signed as `yori-relay`'s. A runner
fetches each program once, before any run, from its program's releases
(`yori_release::Program::releases`), checked with the release key built
into `yori-release`, into `${XDG_CACHE_HOME:-~/.cache}/yori/releases/<version>/`
(`relay-releases/` beside it for the relay's), each file
under a temporary name renamed into place; a named release runs from the
cache offline, checked again, but the latest can't be known offline, so
the runner says so and runs nothing (exit 2). `yori-scenario fetch
yori-relay` fetches and checks as a run would (honouring the release
variable) and prints the path, for recipes (exit 0; 1 when it couldn't be
had, saying why).

**Output.** One line per run as it finishes, then the totals; with
`--repeat` above 1 or any failure, the pass count per scenario too. A
failure shows the failing step, with control characters from programs'
output escaped (`\u{1b}`, `\r`), then its report folder (`report:`). A
pass shows its folder (`folder:`), where its `story.md` is, only when the
command was a single run (one run of one scenario, say `run S-001`; an
id with two client kinds is two scenarios); otherwise passes are one line
each, and their folders are in the JSON.
Every run has
its own folder (see "What's kept"), so a repeat never overwrites another
run's; a run whose folder couldn't be written shows no path. Paths are
absolute:

```text
PASS S-004 editor_asks_and_driver_hands_over (0.02 s) run 20 of 20
FAIL S-003 an_owner_takes_control_without_asking (10.02 s) run 7 of 20
    expected: bob drives demo
    still not so after 10 s
    ...
  report: /<workspace>/target/scenarios/S-003/20261103T142511.654321Z
  S-004 editor_asks_and_driver_hands_over: 20 of 20 passed
! S-003 an_owner_takes_control_without_asking: 19 of 20 passed
40 runs: 39 passed, 1 failed, in 12.4 s (6 jobs)
```

With `--json`, stdout carries one JSON object per run, one per line, and
nothing else; the lines above go to stderr. `failure` (the failing step,
with what was seen) is left out for a pass, `report_dir` (the run's
folder, pass or fail) when it couldn't be written, and `over_fast_budget`
unless it is `true` (below):

```json
{"id":"S-004","name":"editor_asks_and_driver_hands_over","passed":true,"seconds":0.021,"report_dir":"/<workspace>/target/scenarios/S-004/20261103T142501.123456Z"}
{"id":"S-003","name":"an_owner_takes_control_without_asking","passed":false,"seconds":10.021,"failure":"expected: bob drives demo\n...","report_dir":"/<workspace>/target/scenarios/S-003/20261103T142511.654321Z"}
```

**The `fast` budget.** A run of a scenario tagged `fast` that takes 5 s
or more (`runner::FAST_BUDGET`, one constant) is flagged: a line on
stderr after its result,

```text
SLOW S-001 first_owner_drives_and_a_late_joiner_sees_the_screen took 5.12 s, over the 5 s budget for a fast scenario (run 3 of 20)
```

and `"over_fast_budget":true` in its JSON line; the totals end with
`; N runs over the fast budget (5 s)`, so a log of stdout alone still
shows it. It doesn't fail the run or change the exit code: the scenario
still passed or failed on its own.
A scenario that is flagged should be made quicker or lose its `fast` tag.

If stdout is closed early (`| head`), the runner starts no more runs,
lets the ones in flight finish, and exits as if those were all.

**Pending runs**. A scenario whose story needs tasks that aren't built
yet says so first: `w.needs(&[…])?`, with the roadmap's ids for those
tasks, ends the run there as pending while any of them is in its end's
`UNBUILT` (each task with what it builds), and does nothing once all are
built. Only a scenario that its end's `MAY_PEND` lists with those tasks
may be pending (S-050…S-059 were, each with every task its story needed,
until the last of them, landed: every list is empty now); any other run
that says it is pending fails, and so does one waiting for a task that
is built. Each end keeps both lists in its catalog
(`yori_daemon_scenarios::MAY_PEND`, `yori_app_scenarios::UNBUILT`, …,
given to its worlds and its runner as `yori_scenario::Waiting`), and its
`tests/catalog.rs` checks them (each `MAY_PEND` id one of that end's own
scenarios, of a built milestone's row, listed once, waiting for at least
one task in `UNBUILT`; each `UNBUILT` task in the roadmap and not marked
built there); the app's runs each listed story to see it end pending. A
task that lands takes itself out of `UNBUILT`, and a story whose tasks
are all built comes out of `MAY_PEND`. Such a scenario ends before its
first step as pending: a `PEND` line saying what it waits for,
`"passed":false,"pending":"<what>"` in its JSON line, no run folder, and
in the totals `, N pending`. Pending fails nothing: the exit code is 0
if no run failed. A scenario that failed a step before saying it was
pending is a failure. (S-037 waited this way for the network transport,
`w.needs_the_transport()`, which is built.) S-052, before the task it
waited for landed:

```text
PEND S-052 the_same_workspace_on_a_second_device (0.01 s)
    waits for <task>, files: the folder tree, the file viewer, pins, groups and quick actions
```

`list --json` prints `{id, name, tags, story}` per scenario.

**Skipped runs**. A scenario tagged `ssh` that
finds no Docker here, or one tagged `released` where no release of Yori
runs, ends as skipped (`crate::Skipped`): a `SKIP` line saying why
(`skipped: no Docker (…)`), `"passed":false,"skipped":"<why>"` in its JSON
line, no run folder, and `, N skipped` in the totals. Like a pending run
it fails nothing. Any other scenario that says it is skipped fails.

**Exit codes:** 0 when every run ran and passed (or was pending or skipped); 1 when any run failed
(including a panic or an abandoned run), or when the runs made anything
in the real runtime folder's `yori-*` folders (`$XDG_RUNTIME_DIR`, else
`/run/user/<uid>`: compared before and after, and listed on stderr;
every machine's puts go in its scratch home); 2 when nothing ran (bad
arguments, an unknown id or tag, `yori` didn't build, or `$YORI_BIN`
isn't an executable file, or a program couldn't be fetched). `needs` and
`build` exit as "Between the ends" says.

Every run writes its `story.md` into its own folder (a failure's report,
or a pass's folder): `Outcome.story_path`. It names the binary each
process machine ran and when it was last modified. From Rust,
`yori_scenario::run(scenario)` runs one and returns its `Outcome`;
`yori_scenario::runner` is what each end's runner uses to select and run
them.

**Isolation.** Each run gets its own scratch root; every daemon and
program it starts gets `YORI_HOME` inside it; it stops only processes it
started (it records their ids). If the harness itself dies, its watchdog
kills them and deletes the scratch root. Nothing waits by sleeping: every
wait wakes on the next message, so an idle wait uses no CPU.

## When a scenario fails

Every run gets a folder; a passing
run's holds only its `story.md` and its one-line summary (see "What's
kept"). A failed run's is its **failure report**: a folder
`target/scenarios/<id>/<timestamp>/`, where `<timestamp>` is when the
report was finished, in UTC (`20261103T142501.123456Z`); a second run of
the same id finishing in the same microsecond gets `-1`, then `-2`. The
daemons have stopped by then; each machine's home is copied in, and then
the scratch root is deleted as on every run. The run's `Outcome.report_dir`
is the folder. The root is `RunOptions::report_root` (default
`target/scenarios`, inside the target directory the runner was built
in, else `CARGO_TARGET_DIR` when that is set; `None`
writes no folders, so no `story.md` either). There is no recording of every
byte a person was shown (it would be large).

| File | Contents |
|---|---|
| `report.json` | Which step failed (who, what, the expectation), what was seen instead, every step with its timing, the total, and where every other file is. Schema below. |
| `story.md` | Every step and result in order, readable by a person or an agent. |
| `<person>/<terminal>.screen.txt` | The last screen each person saw of each terminal they attached to, as text. |
| `<person>/<terminal>.screen.ansi` | The same screen with its colours and attributes, as escape sequences: `cat` it in a terminal. |
| `<person>/titles.txt` | Every window title the program set, one per line, tab-separated: `<seconds> <terminal> <title>` (seconds from the start of the run; control characters become spaces). |
| `<person>/presence.jsonl` | Every presence change they received, one JSON object per line: `{"at_seconds", "terminal", "driver", "members": [{"name", "role"}], "cols", "rows"}`; `driver` is a name or `null`. |
| `<machine>/` | That machine's home, copied: its `daemon.log` and anything else the daemon wrote. A process machine's `daemon.log` is the daemon's stdout and stderr, and `daemon.timed.log` the same lines, each after the UTC time the harness read it (the story's times count from the run's start, the UTC time the report's folder is named for); an in-process machine's is what its daemon (and the holders it runs in the harness) logged, each line tagged with the machine, `[studio] yori: …`, since every in-process daemon of a run logs from the harness's process. |
| `<person>/shot.png` | App people only: a screenshot of their app's window at the failure. |
| `<person>/state.json` | App people only: their app's last `state`. |
| `<person>/app.log` | App people only: what their app printed (its last 4 MiB). |

Folder and file names are the person's, machine's and terminal's names
with anything but letters, digits, `.`, `_` and `-` turned into `_`, never
starting with `.`. A name longer than 64 bytes is cut to its first 55 and
ends with `-` and 8 hex digits of a hash of the whole name. A name already
taken in the same folder, ignoring case (a person and a machine both
called `studio`; terminals `Pair` and `pair`, which would be one file on
macOS), gets `-2`, `-3`… `report.json` gives every folder and file as a
path relative to the report folder, so read the paths from there rather
than building them.

Reports are private, like the homes they copy: folders 0700, files 0600.
`story.md` and `report.json` are always written. A person's or machine's
file that can't be written doesn't lose the report: its path in
`report.json` is `null` and it is listed, with why, in the top-level
`skipped`; the rest is still written. If the report folder itself can't be
made or finished, the run has no `report_dir` and its failure ends with
`(and the failure report couldn't be written: …)`.

The home copy is bounded: sockets aren't copied, symbolic links aren't
followed, a file over 4 MiB isn't copied (except `daemon.log` and
`daemon.timed.log`, which keep their last 4 MiB), and a home stops at 32 MiB, 2,000 files and folders, or 16
levels deep. Everything left out is listed, with why, in that machine's
`skipped` in `report.json`; for a process machine that always includes its
`daemon.sock` (`"a socket"`).

**In-process daemon logs**. The daemon
logs through `yori_daemon::Log` (`Config::log`, stderr by default, which
is what `yori daemon` writes to its `daemon.log`). An in-process machine
gives its daemon a log that appends to `<home>/daemon.log`, so its report
has a `daemon_log` too. It starts with
`[studio] yori: in-process daemon listening on <socket>; this is <build>`,
and a connection to its socket that ends with an error is logged as
`yori daemon` logs it.

### `report.json`

Schema 1. `schema` changes only when a field is removed or changes
meaning; new fields may appear without a change. Times are seconds, to
the millisecond; `at_seconds` counts from the start of the run.

```json
{
  "schema": 1,
  "id": "S-002",
  "name": "a_viewer_only_watches",
  "story": "a viewer's keys are dropped; a viewer can't ask to drive or start terminals.",
  "passed": false,
  "started_at": "2026-11-03T10:23:57.949111Z",
  "seconds": 0.006,
  "failure": "vera saw \"from-vera\" in demo\nwhat vera saw of demo:\n  screen (80x24):\n …",
  "failed_step": {
    "index": 20, "who": "vera", "what": "never saw \"from-vera\" in demo", "result": "failed",
    "expected": "vera never saw \"from-vera\" in demo",
    "seen": "vera saw \"from-vera\" in demo\nwhat vera saw of demo:\n  screen (80x24):\n …\n  driver: alice\n …",
    "at_seconds": 0.005, "seconds": 0.0
  },
  "steps": [
    { "index": 1, "who": "studio", "what": "starts (in-process daemon)", "result": "passed",
      "at_seconds": 0.0, "seconds": 0.0, "failure": null }
  ],
  "people": [
    { "name": "vera", "machine": "studio", "role": "viewer", "dir": "vera",
      "screens": [ { "terminal": "demo", "cols": 80, "rows": 24,
                     "text": "vera/demo.screen.txt", "ansi": "vera/demo.screen.ansi",
                     "ended": false, "exit_code": null } ],
      "titles": "vera/titles.txt", "presence": "vera/presence.jsonl" }
  ],
  "machines": [
    { "name": "studio", "mode": "in-process", "dir": "studio", "daemon_log": "studio/daemon.log", "skipped": [] }
  ],
  "net": { "seed": "4120113309188223475", "links": [] },
  "programs": [{ "name": "yori", "version": "yori 0.4.38 (a1b2c3d, local build)", "from": "built here" }],
  "skipped": []
}
```

| Field | Meaning |
|---|---|
| `id`, `name`, `story` | The scenario: catalog id, function name, one-line story. |
| `passed` | Always `false` (only failed runs have a report). |
| `started_at` | When the run started, UTC, RFC 3339. |
| `seconds` | The whole run, including stopping everything. |
| `failure` | Why the run failed: the failing step's message, or the run's own (the 60 s limit, a panic, cleanup, a run that couldn't start). |
| `failed_step` | The step the run failed at: the first failed step, or else the step still running when the run was stopped (`result: "running"`). `null` when no step is to blame (a panic, a failed cleanup, a run that couldn't start). |
| `failed_step.index` | Its number in `steps` and in `story.md` (from 1). |
| `failed_step.who`, `.what` | Who did it and what, as in `story.md`: `alice`, `sees "x" in demo`. |
| `failed_step.expected` | The expectation, as a sentence: `alice sees "x" in demo`. |
| `failed_step.seen` | What was seen instead: the screen, the driver, the members, errors; for a running step, `still waiting when the run stopped`. |
| `failed_step.seconds` | How long it waited; `null` if still running. |
| `steps[]` | Every step in order: `index`, `who`, `what`, `result` (`passed`, `failed` or `running`), `at_seconds`, `seconds` (`null` while running), `failure` (its message, or `null`). |
| `people[]` | `name`, `machine`, `role` (`viewer`, `editor`, `owner`), `client` (`protocol`, `cli` or `app`: their client kind), `dir`, and their files: `screens[]` (`terminal`, `cols`, `rows`, `text`, `ansi`, `ended`, `exit_code`), `titles`, `presence`, and for an app person `shot`, `state` and `app_log` (left out when there are none). A CLI person's screen of a terminal is what their latest window on it showed, with the titles of all their windows on it; their presence is empty, because they read who is here from the title. A folder or file that couldn't be written is `null` (and in `skipped`). |
| `machines[]` | `name`, `mode` (`process` or `in-process`), `dir` (its copied home, or `null` if it couldn't be made), `daemon_log` (the copied `daemon.log`, for every machine; `null` only if it couldn't be copied, and then it is in `skipped`), `skipped[]` (`path` inside the home, `why`). |
| `programs[]` | Each program the run used: `name`, `version` (the first line its `--version` says, or for a fetched one its signed version and commit, `yori 0.4.38 acc8b52…`) and `from` (`built here`, the variable that named the build, `YORI_BIN`, `YORI_APP_BIN`, `YORI_RELAY_BIN`, or `fetched: the latest release`, `fetched: the release YORI_DAEMON_RELEASE names`). The story's header says them too (`Programs: …`). |
| `net` | The run's network: `seed` (a string, so no digits are lost; `YORI_SCENARIO_SEED` runs with it again) and `links[]`: `ends` (two names) and `ways[]`, one per end, `from`, `to` and what happened to what `from` sent: `arrived`, `delivered`, `lost`, `cut`, `overflowed`, `unreachable`, `refused`. |
| `skipped[]` | Report files that couldn't be written: `path` (relative to the report folder) and `why`. Usually `[]`. |

### What's kept

- **A pass keeps its story and a one-line summary in its own folder**:
  `target/scenarios/<id>/<timestamp>/`, named like a failure report, with
  `story.md` and `summary.txt` (`yori_scenario::PASS_SUMMARY`), which is one
  line, `<started_at> pass <id> <name> <seconds> s`, for example
  `2026-11-03T10:23:45.097151Z pass S-001 first_owner_drives_and_a_late_joiner_sees_the_screen 0.010 s`.
  Private like a report: the folder 0700, its files 0600.
- **The last 5 failures and the last 5 passes per id, counted apart**
  (`yori_scenario::REPORTS_KEPT`, `yori_scenario::PASSES_KEPT`), each
  counting every scenario with that id (S-004's protocol and cli runs
  share them). The last are the newest names, which is the last to
  finish. After writing its folder, a run deletes the older ones of its
  own kind: a folder with `report.json` is a failure, one with
  `summary.txt` and no `report.json` a pass. So the 20 passes of a
  `--repeat 20` never delete the failure among them, and a run of
  failures never deletes the last passes. (To count them together
  instead, change `Kind::counts` in `crates/scenario/src/report.rs`.)
- **Parallel runs are safe.** A folder is written into a hidden
  `.writing-…` folder beside the others and renamed into place when it is
  complete, so two runs never share a folder (renaming onto a finished
  one fails, and the run takes the next suffix). Pruning only deletes
  finished folders of its kind, so it never touches one still being
  written, and skips one another run deleted first. When several runs of
  one id finish together, exactly the 5 newest of each kind remain. An
  older run's `report_dir` can be gone by the time you read it if 5
  newer runs of its kind and id finished meanwhile. A `.writing-…` folder
  left behind is from a harness killed while writing it; delete it.
  Nothing is shared between runs any more: the `target/scenarios/<id>/story.md`
  and `last-pass.txt` of earlier versions are no longer written, and the
  next run of that id removes any left over, so nobody reads a stale story.

**Agent workflow on failure:** read `report.json` and `story.md` first, then
the failing person's screen. Fix the cause, not the scenario. Change an
expectation only when the docs say the behaviour should be different, and
update the docs in the same PR.

### Demo: a deliberately broken daemon

Let a viewer's keys reach the program, catch it with S-002, and fix it
from the report alone:

```sh
# 1. Break it. In crates/daemon/src/terminal/input.rs, Terminal::input, change
#        if state.driver != Some(id) {
#    to
#        if false && state.driver != Some(id) {
cargo build

# 2. Run S-002. It fails: vera saw "from-vera" in demo.
target/debug/yori-scenario run S-002

# 3. Read the report (folder names sort in time order; passes have no report.json).
r="$(dirname "$(ls -d target/scenarios/S-002/2*/report.json | tail -1)")"
jq .failed_step "$r/report.json"         # or open it: it is plain JSON
cat "$r/story.md" "$r/vera/demo.screen.txt"

# 4. Fix it (undo step 1), rebuild and run S-002 again: it passes.
```

The report says what to fix without rerunning: `failed_step` is vera, a
viewer (`people[].role`), who saw her own `from-vera` reach the shell;
step 11 shows she typed it while watching, and `seen` and
`vera/presence.jsonl` show alice driving. So a viewer's input was
delivered: the daemon's input check is wrong.

## The agent loop

1. Pick a roadmap task. Find or write its scenarios first, and run them: they should fail.
2. Implement in small steps. Run unit and integration tests constantly, and
   the task's scenarios at each milestone.
3. When they pass, run `--tag fast` to check nothing else broke.
4. Attach the JSON summary to the PR. For UI work, attach the screenshots
   the app scenarios produced.

## Catalog

Keep these tables in step with the code. The ids are referenced from the roadmaps.
The catalog is two sections, one for each end of the harness: the
daemon's, whose scenarios `yori-scenario` runs, and the app's (in its own repository), every
scenario with app people, which `yori-app-scenario` runs. A row is in the
section of the end its scenarios are in; the five ids with scenarios in
both ends (S-052, S-115, S-117, S-118 and S-121) have a row in each, with
the client kinds that end holds. Each end's catalog test reads its own
section and checks it by the core's one set of rules
(`yori_scenario::crate_checks::catalog`), and `cargo test` fails when it
and that end's scenarios disagree
(`crates/daemon-scenarios/tests/catalog.rs`, and the app's own):
every row of a built milestone (M2 to M4, M5b and M5c, …, M8a) needs a scenario for each client kind it
lists, and every scenario needs a row of a built milestone that lists its
kind and tells the same story. A milestone is built once its gate is
locked: the daemon's catalog test checks that each gate here that is
locked or done is one the core counts built. Rows that a
later task of the same milestone builds are listed as pending, in the
end's own `PENDING`, with the task that removes them (none now:
M5q's S-141 waited for the checked end, M8b's S-126 and S-127 app kinds,
M4's S-030, S-031 and S-032, S-033…S-035, and S-036, and M8a's S-082 are
all built, and M5b's stories are all written, S-052's protocol people
running too). A
scenario that exists but can't run yet is pending at run time instead (as
S-037 was until the network transport was built, and S-050…S-059 were
until the tasks they waited for, all built now: "Pending runs"). The rows
S-050…S-059 are user stories of the app's part 2 only; part 1's behaviour
stays proven by the app's smoke checks.

### The daemon's scenarios

Every scenario without app people: `crates/daemon-scenarios/tests/catalog.rs` reads this section.

**S-141 notes.** In `scenarios/checked_end.rs`, the machine in-process
(an editor and a viewer join it). Each checked end names people by the
names the asker's listing counts them by (`counted_as`), and a refusal is
held to name exactly whom that listing counts, in its order. Who ended
and removed a terminal is checked by name as each viewer is shown it: a
member is shown this machine's owners as `studio`. Its steps are in
`crates/scenario/src/person/checked_end.rs`; removals are kept in the
subscription as they are told, with who the listing said had ended it.

**S-080 to S-085, S-128, S-129, S-133 and S-134 notes.** In
`scenarios/relay.rs` (S-082 and
S-133 in `scenarios/going_direct.rs`, S-134 in `scenarios/new_network.rs`). Each run has a relay of its own
(`w.relay()`, `crates/daemon-scenarios/src/relay.rs`): the relay program,
`yori-relay`, as machines meet it (the one
`YORI_RELAY_BIN` names, else a release's: "The binary under test";
started by `yori-test-relay`), on loopback at a
port the OS picks, with a certificate made for the run. Its process group
is guarded by the run's watchdog, and it stops by itself once the runner
is gone. Its counts come from its counts socket, taken as they are asked,
totals since it last started: a count before a restart and one after are
never compared (`Relay::passed` says which start it counted). It stops as
a service manager stops it (SIGTERM), telling its machines, which hear at
once. Every machine
made after it has it as its home relay, known by its pin (`network.relay
= "127.0.0.1:<port>#sha256:…"` in its `config.toml`); every other run's
machines have `relay = "off"`, so no run ever reaches a real relay. No
link joins two machines that pair by a `y1:` address until a scenario
adds one after the pairing, so until then neither learns an address of
the other and the relay is the only path between them. Every machine is on loopback, where any could reach any, so a
daemon tells the machines that reach it through a relay only the
addresses its file `reachable-at` in its home lists
(`yori_net::relay::TEST_ADDRESSES_VAR`), none until a scenario says a
link joins it to another (`can_be_reached_on`): no connection goes
direct around the run's network. The people are at the command line.

- **S-080.** Studio and the laptop pair on the run's LAN, as before this
  relays: the laptop keeps studio's home relay, off, and studio was never
  at the relay (its log never says it went there, read once the pairing
  has ended, by when it would have: `has_never_been_at_its_relay`).
  Alice turns it on (`yori machines relay studio on`,
  `turns_the_relay`): studio is asked, and is at its relay from then on.
  The link between them is cut (`partition`), and Alice starts a shell
  on studio and drives it, through the relay.
- **S-081.** Desk is given the relay with the pin of another key
  (`written_with_another_pin`): opening a window for anywhere, its daemon
  says in its log that it can't listen at its relay, naming the
  certificate, and the relay has no listener. Studio and the laptop,
  which know the relay's own pin, pair through it and pass a session;
  the relay's log then says how many packets it passed and holds no
  key, fingerprint or address of either (`logged_counts_and_nothing_of`).
  Then a relay that meddles (`w.meddling_relay()`,
  `crates/daemon-scenarios/src/meddling_relay.rs`): a second relay, the
  harness's own, since nothing outside the real relay's TLS can reach
  what it carries. It is the relay's side of the relay protocol over
  QUIC, built from `yori-relay-protocol`'s pieces, on loopback with a
  certificate of its own known by its pin; its control frames are
  honest (it challenges each connection and takes only a proof that
  names it, lets one connection listen for a key, and makes, opens and
  ends dials as a relay does), and what it does to packets is switched
  while it runs. Workshop and the notebook (connections ending after 3 s
  idle) pair through it while it is honest, and Frank drives a shell on
  workshop: workshop holds one connection from the notebook's key (its
  `yori net`, `holds_connections_from`). It **changes** a byte of every
  packet: what Frank types never arrives, his window says it isn't
  connected, workshop holds no connection from the notebook, and after
  it has changed two more handshakes the notebook started it still holds
  none, and no connection at all, for a whole handshake's time
  (`keeps_holding_connections_from`, looked at all the while: a
  handshake let in that shouldn't be, under any key, would have finished
  by then, and shown). It **replays**: it passes each packet and then the one before it
  again, and plays each dialer's packets to the listener on a dial of
  its own (from an address nobody has); Frank's window reconnects and he
  drives the shell, the relay played the notebook's handshake to
  workshop on its own dial, which workshop took, and workshop holds one
  connection, the notebook's, for a handshake's time. (While the connection that handshake
  started lasts, workshop takes a handshake played again for that
  connection's own and drops it.) It **injects**: a packet of its own
  after each it passes (the header of the one it follows, so it reaches
  the same connection, and bytes of its own after), and a dial of its
  own to every machine listening there carrying four forged QUIC
  Initials; Frank drives the shell, workshop still holds one
  connection, the notebook's, for a handshake's time, each line he typed is on his screen once, and what
  he typed while it changed packets never was.
- **S-082.** Studio and the laptop pair through the relay by studio's
  `y1:` address, and Alice drives a shell on studio through it. Then a
  link joins them, and studio can be reached on it
  (`can_be_reached_on`): studio, which let the laptop in, tells it its
  address there, inside their connection. From before the link joins
  them Alice types one line after another into `cat > typed`, a person's
  pace apart, until the end of both moves. Her connection moves to the
  link: a new connection there, let in by studio by its key, takes the
  old one's place, as studio's log says (`says_a_connection_moved`). The
  relay passes nothing between them while the link carries what each
  sends (`is_bypassed_on`), nor any of the ten lines she types next
  (`passed_none_of`: fewer packets than lines, a line and its echo
  being two; the old connection's close may pass it). The link is cut:
  once the direct path has been quiet for `direct_quiet` her connection
  moves back to the relay on another new connection, as studio's log
  says, and what she types goes through it (`passes_again_since`). She
  ends the file, and `awk` finds in it every line she typed, once each
  and in order (`GOOD<n>`), on the same attachment, which never said it
  was reconnecting. A connection that went direct and is cut back to
  the relay, or whose direct path passes probes and not QUIC, tried
  again at the retry and at a change of address; nothing told or probed
  before the daemon's word, or for a pairing; an address that answers as
  nobody can; and a connection whose other end makes up where its pings
  come from, are proven at the crate (`crates/net`'s `direct` tests and
  `relay::direct`'s own).
- **S-083.** Studio lets nobody in: no port. Bob runs `yori pair
  --anywhere` and closes it with Ctrl-C before anyone pairs: studio is
  at its relay while the window is open, and leaves it, with no port
  open, once it closes. Bob runs it again: studio is at its relay, the
  window shows studio's `y1:` address, and someone else with studio's
  key is refused as a second listener (`refuses_a_second_listener_for`).
  Alice runs `yori pair y1:…` on the laptop; both compare codes and say
  yes. Studio lets in exactly the laptop, through its relay, and the
  laptop dials exactly studio, through studio's relay; with the window
  closed studio is still at the relay (the laptop reaches it through
  it) and the laptop, which lets nobody in, isn't. Alice drives a shell
  on studio. Bob then runs `yori invite studio --anywhere`, and Carol,
  at a third machine, runs the `yori join … --at y1:…` line it shows:
  both compare six digits, say yes, and she is told she joined; studio
  lets in the laptop and her tablet through its relay.
- **S-084.** After a session passes through the relay, a stranger, Eve
  (`w.stranger(name, address)`, `crates/daemon-scenarios/src/stranger.rs`),
  with a key of her own, dials studio through it from `127.0.0.1`, the
  one loopback address every system has (Linux routes all of
  `127.0.0.0/8` there, macOS only `127.0.0.1`): her sockets are bound
  there (`Dialer::binding`), so the relay sees her there and tells studio
  so. She holds four handshakes with studio open, each on a connection to
  the relay of its own and stopped after its first packet (studio has
  answered each, so counts it): as many as one address may have in
  progress. Her next is turned away, and studio's log says it refused a
  connection from `127.0.0.1 (as its relay says)`. She lets them go;
  studio gives them up within its handshake time, and a dial of hers,
  tried again while it is turned away as busy, then goes through. Then
  the relay is given a limit of 2000 bytes a second for each key (its
  limits file, read again). Studio prints more than that at once: the
  relay holds packets back (`held_packets_back`), studio's daemon says so
  in its log, every line still arrives, and the same connection goes on
  (Alice's window never said it was reconnecting). With every dialer,
  the relay and the machines at one address, that a machine counts a
  relayed dialer's own address and not the relay's is proven where
  addresses can be told apart: two dialers through one relay in
  `crates/net`'s `quic/arriving.rs` tests, and an IPv6 dialer by its /64
  in the relay's own tests.
- **S-085.** With a shell driven through the relay, the relay stops:
  studio says once in its log that it lost its relay. The relay starts
  again at the same address with the same certificate: studio says it
  listens there again, and Alice's machine comes back to it too, its
  session through the relay resuming there: her window, which
  heard nothing meanwhile, never says it isn't connected
  (`sees_their_window_never_reconnect`), and she drives it as before.
- **S-128.** Studio, where Bob has a terminal, lets nobody in, so has no
  port and is at no relay. Bob runs `yori invite pair --anywhere`: the
  invite is studio's only reason to be at its relay. Carol, at her
  tablet, runs the line it shows, through the relay; both compare six
  digits, say yes, and she is told she joined. Using the invite took
  that reason away; that she came through the relay, recorded in the
  same write, is studio's reason now: studio lets her tablet in through
  its relay, her home dials studio through it, and studio stays there.
- **S-129.** As S-080 to the cut: the laptop reaches studio only
  through its relay. Alice runs `yori machines relay studio off`:
  studio refuses, saying the device reaches it through its relay now,
  and nothing changes at either end; studio is still at its relay and
  the shell goes on through it.
- **S-133.** As S-082 to the move: studio and the laptop pair by
  studio's `y1:` address, a link joins them and studio tells the laptop
  its address there. Alice's terminal on studio goes direct, and the
  laptop's home, an owner of studio, keeps the address studio told it
  (`keeps_the_address_told_by`, its `trust.json`). The relay stops:
  her terminal goes on, on the connection that went direct, and never
  says it is reconnecting; and Dana, at the laptop too, attaches to it
  in a window of her own (`yori attach --on studio`), a connection
  dialed afresh at the kept address, the relay being down, and drives
  it.
- **S-134.** Studio reaches the run's relay across a link of its own
  (`studio's network ↔ the relay`, its `network.relay` that link's
  address for the relay, `written_across`); the laptop reaches it
  directly. They pair by studio's `y1:` address and Alice drives a shell
  on studio through the relay, typing one line after another into `cat >
  typed` as in S-082. Ten lines in, studio moves to another network
  (`moves_to_another_network`): the link passes what its daemon sends
  on from a new address (`gives_a_new_address_to`), so the relay, which
  never follows a connection to another address, hears nothing more of
  its old one, and the addresses its daemon reads as its own (its
  `reachable-at`) are new. Studio takes its connection to the relay over
  from there, and the relay hands its place, and the dial Alice's
  connection is on, to the new one (`handed_places_over`, the relay's
  count). She types twenty lines more; `awk` finds every line she typed,
  once each and in order, on the same attachment, which never said it
  was reconnecting.

Tagged `network`, `cli`.

**S-030 notes.** Two process
machines, the laptop and studio. Studio trusts nobody at first, so it has
no port open (`studio.listens_on_no_port()`); Bob, at studio, trusts the
laptop's device key (`TrustAdd`, as `yori trust add` sends), and studio
listens on loopback. Alice, at the laptop, dials studio through the run's
link only, with the laptop's key, expecting studio's
(`connects_to`); studio lets her in as an owner of the machine by that
key, and Bob sees her connection in `yori net` by the laptop's
fingerprint and trust name, from a loopback address
(`sees_connected_from`). Everything works from there: she starts a
terminal, drives it, Bob watches it and sees her drive, she runs a command
with input and its exit code passed back, and ends the terminal. A third
machine studio doesn't trust is refused before anything is served, told
`this machine doesn't trust your key …` (`is_refused_by`), and her own
connection carries on. Tagged `fast`, `network`, `protocol`. S-026…S-028
take the same path for their step from another machine.

**S-052 notes.** The shared structure, ordered by its daemon (D23). Three process
machines, Alice's laptop and desktop and her server studio, which trusts
both (`trusts_the_machine`, as pairing them made it); `alice at laptop`
and `alice at desktop` reach studio through the run's links. Its
protocol people run now and prove the
daemon side; its app people run too, now that the app shows the
structure, attaches with history and shows pins, its history step (each pane
scrolling back to what was printed before it attached) among them. The
protocol people take that step now: once the
desktop has the layout, the laptop's shell prints 200 lines, and
`alice at desktop` attaches with history (`attaches_with_history`) and
sees the second and the 150th of them in its scrollback (`sees_in_history`)
under the screen as it is; the app's end's harness test shows an app pane
scrolling back the same way. On the laptop she starts a session on studio,
and Kai (at kai-box) joins it as a Viewer by a key code, so it is shared
and its tabs are studio's (a solo session's are each
device's own, S-103); she opens it (its first tab), starts four more terminals and arranges two tabs
and three splits, and pins two folders. On the desktop the same tabs,
splits (the same ids) and pins are there. She splits there, and pins a
third folder onto the first: the laptop shows the new pane, and the group,
within a second, as events. Both devices split one pane at the same
moment: both splits are kept, and both devices agree on the result. The
desktop closes a pane the laptop then tries to split, from what it saw
before: refused, `that pane was closed on desktop`, and both still agree.

**S-031 notes.** Two process
machines, the laptop and studio, each calling itself so (the harness
writes `name` in its `config.toml`); Bob at studio and Alice at the
laptop are at the command line. Studio has no port open until Bob opens a
pairing window (`yori pair`, `opens_a_pairing_window`); then it listens,
and announces itself on the run's LAN. Alice runs `yori pair --nearby`
(`pairs_with_nearby`), finds studio listed by name and fingerprint, at the
address the run's link gives her for it, and picks its number. Both are
told what pairing lets in and shown a code (`is_asked_whether_the_codes_match`):
the same (`was_shown_the_same_code_as`, read off their screens, never
written in a step). Both say `y`; both are told they paired. One way:
studio lets in exactly the laptop, paired, and dials nobody; the laptop
dials exactly studio and lets nobody in (`lets_in_exactly`,
`dials_exactly`, reading each `trust.json`). Alice then starts a terminal
on studio from the laptop (`yori new --on studio`, `starts_on`), drives
it and types; and neither daemon's log holds the code or anything of its
private key (`logged_no_secrets`). Tagged `fast`, `network`, `cli`.

**S-032 notes.** Mallory sits between the
laptop and studio (`w.machine("mallory").in_the_middle(&laptop, &studio)`):
not a daemon but the harness, with a key of his own, running `crates/net`'s
pairing code on both sides through two links of the run's network. Bob
opens a window at studio; Alice is given Mallory's address for studio
(`pairs_at("studio", mallory.address_for(&laptop)?)`). Mallory answers her
as studio and pairs with studio himself, saying yes on both sides. He
speaks pairing's major 1 on each side (`yori-pair/1`), as both daemons
do, so what he says is read as theirs is: he keeps Alice's home relay to
himself and tells each side he has none (`HomeRelay` with none), and the
device her `LetInBy` names (a pairing both ways) he passes on to studio
as his own, after his `HomeRelay`. Each
person is shown their own session's code with him, and the two differ
(`made_the_codes_differ`, `was_shown_another_code_than`). Both say `n`:
both are told nothing was paired; neither `trust.json` holds anything, and
neither holds Mallory's key (`has_no_trace_of`); no log holds either code.
Tagged `fast`, `network`, `cli`.

**The run's LAN**. Each run has one
(`crate::lan`, made with its first machine): a UDP socket on loopback that
every daemon of the run announces at and browses at instead of mDNS
(`YORI_TEST_LAN`, or the in-process daemon's `Config`). It answers a
browse only from one of the run's machines (known by its key), with the
run's other machines that announced themselves, each at the address the
run's network gives the browser for it (`Link::address_of`), so a machine
found nearby is dialed through the link, never around it; under it a
machine reports none of its own addresses when it pairs. A daemon's watch
(`WatchNearby`) is a browse it answers
again, to where the watch came from, as soon as its answer changes: when
a machine announces or withdraws, with nothing waited for, and within a
second of one that only stopped saying it is there.

**S-037 notes.** Studio (a process machine) ends a network connection
after 5 s idle, not the 3 s first planned, for the room the partition below
needs (`idle_timeout`); Bob, at studio, trusts the laptop and watches there, so
his connection never crosses the network. Alice, at the laptop, connects
to studio through the run's link only, with two terminals on her one
connection: `count`, a shell printing a numbered line 20 times a second,
and `notes`. Each check that the count went on waits for a number above
the last Bob saw (`last_number`, then `sees_a_number_above`): a line
counted after the event, at once, whatever the count had reached. A 1 s partition (`partitions_for`), shorter than the idle
timeout (QUIC's backoff can keep studio from hearing anything for nearly
twice the cut: 2 s left about a second of the 5 to spare): what she
typed into `notes` during it arrives after it, in order;
every line of `count` arrives with no redraw (`was_never_redrawn`, and
`was_never_shown_torn_output`), on the same connection, and the link
cut something (`cut_more_than(0)`: the traffic went through it). Then 1% loss and
50 ms of latency each way: her typing still arrives, and the time to its
echo is a step of the story (`times_the_echo_of`: recorded, not
judged). Then a second window of hers on the laptop (`window`, another
client with the laptop's key: a protocol person of its own) attaches
`notes` and drives it too, and so does Bob: the machine's owners are one
person (D26). Then a partition
longer than the idle timeout: Bob sees the count
go on (the program never waited), Alice and the window see their
connections end (within the idle timeout and a check's 10 s), the link
cut more than before, and Bob still drives
`notes` (studio ended the old connections, and nothing is held for
them). After the heal the window reconnects first, attaches `notes` again
and drives it.
Then she reconnects (`reconnects_to`), is redrawn with exactly the
daemon's screen, and every line from the redraw on follows the one
before. Lines that scrolled off during the outage aren't replayed. Then she
drives both terminals again without asking (`drives`, Bob's `sees_driver`,
`never_asked_for_control`: no `TakeControl` on the new connection), and she
types into `notes`. Then her laptop moves to another network: the link cuts
her connection's own path (`cuts_the_path_of`, by the loopback address it
goes out from: what it sends and what is sent to it, the rest of the link
carrying on), and she reconnects by a new one at once, while studio still
holds the old connection: the new one drives both terminals at once, the old
one still there (every window of the owner's types, D26), Bob never sees
nobody drive `notes` (`never_saw_nobody_drive`), and the window still
drives.

**S-036 notes.** The laptop is a process
machine; studio is the run's SSH server (`w.server`), whose daemon is
whatever `yori connect` installs. Alice, at the laptop's command line, has
the static Linux build in her servers folder and runs `yori connect
alice@studio`: ssh asks about studio's host key, showing the fingerprint
she was given, and she says yes; she is shown the plan (no yori there yet;
no root, never sudo; the binary, its size and hash, to
`~/.local/bin/yori`; its daemon started; studio letting this machine in as
its owner; studio recorded here) while studio still has no Yori, and says
`y`. With no user manager there it is started detached, saying it won't
survive a reboot, and `installed and connected: studio (…), direct, …`.
Studio runs exactly the build she sent (its SHA-256, and its daemon's
build), lets in exactly the laptop, added by SSH, and dials nobody; the
laptop dials exactly studio, at `127.0.0.1` and the port studio's daemon
said, and lets nobody in. She starts a terminal there (`yori new --on
studio`), drives it, types, and detaches. With a new build she runs it
again: no host-key question now; the plan says yori is there with 1
terminal and that `yori restart` keeps every terminal; `1 terminal kept`,
`updated and connected`; studio runs the new build, and attaching again
shows what she typed before, and typing works. Last she removes it
(`--uninstall`): the plan names `alice/1` as ending and `~/.yori` as going;
after `y`, `removed Yori from studio`, studio is as it was, and the laptop
dials nothing. The install also says `…
from now on, and opens it in an editor over ssh as alice@studio`, and the
laptop's trust store keeps `alice@studio`, no port, as studio's SSH
address; the update is run with `--port <its ssh port>`, says `… as
alice@studio, port <port>`, and the trust store keeps that port: every
`yori connect` records what it was just run with.
The first install is run with `--events <file>`, and once it has said
`installed and connected` the file holds, in order, `reaching`, `looked`,
`plan`, the `go-on` question and its answer, `begin` and `done` for
`copy`, `start`, `trust`, `record` and `dial`, and `done` (`installed`);
the harness's install that fails part way (`crates/daemon-scenarios/tests/ssh.rs`)
ends its events with `failed`, `undone` saying `nothing of Yori was left
on alice@studio`; it is told why at once, its build's own words and
`` `yori net` failed (exit 1)``. Then a second server, lab, with a user manager (stand-ins,
`lab.fakes_a_user_manager()`: the container has none, and nothing here may
install a unit or turn lingering on on the real machine): she connects it (its host key, the plan, `y`), its user
unit starts the daemon (`started its daemon with the user unit
yori-daemon.service`), she says `n` to lingering, and lab's daemon is the
unit's main process (`runs_its_daemon_as_the_units_main_process`: the pid
`yori holders` names is the one the stand-in started, running `yori daemon
--service`). She starts a terminal there and types; with a new build the
update restarts the daemon in place (`… in place (pid …)`, `1 terminal
kept`), lab runs the new build, its daemon is still the unit's main
process, and the terminal shows what she typed and takes more. Removing it
leaves lab as it was. Tagged `ssh`, `network`, `cli`; not `fast`: it runs where
Docker is (`just scenarios ssh`), and is skipped elsewhere. A fresh install
that fails part way, and a server with a user manager (unit, lingering
only on a yes), are harness tests (`crates/daemon-scenarios/tests/ssh.rs`).

**S-038 notes.** Rewritten for D26: driving is between people, not
windows. Studio trusts the laptop's key as a device (Bob,
`trusts_the_machine`) and the laptop dials studio (Alice at its command
line, `dials`), as a pairing leaves them (S-031). She starts a terminal
there (`yori new --on studio`) and drives it; her app's pane on the
laptop (a protocol connection with the laptop's key, `connects_to`)
attaches it and drives it too, the same person: the pane's keys reach
her window and hers the pane. She detaches at the command line and peeks
again (`peeks_at`: `yori attach --on studio <session>`): the newer window
drives too, its keys reach the program, and the pane still drives. Then
Kai, an editor of the session by a key code (`invites` over the
protocol, `joins_with` at his command line on kai-box), only watches:
his keys go nowhere, his title says so (`your keys go nowhere`), and the
owner's windows still drive. Tagged `network`, `cli`.

**S-033 notes.** Studio and the laptop are process
machines. Alice, at studio's command line, starts `pair` and runs `yori
invite pair --role editor`; Kai, at the laptop's command line, runs `yori
join <code>`, which finds studio on the run's LAN by the code's tag: his
window and Alice's show the same six digits, each types `y`, and his window
is attached to `pair`, where he sees what Alice types and her driving. He
asks to drive, she hands over, and his keys reach the shell; he starts
another terminal in `pair` (`yori new --in pair --on studio`), types in it,
and ends it (`yori kill pair/2 --on studio`): an editor ends what he
started. Last, neither machine's daemon log holds the key code or its
verifier (`sees_no_secret_logged`; the verifier read from studio's
`trust.json` while the invite was live). Tagged `network`, `cli`.

**S-034 notes.** Alice has two invites to `pair`: one for 10
minutes (so studio keeps listening) and one for 1 s, which ends (`it
expired`; waited for its second and a check's time). Kai, at the
laptop, types the expired code and is refused in
the words a wrong code gets (`… it expired …`); studio trusts no member.
Trying again at once, even with the live code, he is told to wait (`try
again in …`): after a wrong code an address waits 10 s. Tagged `fast`,
`network`, `protocol`.

**S-035 notes.** Alice invites Kai (an editor), he joins
from the laptop, watches `pair`, and types once she hands over. With
another invite live (so studio keeps listening), she removes him: his
connection ends before the removal is answered, nothing she types after
reaches him (`never_saw`, after her own check sees it), and dialing again
with his key is refused (`doesn't trust your key`); studio trusts no
member. Tagged `fast`, `network`, `protocol`. Its **cli** kind
(`removing_a_member_disconnects_them_at_once_at_the_command_line`; the
owner's sign-off case) has Kai join at the laptop's command line as a
viewer, watching; with no other invite live, removing him leaves studio with
nobody to let in, so it tells his connection why as it closes it and then
stops listening (a dial gets no answer at all). His window ends saying `your
access to studio was removed` (`sees_the_window_end_saying`), never dialing
on, and `yori machines` at the laptop lists studio as `doesn't trust this
machine`, not offline (`sees_machines_list`, its 80-column lines read as
one). `yori join` lists the session on a first connection before attaching
on one of its own: it closes that one and waits until its end is told to his
home first, so that end (told as reached) can't land after the refusal and
forget it, as it did in about half the runs when it was left open until
the exit. Tagged `network`, `cli`.

**S-023 notes.** Two variants (`scenarios/restart.rs`). The **cli** one is
the story itself: Alice, at the command line, types what `just install`
runs (`studio.install_command()`: `scripts/install.sh` with
`YORI_INSTALL_FROM` set to a new build and a scratch install dir) into her
own Yori terminal. It restarts the daemon onto the new build; her terminal
keeps running (same shell pid, its screen intact, typing works after), and
Bob's attached `yori attach` reconnects by itself. Both see the line
`yori restart` printed while no daemon was watching ("handing 1 terminal
over"), so output during the handover window is replayed. The daemon that
`yori restart` started isn't the harness's: `studio.takes_on_its_restarted_daemon()`
takes it on (checks it holds the home's lock, guards it, stops it at the
end). The **protocol** one restarts with the machine step
(`restarts_onto_a_new_build`), then crashes the daemon: the program
survives and its screen is rebuilt, marked approximate. Scrollback
surviving a restart isn't visible to any person yet (a joiner is sent a
redraw, which has none), so it is proven at the daemon level
(`crates/daemon/tests/restart.rs`).

**S-029 notes.** Alice, at the command line, starts a clean
shell on a machine capped at 32 processes per terminal
(`with_process_cap(32)`) and types a bounded loop: a shell of its own
starting at most 100 `sleep 30` (it gives up at the first fork that
fails). With cgroups (Linux with a user manager), the shell says a fork
failed, the loop never got to 100, the terminal runs at most 32
processes, and `yori holders` says `terminal forks: at most 32 processes
and threads, in its own cgroup; hit its process cap` (a holder tells the
daemon a moment after the fact, so `sees_in_holders` runs `yori holders`
again until it does, looking at her windows for up to 100 ms in between).
Without (macOS, or no user manager), `yori holders` says forks has the
per-user fallback (a per-user cap of 32 would block her, so it says
there's none, or the `RLIMIT_NPROC` it set). `sees_in_holders` reads the
lines its window wrapped joined, and a terminal's address as its name
(`terminal forks/1:` reads as `terminal forks:`). Either way, once `yori kill
forks` says it ended, nothing it started still runs. Tagged `cli`, not
`fast`.

**S-001 notes.** Before Bob joins, Alice's shell starts a
clipboard read (`printf '\033]52;c;?'`, with echo off) and waits before
ending it; Bob joins while it waits, then it ends. Neither Bob nor Alice
is ever sent the read (`was_never_sent_a_clipboard_read`): the daemon
takes it out of live output and out of Bob's redraw.

**S-006 notes.** An exited
terminal stays listed until removed. After Alice ends `build`, both see it
end and Bob sees it listed as exited; Carol, attaching only then, is shown
its last screen and told it ended; once Alice removes it (`removes`, the
`Remove` request `yori rm` sends), it is no longer listed.

**S-024 notes.** On a process machine. Alice's `api`
session has a kept shell (`keeps`, the `Keep` request) and a second
terminal, `api/2`, a `cat` she types `last-words` into and then ends: it
is listed as exited. A planned restart, then a crash, then (once Carol has
removed `api/2`) another crash: after each, a newcomer sees `api` listed
as running and kept and `api/2` as exited with `last-words` on its screen
(until it is removed, when it stays gone), and the same session and
terminal ids as before (`ids_of`). The machine's `state/` is 0700 and
every file in it 0600 (its `screens/` folder 0700), with no temp file left (`keeps_its_state_private`): one still there 2 s on, since the daemon writes in the background just after a change and a write in flight renames its temp file away.
It covers trust too: before the restart Alice trusts a device
(`trusts_a_device`, the `TrustAdd` request `yori trust add` sends), and
each privacy check also finds the home 0700, `device.key` (made when the
daemon first started) 0600, `trust.json` 0600 once it exists, and no temp
file of either left.

**S-106 notes.** An in-process machine, so
roles are exact: Alice and Bob, its owners (one person), Kai an Editor
and Ana a Viewer of `api`, each with `api/2` open and their app's
subscription watching (a member's subscription shares their grant: one
key). Alice hands `api/2` to Kai, so someone else drives it when it
moves. Kai's and Ana's moves are refused in the daemon's words and
change nothing (Kai still drives, Ana still lists it). Alice's move
answers with `api-2` (the first free name); Kai's and Ana's panes close
with nothing on their channels saying why or who
(`sees_the_pane_close_untold`), their subscriptions lose the terminal and
are told nothing of a private move (`sees_it_removed_untold`),
and Kai no longer lists it while `api/1` stays; Alice's
subscription is told where it went and lists `api-2`. Neither `api`'s
history nor `api-2`'s (read as an Owner of the machine) records the move or
control ending with it. Nobody drives it now; Alice's channel carries on and
her keys take it; Bob opens it in its new session and sees what ran before
the move and after; Kai and Ana never see the output after it. Alice's move
of a terminal of `api-2`, a solo session, is refused (`api-2 isn't shared`).
Then helpers: `api/3` runs the reporting stand-in agent, which starts helper
`api/t` (`/bin/cat`, by its full path: an in-process daemon starts it from
its own `PATH`); Kai opens it and drives it. Alice's move of the helper
alone is refused (`it moves only with it`) and Kai still drives it. With
`api/1` and the helper each in a tab of their own, her move of the agent is
refused whole (`api/t, a helper of api/3, is its tab's only pane: api/3
can't leave api`: a private move never closes a tab) and Kai still
drives the helper; once the helper's pane is closed it is in no tab, and her
move of `api/3` makes `api-3`.
A second helper, `api/e` (`/bin/echo last-words-ok`), has ended and is
still listed. Kai's pane on the helper closes as silently, and
his app loses all three, told nothing more; Alice's app lists them
in `api-3`, each helper still the agent's and `api-3/e` still ended, Bob
seeing its last screen there; `api`'s history records none of it; and the
helper runs on there, Alice typing into it, Kai never seeing it. The asked terminals here are
in no tab, so the asked terminal's own tab's-only-pane refusal is
S-105's and the daemon's tests'. **S-105** (app) is the same seen in two apps.

**S-025 notes.** Alice keeps `notes` but not `scratch`
(both clean shells), and in `notes` makes a folder, goes there and reports
it with OSC 7, as a shell's prompt does; the step waits until the daemon
has written that folder down (`has_written_down_the_folder_of`, reading
`sessions.state`). Then the machine **reboots**, simulated
(`studio.reboots()`): the harness kills its daemon and every holder of its
home (SIGKILL) and starts a fresh daemon; the shipped binary has no switch
for it. Bob, new, sees `notes` listed as running and kept, with the same
ids, and `scratch` gone; in `notes` a fresh login shell (`$0` is `-sh`,
another pid, none of the old screen) runs in the folder Alice reported.

**S-022 notes.** One session, two terminals (`pair` and `pair/2`), on an
in-process machine: Alice (an owner) attaches `pair` first and drives it,
Bob (an editor) attaches `pair/2` first and drives it, then each watches
the other's. The member list says so (both watch both, each drives one).
Each resizes both windows: a terminal takes only its driver's size
(`stty size` in each shell says `30 100` and `20 90`), and keys typed into
the terminal the other drives never reach it, while each driver's do.

**S-008 notes.** The title is yori's status with the program's own title
in it: Alice's title has no program title until the shell
sets one, then has it in place (`yori pair · own-title-4 · you drive`), and
Bob, joining late, gets it from the redraw. Alice and Bob are both this
machine's owners, one person (D26): Bob's title says `you drive` and his
keys reach the shell, and neither title says "with" the other, only Kai. Alice hands over to Kai (an editor, who asked), and
Bob's keys go nowhere, his title saying so. Bob's window then shrinks to
40x10 while Kai drives at 80x24: his title says `screen is 80×24,
cropped`, a long line ends at his window's edge with the prompt on the
next row (wrapped lines would put the line's end there), and when Kai
types past his edge his window follows the cursor (he sees the line's
digits run into its end, which no unpanned 40-column window can show).
Kai's new title reaches Bob's status while he is cropped. When Bob takes
control the terminal becomes his size, his window leading: his title no
longer says cropped, and Alice's, which drives with his, says `screen is
40×10`. Bob's `^] r` hands it back to whoever drove before, Kai.

| Id | Story | Client kinds | Milestone |
|---|---|---|---|
| S-001 | The first owner to attach drives; a late joiner sees the current screen | protocol | M2 |
| S-002 | A viewer's keys are dropped; a viewer can't ask or start terminals | protocol | M2 |
| S-003 | An owner takes control without asking | protocol | M2 |
| S-004 | An editor asks, the driver hands over | protocol, cli | M2 |
| S-005 | The driver leaves: nobody drives until someone types or takes | protocol | M2 |
| S-006 | Ending a terminal tells everyone; it stays listed as exited until removed | protocol | M2 |
| S-007 | Detach and reattach later: the terminal kept running, the screen is current | cli | M2 |
| S-008 | The window title shows who drives and who's here | cli | M2 |
| S-020 | A slow subscriber is redrawn, never shown torn output | protocol | M3 |
| S-021 | Events arrive in order across reconnects | protocol | M3 |
| S-022 | Two terminals in one session, two different drivers | protocol | M3 |
| S-023 | Restarting the daemon keeps programs and screens (including `just install` from inside a terminal) | protocol, cli | M2 |
| S-024 | State survives a daemon restart; files are private | protocol | M3 |
| S-025 | A kept terminal returns as a shell after a simulated reboot | protocol | M3 |
| S-026…028 | exec, file edit, put on a machine, and on another machine | protocol | M3 |
| S-029 | A terminal stops at its process cap; `yori holders` says so; ending it ends everything | cli | M3 |
| S-030 | Two machines connect directly by key | protocol | M4 |
| S-031 | Pairing on a LAN with matching codes | cli | M4 |
| S-032 | Mismatched pairing codes refuse | cli | M4 |
| S-033 | Join with a key code as an editor | cli | M4 |
| S-034 | An expired key code is refused | protocol | M4 |
| S-035 | Removing a member disconnects them at once | protocol, cli | M4 |
| S-036 | SSH bootstrap installs and pairs a server | cli | M4 |
| S-037 | A partition heals with no lost output | protocol | M4 |
| S-038 | A peek from the command line types when it is the owner's, and never takes from another person | cli | M4 |
| S-052 | The same workspace on a second device: pins, and a shared session's tabs and splits, follow; concurrent splits both kept | protocol | M5b |
| S-098 | `yori update` from inside a terminal installs a signed release and keeps the terminal running | cli | M9a |
| S-099 | A release signed by another key is refused, changing nothing | cli | M9a |
| S-100 | Another machine updated through its daemon, over the network, keeps its terminals | protocol | M9a |
| S-119 | A daemon notices a newer signed release and tells its owners, and `yori --version` says it, ending well when only its first line is read; nobody else is told, a release signed by another key is never told, and a machine set not to check never asks | protocol, cli | M9b |
| S-106 | An owner moves a terminal of a shared session to a new private session; the other members see it leave, an editor's and a viewer's move is refused, the terminal keeps running; an agent's helpers go with it, ended ones too | protocol | M5h |
| S-115 | A machine's worktrees tab, opened from the worktrees icon on its row, lists the linked worktrees under its home as cards under their repositories, with ages, counts against main, uncommitted changes and the terminals working there; a new repository's worktree shows after the next search | protocol | M5l |
| S-117 | Clean up removes a merged worktree and its branch; one with changes or a submodule is refused with git's reason, then removed anyway; an unmerged branch is kept; a main checkout is never listed, offered nor removed | protocol | M5l |
| S-118 | A member of a shared session, or a client of a daemon before protocol 35, sees no worktrees icon and is refused both requests | protocol | M5l |
| S-121 | A worktree's size on disk shows after "measuring…", from the daemon's second answer with nothing asked again; a main checkout and a repository without linked worktrees are never listed; the biggest come first | protocol | M5l |
| S-122 | Two people in a session chat both ways; with a third, a group | cli | M8b |
| S-123 | Nothing a daemon keeps, on any machine, holds a message in the clear or a chat key; a device away gets what it missed when its client comes back | cli | M8b |
| S-124 | A newcomer, added by the client that let them in, sees the whole chat; one removed reads nothing sent after; a device the daemon asks to add without a client that let it in waits; each add and remove shows to everyone | cli | M8b |
| S-125 | A message from a key with no role, or not in the group, or with a chat key its device didn't sign, is refused; a Viewer's message goes | cli | M8b |
| S-070 | The daemon answers the status query with nobody attached, keeps the latest report, counts turns, clears on `clear` and exit, keeps it across a planned restart, and tells an attached client and every subscriber | protocol | M7b |
| S-074 | `yori run` starts a helper of the terminal it runs in, listed with its parent and starter, in no tab, its task arriving once it is ready; it ends with its parent, a helper of it too, unless `--outlive`; a member's agent's helpers are theirs to end, and it can't end the owner's terminals, reach another session or start one; outside every terminal `run` is refused | cli, protocol | M7 |
| S-075 | `yori wait` returns 0 once a turn owed since the last `send` has ended, never before; 3 when it needs you, 4 when it failed, 5 when it exited, 124 at its timeout; a program that doesn't report is waited on until it exits; `--helpers` waits on every helper and returns at the first that needs you; each `--json` object's fields | cli | M7 |
| S-076 | An agent's `send` waits for the person typing to pause and arrives whole, bracketed when the program asked, keys in its modes; refused while another person drives, nothing sent; with nobody driving it is delivered and nobody drives after; `read` prints the screen and history without an escape sequence; a Viewer may read and not send | cli, protocol | M7 |
| S-080 | The relay passes a session between two machines that can't reach each other | cli | M8a |
| S-081 | A relay that changes, replays or injects packets breaks the connection and is never let in; a relay certificate that fails its check is refused; the scenario relay's log holds no key or address | cli | M8a |
| S-082 | Two machines that can reach each other but were dialed through the relay move to the direct path, and back to the relay when the direct path is cut, without ending the attachment | cli | M8a |
| S-083 | A daemon that listens is at its relay, one that lets nobody in is not; pairing and joining by `y1:` address across the relay; a second listener for one key is refused | cli | M8a |
| S-084 | A key past its limits is slowed, not cut; an address with as many handshakes in progress as it may have is turned away until they end | cli | M8a |
| S-085 | A relay that restarts: the daemon comes back to it and the sessions through it resume | cli | M8a |
| S-128 | Someone joins from anywhere a machine that was at no relay: both ends record the join, and the machine stays at its relay for them | cli | M8a |
| S-129 | The relay can't be turned off from a device that reaches its machine only through it: refused, saying why, and nothing is cut | cli | M8a |
| S-133 | A machine first reached by its `y1:` address is reached directly while its relay is down: the connection that went direct goes on, and its owner's home dials it at the address it told | cli | M8a |
| S-134 | A machine that moves to another network while it is reached through its relay: its connection to the relay is taken over from where it is now, and every key typed through it arrives once, in order, on the same attachment | cli | M8a |
| S-135 | A machine paired at the command line is let into a session's chat by the client of the window it paired through, and offered it by the machine | cli | M8b |
| S-137 | A relay and a machine of different releases work together: this build's machines pass packets through a released relay, and a released daemon dials through this build's relay | protocol | M9c |
| S-138 | Stopping this machine's daemon keeps its terminals running | cli | M9c |
| S-139 | A machine on release 0.1.1 takes this build as an update and keeps every session, member, history, invite and running terminal | protocol | M9d |
| S-140 | Release 0.1.1 and this build work together, in pairing, joining, each one's command line with the other's daemon and yori connect to a 0.1.1 server; going back to 0.1.1 is refused plainly while this build's daemon runs | cli | M9d |
| S-141 | A checked end is refused while someone it doesn't name watches or drives the terminal, naming who is on it now, and ends the terminal once they are named; everyone on it is told who ended it and who removed it | protocol | M5q |
| S-142 | A server listening at `127.0.0.1` and one at `::1` are both reached | cli | M8f |
| S-143 | A terminal driven while a forward downloads on the same machine pair echoes its keys as promptly as with the link idle | cli | M8f |
| S-144 | A forward through a relay; a forward whose connection ended serves the next request on a new one | cli | M8f |
| S-145 | A forward listens at the machine's port when it is free here, at another when it is taken, said, and on loopback alone | cli | M8f |
| S-146 | A forward outlives its server's restart, the command that opened it and its daemon's restart in place; `--stop` ends it | cli | M8f |
| S-147 | A server started in a terminal is told to the machine's owner within a second, and told gone when it stops; a member is told no ports and refused the list of them; no lookup runs while the terminal is idle | protocol | M8f |
| S-148 | Each refusal, in the daemon's words: nothing listens there, the port here is taken, no such machine, and the machine isn't answering | cli | M8f |
| S-149 | An owner's device forwards a machine's port; a member's forward is refused | cli | M8f |
| S-150 | Kept chats resume in their own panes after reboot | protocol | M10b |
| S-181 | An owner reviews a handover, opens a separate private agent and explicitly pastes without submitting | protocol, cli | M10e |
| S-182 | An owner forks a conversation in the same folder and keeps both agents running privately | protocol | M10c |
| S-183 | Agent tools report no listening app and refuse setup in a scratch home | cli | M10g |
| S-222 | A remote Linux terminal with no host audio daemon captures a live passed microphone stream via `parecord` and survives `yori restart` mid-recording | protocol | M10i |
| S-223 | Shared session microphone authority, cross-terminal `SO_PEERCRED` isolation, immediate control-handover cutoff, live-mic presence, and coalesced history metadata | protocol | M10i |
| S-224 | Dedicated `yori-mic/1` QUIC datagrams keep keystroke echo prompt on a shaped 20 Mbit/s 60 ms link and stream cleanly through a relay | protocol | M10i |
| S-225 | Fast focus-switch between terminals reuses one warm `yori-mic/1` connection, multi-window same-person takeover sends `TakenOver`, and channel close clears presence | protocol | M10i |
| S-231 | An owner creates a file and a folder, renames and moves both and uploads a new file, on their own machine and on one they paired with; whatever would land on something already there is refused with its path as a value and replaces nothing | protocol | M5w |
| S-232 | An owner deletes a file, a symlink (what it leads to is untouched), an empty folder, and a full one only when asked to with everything in it; `/` and the home are refused; an editor of a session there is refused every file operation, changing nothing | protocol | M5w |

The app's scenarios have a catalog of their own, in the app's own
scenarios doc.

## Fake programs for scenarios

Scenarios don't depend on real agents or the user's shell config:

- `/bin/sh` with a clean environment (`env -i`, `PS1='$ '`) for shell
  behaviour. Every program a person starts runs so, keeping only what the
  daemon gives each terminal's program (`YORI_SESSION`, `YORI_TERMINAL`,
  `YORI_TERMINAL_TOKEN`), so a `yori` run inside acts as its terminal
  (`person::KEEP_TERMINALS_OWN`).
- `cat` when only echo matters.
- `yori-fake-agent`: the stand-in for a catalog agent,
  a `/bin/sh` script in every process machine's `<home>/.bin/`, first on
  its `PATH` (`stand_ins::install_stand_ins`). Linux names a script's
  process after the script, so there its shell is `/bin/sh`; macOS names
  it after its interpreter's `argv[0]`, so there its shell is a link to
  `/bin/sh` named `yori-fake-agent` (in `<home>/.bin/.sh/`). It is
  `yori-fake-agent` on both, and no system program runs by another name
  where it needn't (a multicall build, such as a Rust coreutils' `sleep`,
  refuses to). It prints "fake agent ready
  in <folder>" (then, started with a conversation, `--session-id <id>`
  or `--resume <id>`, "fake agent conversation: --resume <id>"), echoes each
  line it reads ("fake agent heard: …"), and on Ctrl-C prints "fake agent
  ended" and exits 130 (a story waits for that before typing to the shell
  again: a Ctrl-C drops what's typed after it until then).
  `Program::FakeAgent` runs it directly; the app's test catalog
  (`YORI_TEST_CATALOG`, `app::TEST_CATALOG`) names it after shipped entries.
  S-150/S-182 use Rust native-chat stand-ins. Started as
  `yori-fake-agent status` (`Program::ReportingAgent`), it asks for reports with `ESC ] 7501 ; ? ST`.
  It prints "fake agent status: answered" (then reports idle) or "… unanswered".
  `report <body>` sends `ESC ] 7501 ; <body> ST` and prints "fake agent reported: <body>".
  `bell` rings either way. In `status` mode every other line it hears
  starts a turn (it reports `working`, prints "fake agent heard: …", and
  after its delay, 0.2 s, reports `done` and prints "fake agent done:
  …"); `slow <secs>` sets the delay; `ask permission|question|auth`
  reports `blocked` with that kind ("fake agent asked: …") and waits for a
  line `y` ("fake agent was answered" once its turn ends); `fail` reports
  `error`; `title <text>` and `msg <text>` give its reports those words,
  base64'd, reporting its state again at once ("fake agent titled: …",
  "fake agent says: …"); `idle-ends` makes its turns end `idle`; `exit
  <n>` ends it with that code ("fake agent exits <n>"). Every report it
  makes itself carries `app=yori-fake-agent`. Run from a shell
  (`yori-fake-agent status`), it is a tool with a process group of its
  own, whose records go once it ends (S-070). `helper <args>` runs `yori
  run <args>` from inside its terminal and prints "fake agent ran: <exit
  code>"; `wait <args>` runs `yori wait --json <args>` and prints "fake
  agent waited: <exit code> <object>". Its `yori` is the
  run's build, linked into `<home>/.bin/` with the stand-ins.
  The app smoke checks' own copy (not a scenario's) also takes, for 0.4.2's checks: `wtitle
  <text>` (the window's title by `OSC 2`, so started without `status` it is
  an agent known only from its title: `✳ …` waiting, a spinner first
  working), `bell`, `notify9 <text>` and `notify777 <title>;<body>` (`OSC
  9`, `OSC 777`) and `progress <n>` (`OSC 9;4`, never a notification); the
  `notifications` smoke check uses the first two, and a shell's `printf` for
  `OSC 777`. No scenario changed: S-071, S-073 and S-101 still pass as
  written.
- `yori-fake-editor`: the stand-in for the catalog's editor, beside the
  agent in `<home>/.bin/`. It notes the folder it was asked to open, one
  line each time, in `<home>/editor.opened` (`EDITOR_OPENED`), and ends.
  Every app person's `settings.toml` names it as the `editor`, and the test
  catalog lists it; nothing starts a real editor.
- `yori-fake-server`: a server that listens, beside the agent in
  `<home>/.bin/`: Perl's own `IO::Socket::INET` listening on a TCP port
  of `127.0.0.1` the system picks, printing "fake server <pid> listening
  on 127.0.0.1:<port>", then closing each connection made to it,
  until it is ended. S-147 runs it.
- `node`: the stand-in for Node.js, a tool with a packaged mark, beside the
  agent in `<home>/.bin/` and made as it is: `node <secs>` runs that long,
  `sleep` its child, or until Ctrl-C. S-132 runs it; nothing runs a real
  Node.js, and no system program is run as `node`.
