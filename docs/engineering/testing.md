# Testing guidelines

Status: **Agreed**

## Layers

| Layer | Where | Speed | Proves |
|---|---|---|---|
| Unit | `#[cfg(test)]` next to the code | ms | A function or type does what it says. |
| Property and fuzz | `proptest`, `cargo fuzz` | minutes, in the soak | No panics on any input; state machines keep invariants. |
| Harness | each scenario harness's own tests | < 1 s | The harness itself: checks fail with what was seen, the scenario limit, cleanup, the catalog matches the code, a killed harness leaves nothing behind. |
| Scenario | the repository's scenarios | seconds | Real processes, real PTYs, several people and machines, end to end. |
| Performance | `criterion` benches + scenario timings | minutes | The repository's budgets hold. |

The layers of each repository's own crates are in its own testing doc.

Push tests to the lowest layer that can prove the behaviour, and prove each
user-visible behaviour with at least one scenario.

## Safety

An unbounded fork bomb in a test terminal once took the whole dev machine
down. So:

- **Never run unbounded stress tests, fork bombs or memory floods**, in a
  test, a scenario or by hand. Prove a limit with a tiny cap (a terminal
  capped at 32 processes) and a bounded loop (at most a few hundred
  short-lived processes); never by filling memory.
- **`just test`, `just check` and every recipe that runs scenarios or
  smoke checks run in a capped scope**
  on Linux when `systemd-run --user` works (`scripts/capped.sh`: at most
  8192 tasks, threads included, and 8 GiB), and as they are otherwise
  (macOS, a container), saying so. The scope goes in the slice the caller
  runs in when that is a slice of its own (a capped `yori….slice`, or
  `yori.slice` from inside a Yori terminal), so the caller's caps still
  hold; otherwise in `app.slice`. Run anything else by hand inside a
  scope too, with caps of your choosing, e.g.
  `systemd-run --user --scope -q -p TasksMax=4096 -p MemoryMax=6G -- cargo test`.
- **Cleaning up a slice** is `systemctl --user kill --signal=KILL` first,
  then `stop` and `--no-reload revert`, so it never waits out a stop
  timeout and never reloads the user manager.
- **Nothing a test runs reloads the user manager** (no `daemon-reload`,
  no `revert` without `--no-reload`). A reload re-announces every unit
  (about 250 on the dev server), and a desktop listening to the manager
  may answer each one: the dev server's desktop shell asks for all the
  properties of one of its units about 3,300 times per reload, which takes the manager
  about 4 s to answer. With a reload per machine, six jobs kept it busy
  all the time: every `systemd-run` and `systemctl` on the host (each
  daemon, holder and terminal, the real Yori's too) waited up to 11 s,
  and 32 of 70 scenarios timed out. A stopped slice is unloaded at once,
  so nothing loaded keeps the settings a `--no-reload revert` drops.
- **Tests never touch the real `yori.slice`:** a test that wants cgroups
  gives its daemon a slice of its own, and a daemon with a clean
  environment (no `XDG_RUNTIME_DIR`) finds no user manager and uses the
  fallback.
- **Tests never put files in the real runtime folder:** a program a test
  starts that would put files under `XDG_RUNTIME_DIR` puts them in its
  scratch home instead.
- **Never the real network**. Everything a test starts listens and
  connects on loopback only, at ports the OS picks, with no root, no
  traffic control, no firewall rules and no namespaces (the tests that
  need root alone make network namespaces, their own, and remove them).
  What stands in for a network between machines has bounded queues,
  delays and links, and a test sends fixed, small amounts through it;
  none floods.
- **Nothing is announced or browsed on a real network**. A test that
  needs a LAN gets a stand-in on loopback that reaches the run's own
  machines only, never mDNS; every other test home has none.
- **SSH only to the run's own container**. A test that reaches a server
  reaches a container made for its run, on a network of its own that
  reaches nothing outside the host, capped, never privileged nor on the
  host's network, and removed at the end (by the watchdog if the harness
  dies). Nothing a test does runs `sudo`, `loginctl enable-linger` or a
  user unit on the real machine, or reads `~/.ssh`.
