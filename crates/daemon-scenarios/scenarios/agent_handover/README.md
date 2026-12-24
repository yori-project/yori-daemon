# Checked handover scenario

S-181 exercises the public typed client API over a scratch daemon's socket,
with real holder processes and PTYs. The in-process daemon permits a separate
viewer to make one source shared without involving accounts or another host.
The owner uses the local CLI transport: a synthetic keyed owner grant alone
does not establish the current trusted ownership required for a source.

The dedicated Rust stand-in is compiled with the pinned `clippy-driver`, warnings denied,
into the scratch machine's private bin directory. It requires the system `stty`
command already used for terminal fixtures; it installs nothing. No real agent,
provider, credentials or external network is involved. The existing native-fork
stand-in remains untouched.

## Assertions

- Sources whose reviewed directory changed, whose process ended, or whose
  session became shared refuse before launch; a shared source cannot be observed.
- A successful handover returns distinct exact session and terminal IDs and a
  private destination in the reviewed source directory. Listing waits never
  repeat the launch. The original source retains its ID and running PID.
- A fixture acknowledgement before explicit paste proves no brief arrived at
  launch. One explicit call writes the exact UTF-8 brief between one pair of
  bracketed-paste delimiters, with no Enter or CR appended.
- The originating API client stays attached and has observed that its person
  drives before paste. The protocol person's separate view does not substitute
  for that attachment or weaken the ordinary-input control rule.
- A deliberately duplicated paste is refused. Ordered fixture acknowledgements
  verify that neither the duplicate nor an automatic extra write arrived.
- The stand-in does not echo its input. The sentinel must not occur in listings,
  session history metadata, launch records or daemon/holder logs. Only after an
  explicit fixture acknowledgement does the stand-in compare the received brief
  with argv/environment values in memory and persist boolean results; no values
  or paths are dumped. The fixture's private raw-input receipt is evidence, not
  product persistence, and intentionally contains the test brief.
- A fresh destination that execs a shell refuses a paste despite the old
  bracketed-paste mode. The replacement shell's own prompt and computed command
  response, including its PID matching the original fixture, are observed before
  attempting paste. A transient disappearing process during exec is not enough
  to satisfy this check. The standalone fixture execs from its main thread.

This is stand-in interoperability, not evidence about a real agent's draft
editor. Deterministic authority races, reconnect/partial-write failures and
post-check process changes belong to the backend and client regression suites.

## Verification

Use short disposable `YORI_HOME`, `YORI_APP_HOME`, `YORI_CONFIG_HOME` directories,
`NEXTEST_TEST_THREADS=4`, `CARGO_BUILD_JOBS=1` and the worktree's own `target/`.
Run `just scenario run S-181 --json` after the shared backend builds. Locked
milestone M10e is registered in the shared catalog helper's milestone set.

The standalone fixture is additionally checked with `rustfmt --check` and
`clippy-driver --edition=2024 --crate-name=handover_stand_in --deny=warnings`;
place its output binary in the same disposable scratch root.

Initial isolated build: blocked before scenario execution by the in-flight
backend's missing `request/agent_handover/paste.rs`. This is a compile baseline,
not evidence that the end-to-end scenario reached its paste assertion.

The fixture alone passes two unit checks, warning-denied Clippy compilation,
and an interactive PTY check of exact framed UTF-8, marker ordering, boolean-only
metadata and explicit shell readiness after exec. These do not substitute for
S-181. Further workspace compilation is coordinated through the parent using
the worktree's ordinary target; the separate initial build was interrupted.

### Stand-in baseline, 2026-12-19

Recorded evidence under `target/s181-logs/`:

| Check | Result | Evidence |
| --- | --- | --- |
| Stand-in `clippy-driver --deny=warnings` | Passed, no diagnostics | `fixture-clippy.log` |
| Stand-in `clippy-driver --test --deny=warnings` | Passed, no diagnostics | `fixture-test-build.log` |
| Fixture test binary `--test-threads=4` | 2 passed, 0 failed | `fixture-tests.log` |
| Interactive PTY, exact receipt comparison | Passed | `fixture-pty.log` |
| Owned Rust files `rustfmt --check` | Passed | `format.log` |
| Registered-file whitespace check | Passed | `diff-check.log` |

The PTY check received one explicit marker before paste, then exactly 66 bytes:
two markers, twelve framing bytes and the 52-byte UTF-8 brief. No Enter or CR
was added. After replacement, the shell's own readiness prompt preceded the
test command and its computed output. Metadata matched only the three expected
boolean fields; the earlier diagnostic dump was removed from its scratch file.

The initial workspace compile failed before scenario execution (`build.log`,
missing backend paste module). A later compile was interrupted on coordinator
instruction (`build-3.log`). Neither is a passing end-to-end run or a reproduced
paste refusal. Subsequent runtime checkpoints follow below; the separate
initial target is no longer used.

### Catalog registration, 2026-12-20

The coordinator assigned the single M10e registration in
`crates/scenario/src/crate_checks/catalog.rs`. Inspection confirmed that `BUILT`
included M10c but omitted M10e. Added M10e only, preserving the existing fork
registration. This recognizes the locked milestone for catalog checks; it does
not mark implementation or end-to-end verification complete.

