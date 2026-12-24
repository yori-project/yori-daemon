# Checked agent handover: verification plan

Status: **Approved plan; verification in progress** (2026-12-20), with
[the design](agent-handover.md) and [M10e](../gates/M10e.md).
Execution evidence and outstanding platform limits are in
[the integration checkpoint](agent-handover-integration.md).

## Baseline and first tests

Ordinary Start has no reviewed source launch/folder precondition and
ordinary Input has no target process binding. Published Terminal has no
launch generation. This is inspected evidence, not a failing test run.

After design review, register dedicated tests through the owning worker
and demonstrate the missing behavior before implementing it. Use codec
tests for malformed boundaries, fake client peers for capabilities and
reconnect, deterministic daemon hooks for races, and real holders/PTYs
for process and folder facts. Never claim that an unregistered test ran.

## Checked launch

- Exact source session/terminal pair, observed launch and reviewed folder
  succeed; names, singleton session IDs, mismatched IDs, zero and stale
  descriptors refuse. A recovery reusing public IDs invalidates observation.
- Current local/paired owner succeeds; member roles and revoked requester
  or source starter refuse. Fork's helper restriction stays fork-specific.
- Shared, removed, exited or unreachable sources refuse with no new target.
- Pause source lookup, name resolution, pending-record write, environment
  resolution, holder acquisition and record_start. At every pause revoke
  requester/starter, share/remove source, change process/folder or begin
  daemon handover. Prove both refusal and absence of spawn.
- Test mutations before and after the documented authorization commitment;
  no retroactive cancellation claim for a later mutation.
- Replace directory/symlink between daemon observation and holder spawn;
  refuse or retain the committed open directory according to that exact
  ordering, never enter the replacement or fall back to home/root.
- Replace executable/script, reuse a PID, exec within one PID, replace
  foreground group or stale holder observation; never accept cached status.
- Successful start returns distinct exact destination IDs, installed argv
  and source cwd, while the original PID/output continue. No source input,
  kill, close, native fork command or conversation reservation.
- Pending/record write failures clean up destination start. Lost reply
  reports uncertainty, never retries or kills the source.
- Two deliberate starts create separate children; a UI double click
  dispatches once. No server review-token registry is needed.

## Explicit paste

- The app requires a separate user prompt-readiness confirmation. OSC idle,
  prompt text, raw mode or elapsed time alone dispatches no paste.
- Direct agent fixture acknowledges mode setup; user-action fixture asks
  for paste. Assert exact brief bytes inside one bracket pair and no
  appended Enter/CR. Receipt is from writer completion, not enqueue.
- Shell or exec replacement before the writer's check refuses with zero
  bytes. Same-PID replacement and inherited stale bracketed-paste mode
  cannot pass based only on a name or previous status.
- Keep the source and target owner/private checks at dispatch. Pause the
  operation and independently revoke/share/remove either. A changed
  source folder requires renewed review.
- Existing queued keys cause refusal, not deferred confidential input.
  Interleaving ordinary input cannot split the bracketed paste transaction.
- Output inserted into the holder ring after the daemon's mode observation
  refuses at admission. Output still buffered before ring insertion is not
  covered: test that limitation without calling it current readiness. Draft
  echo/repaint after admission must not truncate valid input. Pre-write refusal
  permits only another explicit action; attempted writes consume the slot.
- Fill the synthetic PTY's input capacity without a reader to exercise a
  bounded partial write, cancellation and completion. No unbounded
  blocking write_all or busy loop. Use tiny caps and explicit barriers.
- A partial write, lost reply, reconnect, daemon handover/crash, holder
  reconnect or kept recovery never replays text. A duplicate raw request
  cannot reuse the holder's consumed attempt. Another client and ordinary
  terminals cannot manufacture a valid handover target.
- Empty/oversized text, NUL, CR, ESC/paste terminators and malformed UTF-8
  refuse before effect; multibyte accepted text is byte-exact.
- Reproduce exec/foreground change after the final OS observation as a
  separate limit test. Report that external-process race honestly rather
  than claiming the mutex guarantees a future reader or freezing agents.