- **Build output stays on disk**, never in `/tmp` (often a small RAM
  disk); scratch homes are tiny `/tmp/yori-XXXXXX` directories.

A repository whose tests start more than programs on loopback (scenario
machines, an app, a display server, a container) keeps the safety rules
for them, besides these, in its own testing doc.

## Rules

- **Isolation.** Every test uses its own `YORI_HOME` (a temp dir) and its
  own daemon. Never connect to, signal or stop the developer's real daemon
  or app. Unix socket paths have a ~104-byte limit, so scenario homes live
  under a short temp path (`/tmp/yori-<random>`).
- **No sleeps.** Wait for a condition with a timeout. A fixed sleep is a
  flaky test waiting to happen, and a slow one: wait on the event itself.
  Where nothing tells a test that it happened, poll for it with the
  crate's one helper, never a loop of its own. Where the event can't be seen
  at all, give it a signal a test can read rather than wait a while: a
  test-only hook, a field of the state a test reads, or a log line the
  test already reads. That something does *not* happen is shown
  after something that would have come after it: a mark typed through
  the same terminal, the daemon's word that
  it carried on. A quiet time that is itself the check (no frame drawn
  for a second) stays a time. Keys meant for a program typed into a
  shell wait for that program's own word that it reads them (a line it
  says back: `cat` showing `ready` under the terminal's echo of it; a
  marker it prints once its modes are set, `echo raw-$((1+1))`), never
  for the screen clearing or a prompt, which come while the shell still
  has the terminal; and what a program did is looked for on the pane's
  screen, not in the frame last drawn, which may still be one from
  before. Each repository's own testing doc names its helpers and hooks.
- **Deterministic.** No dependence on wall-clock time, ordering of hash
  maps, the user's shell config, or the network. Use `cat` or
  `/bin/sh` with a clean environment where the program doesn't matter. A
  bound on work is checked by counting the work, not timing it; where the
  time is worth seeing, a test prints it, not judged.
- **Name tests as behaviour**: one driver with many watchers, an old
  client turned away. A failing name should tell you what broke.
- **Test the refusal.** Every permission has a test that someone without it
  is refused, and that the refused action had no effect.
- **Failure messages carry state.** Assert with the actual value in the
  message (`assert!(seen.contains(x), "{seen:?}")`).
- **Clean up.** Tests leave no processes or files behind. Harness types
  kill their processes on drop. Holders outlive daemons on purpose (in
  their own sessions), so stopping a daemon doesn't stop them: a test
  that runs a real daemon also stops its home's holders (found by
  `holders/<pid>.sock`, checked to be a `yori holder --home <that home>`),
  and the harness watchdog does the same if the harness dies.

## Timers in tests

Waiting out a product timer at its real length proves nothing a shorter
one doesn't, so tests run every product timer short (the owner,
2026-11-13: "a complete waste to wait around for 10 to 30 seconds doing
nothing to show a timer"):

- **The short values are for tests only**, switched on by a variable of
  the program's own, never in a config file; a program that serves others
  takes it only when a test started it ("Settings for tests"). Without it
  every timer is exactly its real value. Each short value is far above
  what the work it bounds takes on a loaded machine (load around 15 on the
  dev server), so only a test waiting for it to fire sees it fire.
- **Every harness sets it**, for every program it starts.
- **A test about a timer reads it from where the code does**, never a
  copied number: it asserts the timer fires, and what follows, on
  whichever values it runs. Where two
  timers must fire in a set order, the short values keep it.
- **Where a short value can't hold the test's meaning, the test says so
  and runs on the real one.**

Each repository's own testing doc says how its programs' timers are
shortened, and which of its tests run on the real ones.

Timers no test waits out stay where they are: a frame's pacing, polls of
milliseconds, how long a mark shows, and limits of minutes or
hours no test reaches. A new product timer a test would wait out is
shortened with the program's others, with its short value and why it is
safe.

## Settings for tests

A test marks every program it starts that serves others (a daemon, a
relay), and nothing else does, with a marker variable of that program's
own. Every harness sets it beside the short timers. Only a program so
marked takes the settings for tests.
Each is said in its log as for tests only. A program a person started
takes none of them: it says in its log that it ignored each one set, runs
on the real timers, and never passes an ignored timers switch on to what
it starts.

