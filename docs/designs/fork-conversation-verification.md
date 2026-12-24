# Native fork implementation and verification

Gate [M10c](../gates/M10c.md); [design](fork-conversation.md).
This is an implementation checkpoint, not final acceptance.

## Environment and boundary

All development uses distinct short scratch YORI_HOME, YORI_APP_HOME and
YORI_CONFIG_HOME, with NEXTEST_TEST_THREADS=4. HOME and CODEX_HOME are unchanged.
Cargo selects the workspace, uses the repository cap wrapper and at most four
jobs. No publication, installation, real service changes or provider-agent
interoperability is part of these checks. Scratch stand-ins expose synthetic
argv, hook IDs, process identity and current directories on real PTYs.

Disposable package archives/index entries are approved for combined API
verification. No cross-repository path dependencies or branch version/lock
changes. App verification against those packages must be labeled separately
from the default published dependency graph, whose client lacks the new API.

## Earlier evidence, before final review corrections

- Workspace baseline check passed before adding the client API.
- Protocol/selected client suite: 298 tests passed; schema compatibility and
  workspace Clippy passed before the checked-spawn integration changes.
- Native observation/integration regression selection: 26 tests passed.
- Exact destination selection: seven client tests passed before replacing
  listing-dependent Created handling with typed exact-ID replies.
- S-182 and S-150 passed using Rust stand-ins. The earlier S-182 had only one
  child recovery, so it does not prove the expanded persistence requirements.
- App worker reported 550 isolated model tests plus 17 focused tests passing.
  Those preceded the typed ForkError bridge correction and are not evidence
  that the final packaged application compiles.

## Review corrections and current evidence

The race `chat_changes_while_dispatch_waits_for_trust` failed before the fix:
the same foreground process reported a new UUID while the fork waited for the
trust guard, but the queued command retained the old UUID. Full source recheck
now runs after acquiring that guard. Final authority checks avoid taking
identity/changing_keys while holding sessions. A successful exact-source check
under sessions is the explicit start commitment; later sharing/removal is
ordered after it. Trust mutations remain excluded through enqueue.

The checked-folder implementation pins the original directory until the holder
reply, including cancellation of the requesting future. The child verifies its
descriptor, uses fchdir, and verifies the absolute path still names that inode.
An independent source review accepted this mechanism with the pending-pin
lifetime requirement. Actual holder wiring still needs combined verification.

An isolated Rust test harness compiled the owned checked_folder module and
existing platform command/scratch modules against already-built dependencies:

```text
rustc --edition=2024 --test -D warnings target/fork-folder-check.rs
  --extern anyhow=<workspace-built rlib> --extern libc=<workspace-built rlib>
  -L dependency=target/debug/deps -o target/fork-folder-check
target/fork-folder-check --test-threads=4
```

Four Linux tests passed: actual child cwd, replacement before holder open and
after descriptor capture, unlinked directory refusal, and search-only directory
permissions. The harness suppresses dead-code warnings for unused portions of
the imported modules only; it is not a workspace Clippy result. Its child pwd
processes were waited for; no daemon or persistent holder was started by it.
macOS O_SEARCH behavior has not run on this Linux host.

The stronger checked process snapshot currently refuses on macOS because
native loaded-executable vnode identity is not implemented. This is an unmet
macOS fork-support requirement, not merely missing test evidence. Ordinary
display probes remain unchanged. Linux stand-in results cannot establish native
installed Codex/Claude interoperability or macOS support.

The attempted combined regression command was:

```sh
scripts/capped.sh cargo nextest run --workspace --offline --locked -j4 \
  -E 'package(yori-daemon) & (test(checked_folder::) | test(cancelling_a_spawn_waiter) | test(request::forking::races))'
```

It failed during concurrent handover schema integration, before running tests.
Subsequent scenario builds reached the shared harness but failed on its missing
AgentHandover message-family arm. These are integration blockers, not passes.
Targeted formatting and git diff --check have passed at checkpoints.

Follow-up combined command, also selecting client v17::fake::starting, stopped
first on missing CheckedPasted reply routing and then on the in-progress
request/agent_handover/paste module. Neither attempt ran tests. The latest log
is target/fork-focused-latest.log. A source-removal-before-commitment regression
now complements the accepted post-commit removal test. A same-PID interpreter
replacement regression is added before the stronger snapshot implementation;
that native image binding correction is independently approved in the checked
handover integration design and is now owned by the coordinator.
Compilation blockers prevented executing that regression against the old
snapshot. There is no observed pre-fix failure for same-PID replacement; its
first executed result must be labeled post-fix evidence.

The independent follow-up artifact native-fork-followup-review.md accepts the
authority, pinned-directory, lineage, exact result and pane-source corrections
by inspection. It found a confirmed-before-listing app lifecycle defect. Its
new regression failed at the second rebuild before the app correction; 553
isolated app model tests then passed, including older/eventual listing and
explicit close. Those tests still do not establish full packaged app builds.

## Expanded persistence scenario

The first execution of expanded S-182 passed in 6.623 seconds, using local Rust
stand-ins on real scratch PTYs. The report is
`target/scenarios/S-182/20261219T172447.851774Z/story.md`. Both source and fork
session/terminal identities, agent PIDs and holder PIDs survived planned daemon
restart and a daemon crash. After ending the sources, two successive fresh-token
recoveries resumed only the known child. Four recorded launch token hashes were
pairwise distinct. A later mixed-case parent report led to shell fallback, not
parent resume. The unidentified fork also fell back to a shell. Checked public
commands, histories and state records did not expose the parent ID.