- Sentinel text is absent from argv, environment, launch records, workflow
  snapshots, history metadata, logs, Debug and app layout. When a fixture
  echoes it, ordinary screen/history persistence is permitted and disclosed.
  Do not invent a new terminal no-history mode.

## Client, schema and integration

Old peers receive no unsupported requests. Feature checks and sends use
the same link; reconnection invalidates observations and target authority.
Delayed listings do not change returned IDs or trigger another launch.
Partial/unknown paste answers are not displayed as success or zero-effect
refusal. App failure preserves edits/source and removes failed provisional
tabs. Copy remains a distinct explicit clipboard action.

Run additive schema bounds/round trips and compatibility, targeted daemon/
client tests, fmt, clippy with warnings denied, and S-181 once implemented.
Verify the app against disposable packaged artifacts. State whether
evidence uses synthetic fixtures or real agents; do not require credentials
or external agent calls for the synthetic scenario.

## Execution and scope

Every Yori run uses short scratch YORI_HOME, YORI_APP_HOME and
YORI_CONFIG_HOME. Use existing loopback-only harnesses, LAN/relay disabled,
watchdog cleanup and this worktree's own target. Never reset HOME or
touch another daemon's services/holders.

Set NEXTEST_TEST_THREADS=4, CARGO_BUILD_JOBS=1 and cargo -j1 after the recorded
compiler memory failure; retain the capped runner and workspace test filters.
Coordinate build slots and shared test-root edits with the fork worker.
Use apply_patch, check wc -l on touched files, review the complete owned
diff and keep new files/functions within the stated limits. Report tests
not run, failures and remaining platform evidence plainly.

## Verified commands

With those scratch variables and caps, the combined run used:

```sh
scripts/capped.sh cargo nextest run --workspace -j1 \
  -E 'package(yori-proto) | (package(yori-schema) & test(selected_payloads)) | (package(yori-daemon) & (test(agent_handover) | test(input_framing) | test(link::) | test(holder::program::source::tests) | test(holder::program::tests))) | (package(yori-client) & test(agent_handover))'
```

All 340 selected tests passed (target/agent-handover/final-focused-v2.log).
After the final absolute-script restriction, this narrower rerun passed 23 tests,
including all ten native regressions and thirteen existing display/parser tests:

```sh
scripts/capped.sh cargo nextest run --workspace -j1 \
  -E 'package(yori-daemon) & (test(holder::program::source::tests) | test(holder::program::tests))'
scripts/capped.sh cargo build --workspace --bin yori --bin yori-scenario -j1
scripts/capped.sh target/debug/yori-schema check
```

Logs are native-final.log, scenario-bins-final.log and schema-check-final.log in
target/agent-handover. These are Linux local-stand-in tests, not installed-agent
interoperability or macOS proof. Final scenario/app results belong to their
respective verification records; no full-workspace test completion is implied.

## Broader quality run

Workspace/all-target Clippy with `-D warnings`, formatting and offline dependency
policy checks pass. The dependency policy reports its existing allowed duplicate
version warnings. The repository's static test-build prerequisite passed.
The full no-fail-fast workspace run completed in 1,517.544 seconds:
3,791 run, 3,784 passed, seven failed and 53 skipped (exit 100).
workspace-final.log preserves these failures, without retries or golden changes:

- `golden::release_prints_its_sessions` (CLI release output).
- `events::a_subscriber_that_resumes_on_its_connection_is_told_a_terminal_exited_before_its_channel_says_exited`.
- `events::a_subscriber_with_a_backlog_is_told_a_terminal_exited_before_its_channel_says_exited`.
- `identity::a_member_removed_entirely_as_it_is_ended_still_let_in_is_told_it_is_let_in_no_more`.
- `sharing::a_member_who_falls_behind_across_a_resize_is_told_the_size_and_who_drives`.
- `sharing::a_member_who_falls_behind_gets_the_latest_redraw_not_what_they_missed`.
- `catalog::every_gate_locked_or_done_is_a_milestone_being_built` (M9e).

Commands used the scratch homes and caps above, offline Cargo and an explicitly
selected already-cached relay binary (no release fetching):