Otherwise only a program that serves others is gated. A person's own
processes (a command line, an app) still take the short timers from any
environment: short timers there change only
how soon that one process looks again or gives up, for the person who
set the variable. Nothing anyone else does, and nothing kept, depends on
them. A program that serves others (a daemon serves everyone its
machine trusts) outlives the shell
it was started from, so a stray variable would change it for all of
them; that is why it alone is gated.

A setting that stands in for what only the system knows (this user's
home in the user database, say) changes what a program decides is real, so
it isn't gated by a marker but by the build: only a debug build, which
tests run and no install makes, takes it.

Each repository's own testing doc names its programs' markers and
settings for tests, and its interface for tests.

## What every change needs

| Change | Required tests |
|---|---|
| New protocol message | Round-trip test; a test at the program that serves it for its effect and its refusal; doc in the protocol's own doc. |
| New permission rule | Allowed and refused cases at the program that decides it; covered in the catalog scenario for that story. |
| Bug fix | A test that fails before the fix, at the lowest layer that reproduces it. Not a new scenario. |
| New user-visible behaviour | Its catalog scenario (extend an existing one where the story fits). |
| Platform quirk | A test that runs in `just check` on that platform. |
| Performance work | A bench or timing scenario showing the gain. |

## Property and fuzz targets (keep these running)

Each repository's own testing doc lists its property and fuzz targets.

## Where tests run

On the builders' and the coordinator's own machines; there are no CI or
nightly workflows. Release builds are the one workflow left, on GitHub's
runners, in a repository that makes releases (its releases doc says how).

- **Before merging:** `just check` once (fmt, clippy with no warnings,
  the tests: `cargo nextest run`, which runs every test binary's tests
  at once, each in a process of its own, and `cargo test --doc`, and
  `cargo deny`), and the scenarios and smoke checks the task touches,
  once. A failing test's output is printed as it fails and again at
  the end, and the last run's results are in
  `target/nextest/default/junit.xml` (`.config/nextest.toml`; each run
  writes it anew), so a failure seen once is fixed from what it said,
  not lost to a filtered summary. Every crate is in the workspace, so
  `just check` builds, lints and tests them all.
- **The coordinator's soak:** every suite, now and then, on the dev
  server: `just check`, every scenario and smoke check, the tests too
  slow for `just check`, the tests that fetch releases and the tests that
  need root, three sweeps, at normal parallelism,
  with no `--repeat`. Fuzzing (10 minutes per target) and benches join the soak when
  they exist. A test that needs root (through passwordless sudo, which
  the dev server has) is ignored by plain test
  runs, never skipped where it runs: without passwordless sudo it fails,
  saying so. Each repository's own testing doc lists its suites outside
  `just check`.

**Tests pass every time, so nothing is proved by repeating them** (the
owner, 2026-11-11). A test that passes only some runs is a bug, in the
test or in the code, and is fixed, never re-run until it's green.
Timing is the usual cause, so a test:

- waits for the condition it needs (a line on the screen, a message, a
  file, the prompt) with a generous deadline, and never sleeps a fixed
  time hoping something is done;
- never assumes an order between things that run at the same time
  (two connections, two daemons, a program and its output) unless it
  waits for the first before starting the second;
- finds what it acts on just before acting (a row on the screen, a
  window's size), after waiting for the screen to stop moving;
- has deadlines measured in seconds, not milliseconds, unless the
  timing is itself what it tests, and then says so and allows for a
  slow, busy machine.

**What runs when:**

- **While building:** `just quick` (fmt, then clippy and tests for the
  crates changed since `main`), the task's scenarios and the smoke
  checks it touches, once.
- **Before the task's pull request:** `just check`, the task's
  scenarios and the smoke checks it touches, once.
- **After review fixes or a merge from `main`:** `just quick`, the
  task's scenarios and the smoke checks it touches, once. The soak
  covers the rest.
- **A change to docs only:** none of them.
- **At the stage's sign-off:** every scenario and every smoke check,
  once, as the repository's own testing doc says.
- **In the coordinator's soak:** every suite, three sweeps (above,
  "Where tests run"), so the slow tests and the scenarios and smoke
  checks a task didn't touch run there.