Before/after source inspection is recorded in
`target/s181-logs/catalog-recognition.log`. Formatting, whitespace and line-count
checks cover the change. At registration, compiled catalog tests and S-181
were pending the coordinator's shared build; registration started no Cargo process.

The runtime checkpoints below use freshly supplied binaries containing the
native checked binding and holder changes, not the earlier binaries from 17:24.
The replacement assertion requires the completed same-PID shell handshake;
end-to-end evidence is not inferred from fixture-only checks.

### Shared-binary checkpoint attempt, 2026-12-20

After the coordinator reported the fresh shared binary build, ran
`just scenario run S-181 S-182 --json` with disposable Yori homes,
`CARGO_BUILD_JOBS=1`, `NEXTEST_TEST_THREADS=4` and offline Cargo. Neither scenario
uses a relay; `YORI_RELAY_BIN=/bin/false` prevented a relay download and would
fail closed if a relay were unexpectedly requested.

The recipe's normal rebuild encountered a newer in-flight protocol change:
`start_terminal/program.rs:137` supplied `CheckedSpawn` where `SpawnChecked`
now required `Box<CheckedSpawn>`. It exited 101 before either scenario ran.
Evidence: `target/s181-logs/scenarios-checkpoint.log`. This is a compilation
integration failure, not an S-181 or S-182 runtime result. The shared production
file remains with its existing owner; no older binary was silently substituted.

The coordinator subsequently restricted shared Cargo and scenario recipes to
the shared compile owner until an explicit code-freeze and final-binary signal.
Subsequent runs for this worker are **S-181 only**, after that signal; S-182
remains with the fork worker. No shared rebuild is used to probe readiness.

### Final-binary source ownership baseline, 2026-12-20

After the explicit code-freeze and final-binary handoff, the repository recipe
ran S-181 and failed in 0.84 seconds with `SourceUnavailable`.
Evidence: `target/s181-logs/scenario-final-handoff.log` and
`target/scenarios/S-181/20261220T025245.688639Z/story.md`.
The original failure is preserved. The failure occurred while observing the
`changed` source, before changing its folder or attempting any handover launch.
The shell had printed its computed readiness marker and PID in the work folder.

Inspection found that the in-process harness admits protocol people with a
keyed role grant but does not establish that key as a currently trusted owner.
The production check requires both, correctly refusing this source. The fixture
now uses the harness's existing local CLI owner transport for source creation;
the public API client still observes and starts over its own local socket.
No production authorization or native observation check was relaxed.

### End-to-end completion, 2026-12-20

The local-owner correction passed observation, all three pre-launch refusals,
checked launch, exact paste, duplicate-paste refusal and source preservation.
It then exposed a fixture-only incompatibility: the harness history reader
requires a protocol person, not a CLI person. That 1.65-second failure remains
in `target/s181-logs/scenario-owner-transport.log`. The scenario now reads the
exact destination session's history through the typed public client API.

`just scenario run S-181 --json` then **passed**, one scenario, one job,
zero failures, **1.867 seconds**. Evidence:

- `target/s181-logs/scenario-typed-history.log`
- `target/scenarios/S-181/20261220T025735.750939Z/story.md`
- `target/scenarios/S-181/20261220T025735.750939Z/summary.txt`

This run used fresh short scratch homes, `CARGO_BUILD_JOBS=1`,
`NEXTEST_TEST_THREADS=4`, offline Cargo, the worktree's normal target and the
unused fail-closed relay setting above. Only this scenario was run. The recipe
rebuilt the changed scenario crate against the final shared backend.

All assertions completed, including the explicit replacement-shell prompt and
computed response with the original fixture PID before refusing checked paste.
The source stayed open with its original ID and PID; two deliberately launched
destinations were the only new sessions. The exact receipt proved framed UTF-8
without Enter and no extra write on duplicate delivery. Boolean-only metadata,
listing, event history, launch-record and log checks passed. These are Linux
stand-in results, not real-provider or other-platform interoperability claims.

No production change was needed to resolve either runtime failure. Broad
workspace quality checks and independent review remain coordinator-owned;
the scoped formatting and whitespace checks are recorded separately.

Final scoped checks also passed: warning-denied standalone `clippy-driver`
compilation and test compilation, both fixture unit tests with four test
threads, pinned Rust 2024 formatting and registered-file `git diff --check`.
Evidence is `target/s181-logs/final-fixture-clippy.log`,
`final-fixture-test-build.log`, `final-fixture-tests.log`,
`final-format-scoped.log`, `final-diff-check.log` and `final-line-counts.log`
in that same directory. The formatter corrected import order only after the
successful runtime run. Every new source file is below 400 lines; the existing
large scenario catalog received only its own row.

Harness teardown removed the successful run's root and both runtime failure
roots. A read-only `/proc` scan of executable/cwd links and command lines,
restricted to those three scratch roots and excluding the inspection shell,
found **zero remaining scenario processes**. The recorded source and replacement
PIDs were absent. Evidence:
`target/s181-logs/final-teardown-excluding-inspector.log`.
Earlier scan diagnostics remain: one command shadowed zsh's PATH variable,
and another counted its own inspection shell; neither is the final evidence.
No environment values were read or persisted for this process check, and no
process was signalled or manually cleaned up.