```sh
scripts/capped.sh scripts/test-builds.sh
scripts/capped.sh scripts/with-test-yori.sh cargo nextest run \
  --workspace --locked --offline -j1 --no-fail-fast
scripts/capped.sh cargo test --workspace --locked --offline --doc -j1
```

The event failures receive Exited while the observed listing remains Running;
the identity failure receives Output where removal notification is expected.
The redraw failures see an earlier size and an extra redraw. Their
baseline-versus-regression status is not established. The unrelated M9e gate
is already Locked at HEAD and already absent from HEAD's BUILT catalog list.
No unrelated fix or released baseline rewrite is authorized by these failures.
Workspace documentation tests passed afterward: six tests, no failures (exit 0,
doctests-final.log). `scripts/capped.sh just daemon-rules`
passed with offline Cargo and scratch homes: crate boundaries, additive schemas
including the keeping example, Ghostty pins, VT packaging and production-only
Clippy (daemon-rules-final.log). Artifact sweeping and release fetching were
not run; equivalent check components were invoked separately to preserve the
immutable package snapshots and use the cached relay binary.

## Failure triage at the completed run

The inspected baseline is HEAD `e824aa41db0d66a12b3dcb1061e4adfe6b541df2`.
This is source/history evidence, not a separately executed baseline checkout.

- CLI golden: committed change `7fdd51f` changed LostKept wording from
  "comes back as a shell" to "comes back", but the checked-in golden still
  contains the former. The sampler exercises LostKept; the test compares its
  output against that file. Formatter, sampler, relevant listing types, test
  and golden are unchanged in this worktree. This is a concrete baseline
  mismatch; the golden was not rewritten.
- M9e: HEAD's gate is Locked and HEAD's BUILT list omits M9e. Current failure
  names M9e alone, not the newly registered M10c/M10e. No gate changed for triage.
- Event ordering: `events/subscribe.rs::next` marks a batch delivered after it
  has been queued, while `connection/writing.rs::Scheduler` can interleave
  channel-zero events with another channel's Exited. `listed_first` observes
  that queued progress, not a wire-write barrier. These paths are unchanged;
  commit `232bfbb` introduced the scheduler. This explains a possible baseline
  ordering violation, but an isolated HEAD runtime reproduction was not run.
- Removal notification: `hang_up.rs::tell_why_hung_up` enqueues LetInNoMore last
  on channel zero, but the same unchanged per-channel scheduler can write it
  before older terminal output. The assertion checks the last received frame.
  This is a concrete ordering risk, not proof of this failure's exact interleaving.
- Redraw: a lagged forwarder can capture a redraw before the final resize/input
  and queue it while blocked, then need another catch-up. The two unchanged
  tests assume the first catch-up already reflects the final state. The new
  nonblocking ordinary PTY writer can affect scheduling, so neither failure is
  dismissed as pre-existing without controlled baseline evidence.

No failed test was repeated into passing or altered. Five daemon failures remain
unresolved regression/baseline questions; the broader quality gate is not green.
The completed run's scratch-home and stand-in-marker process scan found no
remaining owned processes. It signalled no processes and left other workers
and live setups untouched.

The coordinator now owns login-environment implementation, including spawn.rs
and holder request-starting roots. This completed suite predates that change;
its result cannot verify the forthcoming implementation. The independent
capture review is recorded in checked-launch-environment-review.md.

## Login-environment focused verification

The environment implementation is newer than the completed workspace suite.
The new `holder::spawn::login_environment::tests` fixtures compile through
warning-denied `clippy-driver` into worktree target directories. They select a
typed Rust login-shell stand-in; no real login profile or provider is invoked.
Source/folder/command races use a real PTY source and an explicit capture barrier.
Every owned source/target child is guarded with kill-and-wait cleanup on unwind.

`target/agent-handover/environment-tests-v5.log`: 16 tests, 15 passed and one
failed in 2.315s. The failing prepare-route test proves post-capture merge
reintroduces internal `YORI_ZSH_DIR`; the production owner accepted reusing the
existing stripping rule. Successful checks cover noisy/partial/oversized frames,
non-UTF-8 values, concurrency, hung/cancelled helper cleanup, inherited-pipe
descendants, source-preserving direct spawn and post-capture source exit,
folder replacement and executable replacement. The v3 fixture-lint and v4
unintended explicit-PATH fixture failures are also preserved.