**A failure seen once counts.** Any run that fails (yours, a review's,
the soak's) is looked into the same day: reproduce it (here a runner's
repeat count, `--repeat`, is the tool, to find a failure,
not to prove a pass), fix the cause, and say in the pull request what
it was. One that can't be fixed at once is quarantined with an issue,
never retried into passing.

## Running

```sh
just quick                                  # while working: fmt, clippy and tests for the crates changed since main
just check                                  # once before merging: fmt, clippy, tests (capped), cargo-deny
just test                                   # every test but the ignored ones (capped)
cargo nextest run -E 'package(<crate>) & test(/^<file>::/)'   # one file's integration tests (its tests/<file>.rs)
```

Each repository's own testing doc lists its other commands.

A test or the runner that starts `cargo build` itself leaves out the
variables cargo set for its own package (`CARGO_PKG_*`,
`CARGO_MANIFEST_DIR` and the like), from one list in each crate's test
support. ring's build script watches `CARGO_MANIFEST_DIR`, so a build
started with them would make ring, and everything built on it, stale for
the next plain build, a minute of every `just check`.

### One build

The tests, the scenarios, the smoke checks and the slow tests all run
what `just check` built: straight after it nothing compiles, and after an
edit cargo builds only what changed (and everything built on it). Cargo
shares an artifact only between commands that ask for the same thing,
the same package selection, features, profile, target and environment,
so they all ask alike:

- **The whole workspace, never `-p`.** Cargo resolves features for the
  packages a command selects, so a command that selects one package
  builds without what the other crates turn on, and so builds every crate
  it reaches a second time. So every
  command selects the workspace and picks what it builds or runs with
  `--bin`, `--test` or a nextest filter: a runner is built with
  `cargo build --workspace --bin <runner>` and run as the binary cargo
  built (`cargo run` takes no
  `--workspace`), and `just quick` runs `just check`'s own
  clippy.
- **The test build's features in the plain build.** A test build turns
  on every dev-dependency's features, a plain `cargo build` none of them,
  which splits every crate on them in two. So a crate of the workspace
  that is never shipped asks for them in its own `[dependencies]`, so the
  workspace's plain build matches its test build crate for crate. The
  shipped binaries are built alone and never have
  them, nor the harness: `just check` lints that build on its own,
  warnings denied, since what only a test hook reads warns only there.