Commands used scratch homes, four build/test workers, offline Cargo and the
cached relay binary, with no provider-agent launch:

```sh
scripts/capped.sh cargo build --locked --workspace -j4 --bin yori-scenario --bin yori
scripts/capped.sh just scenario run S-182 --json
scripts/capped.sh cargo clippy --locked --workspace -j4 --bin yori-scenario --no-deps -- -D warnings
```

The build, scenario and selected Clippy exited successfully after shared schema
and routing compilation blockers cleared. A dependency emitted a missing-docs
warning for handover PasteIncomplete.bytes_written; this is not a clean full
workspace Clippy claim. This run predates the stronger native-image correction,
which needs its own regression and final combined validation. The scenario
harness owns cleanup of its scratch daemons and holders.

The scenario worker subsequently split persistence orchestration to satisfy
function limits without changing the assertion sequence. Formatting and its
function audit passed; rebuilding then stopped on the pending verify_launch
method. Final S-182 must therefore cover both that refactor and native matching.

## Final integration checkpoint

The next S-182 attempt (`target/fork-final-s182.log`) exited 101 before
executing the scenario: holder/requests.rs:37 dereferenced CheckedSpawn during
an in-progress shared boxing change. No scenario failure or pass was observed.
Shared builds were then held for the shared owner's explicit code freeze and
fresh final binaries; this worker did not overlap that compile ownership.

After the shared owner froze semantic code and handed off the final binaries,
`scripts/capped.sh just scenario run S-182 --json` passed in 6.253s with jobs
one and four test threads. Log: `target/fork-s182-frozen.log`; report:
`target/scenarios/S-182/20261220T025302.294203Z/story.md`.
This fresh run includes the persistence refactor and stricter native-image
matching. It uses Rust agent stand-ins, not installed provider agents. The
temporary explicit original resume is non-kept, so it is gone before the two
kept-child recoveries; the scenario also waits for exactly one recovered agent.
Four distinct token hashes and the final mixed-case-parent shell fallback pass.
The scenario harness cleaned up its own scratch daemons and holders.
The exact tested daemon binary is copied into the final disposable package
snapshot with its SHA-256 recorded for the app's subsequent runtime checks.

The frozen focused run passed all 42 selected tests in 19.896s (1870 skipped),
with jobs one and four test threads. Log: `target/fork-focused-frozen.log`.
Exact command:

```sh
scripts/capped.sh cargo nextest run --workspace --offline --locked -j1 \
  -E '(package(yori-daemon) & (test(checked_folder::) | test(cancelling_a_spawn_waiter) | test(request::forking::races) | test(start_terminal::checked) | test(kept_chat::) | test(resume_chat::) | test(fork_conversation::))) | (package(yori-client) & test(v17::fake::starting))'
```

This includes source removal/sharing before commitment, sharing/removal after
commitment, serialized caller revocation, changed UUID while waiting for trust,
actual-holder UUID/directory replacement after enqueue, cancellation pin lifetime,
legacy-reader refusal, failed observation writes, persisted exclusion and typed
refusal/unknown/exact-ID client results. Same-PID interpreter replacement passes;
this is its first observed execution, after the stronger native snapshot fix,
not a measured failure against the old implementation.

The supplementary selection passed all 259 tests in 2.845s (1310 skipped),
including all protocol tests and holder environment stripping. Log:
`target/fork-boundaries-frozen.log`; command:

```sh
scripts/capped.sh cargo nextest run --workspace --offline --locked -j1 \
  -E 'package(yori-proto) | (package(yori-daemon) & (test(holder::spawn::tests) | (test(fork) & not test(request::forking::races) & not test(kept_chat::))))'
```

The shared owner additionally records clean final workspace/all-target Clippy,
formatting, schema and dependency-policy checks in the handover integration
record. Those are shared-owner results, not duplicate invocations by this
worker. Broader workspace/doc tests remain under that owner's coordination.
Touched-file counts are in `target/fork-all-touched-line-counts.txt`. All new
owned non-test source/docs are at most 400 lines; oversized protocol/doc files
predate this work and their total lengths do not grow. The scenario catalog's
new entries are offset by tightening its affected stand-in explanation.

Remaining acceptance evidence:

- The shared owner coordinates broader workspace/doc tests and whole combined
  handover/fork review; this worker does not duplicate those runs.
- The app uses fresh final local archives. Its workspace/all-target check,
  567 selected tests, warnings-denied Clippy, S-102 and opens/tabs smoke on
  X11 and Wayland passed. S-102 exercises actual menu refusal, not a successful
  native-agent fork UI flow; these checks do not replace the full app soak.
  Independent source review accepted the exact-ID lifecycle, action-bound
  keyboard/mouse menu dispatch and surviving-window refusal reporting fixes.
- Native installed-agent interoperability remains unrun and unauthorized here.
  macOS checked launches remain unsupported until loaded-executable facts are
  implemented and independently verified. Linux stand-ins do not close that gap.

Scenario/test harnesses own their scratch daemon and holder lifetimes. Any
remaining scratch process must be identified as belonging to this work before
cleanup; existing services and other workers' processes are never stopped.