Invocation, under a fresh short scratch trio and the capped runner:

```text
CARGO_BUILD_JOBS=1 NEXTEST_TEST_THREADS=4 CARGO_NET_OFFLINE=true
scripts/capped.sh cargo nextest run --workspace --lib --locked --offline -j1 --no-fail-fast -E 'package(yori-daemon) & test(holder::spawn::login_environment::tests)'
```

At this checkpoint S-181/S-182 were not rerun: the harness forced its
own shell at startup/restart. Merely overriding the runner's SHELL is insufficient
to avoid real login profiles. Fixture configuration must be coordinated first.

`environment-tests-v6.log`: 17/17 passed in 3.956s with only the known filtering
failure explicitly excluded. This includes the added entry-count bound and
dropped-request cancellation before target spawn. The filter adds
`& !test(prepare_restores_explicit_reserved_values_and_reviewed_pwd_after_profile_chdir)`
to the command above; it is not an all-green claim for the 18-test suite.
`environment-clippy-v2.log`: workspace/all-target Clippy with `-D warnings`,
locked/offline, capped `-j1`, passed in 12.22s. Focused rustfmt and diff whitespace
checks pass. The six edited test/review documents remain below 400 lines each.
A read-only process scan matched no readable process environment to the exact
fixture-owned scratch homes; no signals or changes to other processes were made.

After the production owner's exact reviewed filter fix, the first full focused
run passed 18/18 in 3.766s (`environment-tests-final.log`). This closes the v5
regression; v6's exclusion is not used in the final command. The independently
reviewed fix reapplies the existing direct-launch stripping rule after merging.
Safe affected library checks then passed 91/91 in 27.005s
(`environment-affected-final.log`), with `SHELL` explicitly bound to the compiled
typed stand-in and `FIXTURE_PROFILE=yes`; no real profile was sourced. Filter:
`test(agent_handover) | (package(yori-daemon) & (test(holder::program::source::tests) | test(holder::program::tests) | test(request::forking)))`.
The fixture's warning-denied compilation is recorded in
`environment-affected-fixture.log`. The harness shell-selection addition and
its scenario reruns are a subsequent verification phase, documented in
scenario-fixture-shell.md; frozen public archives remain unchanged.

### Safe harness/scenario completion

The reviewed per-machine shell setting now reaches initial/planned/crash startup,
CLI constructors, remote Exec and separate holders. Pure in-process holders
refuse it. `scenario-shell-build.log` records coherent binaries, 31.84s.
`scenario-shell-tests.log` preserves 2 passes and one fixture failure: protected
daemon `/proc/environ` cannot be read. Dumpability and permissions stay unchanged.
The replacement marker-only Rust shell runs in each world's first holder after
its restart mode, never in an adopted holder; no profiles or provider are read.
`scenario-shell-tests-v2.log` records 3/3 passing in 2.603s, including command
override precedence. The exact capture-payload marker regression passes in
`scenario-shell-marker.log`; ordinary exec/recovery cannot satisfy that marker.
`just scenario run S-181 S-182 --json` under scratch Yori homes, capped jobs and
the cached relay passes both: 1.793s and 6.148s (`environment-s181-s182.log`).
Those markers prove initial checked capture, not capture during holder adoption.
The public AddedStart field requires downstream exhaustive literals/patterns to
change; this coordinated unpublished harness change does not mutate frozen
archives or change the public client/proto API. Full-suite failures remain open.

Final workspace/all-target Clippy passes with warnings denied in 42.18s
(`environment-clippy-final.log`), locked/offline with one capped Cargo job.
Configured edition formatting is restored and its check passes
(`environment-fmt-final.log`); the initial formatting drift remains recorded.
The whole harness diff was reviewed, with file lengths in file-lengths-final.log.
The owned fixture executable and exact owned scenario-home holder scan found
no matches (`environment-owned-processes-final.log`); no process was signalled.
The coordinator's independent harness review accepts source/focused scenarios.
Later ordinary-writer test additions are a separate slice, not included here.