- **One build of each program for a whole run.** The recipes that run
  tests run them through `scripts/with-test-yori.sh`, which gives the
  tests the programs they start by name, once for the whole run, as
  `YORI_BIN` and `YORI_RELAY_BIN` (built here, or a release fetched, as
  the repository's own testing doc says), so no test builds them again: on macOS each
  build, one that compiles nothing too, removes a program it built from
  `target/debug/` and puts it back, and a test starting it at that moment
  fails. A plain
  `cargo nextest run` still builds it in each test.

Each repository's own testing doc says what its crates ask for, and
where its programs come from.

Each test, the runner and each recipe still asks cargo itself, so run on
its own it builds what it needs, and nothing stale is ever run.

`just check` builds incrementally, as `just quick` does. With sccache
(standards.md, "Toolchain") only dependencies are shared between
worktrees: sccache keys a Rust compile on the checkout's absolute path,
so Yori's own crates never hit another worktree's, incremental or not.
Turning incremental off for `just check` was measured on 2026-11-12
(`--config profile.dev.incremental=false`; the environment variable
would change every sccache key, and every dependency would miss). In a
new worktree it took 631 s against 664 s, and after a one-line edit to
the daemon it was about three times slower to check again (clippy and
the test build, 105 s against 35 s), so it was left on.

### One test binary for each crate

Cargo makes a test binary of every file in a crate's `tests/`, and each
links the whole crate and everything it depends on: 50 files were 50
binaries of 8 to 115 MB, most of them the same code. So each crate has
one, `integration` (`autotests = false` and one `[[test]]` in its
Cargo.toml), whose root is `tests/main.rs`, with each file in `tests/` a
module of it. The files stay where they were.

- **A new test file is a `mod` line in `tests/main.rs`.** Without it the
  file isn't built, and its tests don't exist.
- **A test's name starts with its file's**: `<file>::…` for
  `tests/<file>.rs`. So one file's tests are `cargo
  nextest run -E 'package(<crate>) & test(/^<file>::/)'`. Every
  crate's binary has the one name, so `cargo test --workspace --test
  integration` would run them all: recipes and scripts pick with a
  nextest filter.
- **A test that runs its own binary again for one test**
  (`current_exe()` with `--exact`) names it with its module:
  `--exact <file>::<test>`. libtest passes when a name
  matches nothing, so each such test checks what the child said.
- **What a file's tests share** (`tests/support/mod.rs`) is one module
  of the binary, `crate::support`.
- Unit tests (`#[cfg(test)]` in `src/`) are the crate's own test binary
  as before, one for a library and one for each program.

A crate whose tests need a binary of their own says so in its
repository's own testing doc.

Nothing shares a process that didn't before: cargo-nextest runs every
test in a process of its own, whichever binary it is in.

Measured on 2026-11-13 (12 CPUs, sccache, from an empty `target/`;
another project's tests were running on the machine throughout, so CPU
time is the steadier figure): 65 test binaries of 3.72 GB became 23 of
1.09 GB, the test build (`cargo nextest run --no-run`) took 522 s of
CPU against 776 s (85 s against 158 s on the clock), and `target/`
after `just check` was 7.7 GB against 11 GB. What it costs: after an
edit to one test file its crate's whole test binary is compiled again.

### Sharing the machine

Two builders often share one machine (12 CPUs on the dev server), and many
tests start daemons, holders, a display server and apps, so a suite that
takes every CPU twice over loads the machine past what start-up waits
allow. `.config/nextest.toml` sets how cargo-nextest shares it out:

- **Tests at once:** one per CPU by default (one builder alone, or the soak).
  When sharing, cap it with nextest's own variable,
  `NEXTEST_TEST_THREADS=4` (each of two builders on 12 CPUs), which every
  `just` recipe passes through, or `-j 4` on a plain `cargo nextest run`.
- **Heavy tests take more than one slot** (`threads-required`): a test
  that starts several heavy processes at once (a display server with up
  to three apps and their daemons, a Docker container, several machines
  and a simulated link) takes two,
  so they can't all start together: under 4 threads, two run side by
  side. They are picked by the start of their names; nextest doesn't
  say when a name filter matches nothing, so each harness crate's test
  fails when a file
  named there for its package is gone. With fewer threads than that, such a
  test runs alone. Each repository's own testing doc lists its heavy
  tests.

Start-up waits wait for the thing itself (a display server saying its
display, an app's socket answering, a daemon listening, Docker finishing,
a program saying where it listens), with deadlines
that allow for a loaded machine: 60 s for a process to start or to exit
once stopped, and 90 s for one Docker command or a display server. A
process that ends before it is ready fails at
once with what it said. A promise of time across devices ("within a second")
is checked with five times its headroom, what is promised named beside
it, never at the promise itself:
on a loaded machine the clock also counts the harness looking. Product
timeouts are never raised for a busy machine. Each repository's own
testing doc gives its harness's timeouts.

**On a Mac, every new program is scanned before it first runs.** macOS
scans each new executable the first time it runs, and the suite makes
many: each build, the copies a test makes of `yori` (100 MB in debug),
the scripts tests write. One fresh debug `yori` took 1.4 to 1.7 s to
start the first time and 0.01 s after; a new two-line script, 0.4 s. In
a `just check` the scans queue, and a process started meanwhile waited 25
to 35 s (seen 2026-12-05: `syspolicyd` logged 44,000 lines in four
minutes). So every wait for a process to start or stop is a start-up
wait (60 s, above); a test that times a program it has just written
under a product's own limit runs it once first, to no effect, so the
scan isn't timed;
a test's setup dial that found nothing answering dials again within its
start-up allowance, any other failure ending it at once; and no test
waits on two things together without a bound. Programs started from an app on
the Developer Tools list (System Settings → Privacy & Security, after
`sudo spctl developer-mode enable-terminal`) aren't scanned, but that
reaches only what an app starts: Yori's own terminals are started by its
daemon, which listed there changed nothing (seen 2026-12-06), so checks
run in Yori are scanned either way.
