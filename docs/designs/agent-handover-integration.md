# Checked handover integration checkpoint

The coordinator approved implementation and transferred protocol, client roots,
request dispatch and holder request dispatch to the handover worker. This
checkpoint specifies the shared seam for the fork worker; it is not another gate.

## Source and launch

`crate::request::agent_handover::HandoverSource` exposes:

```rust
pub(crate) async fn recheck(&self, daemon: &Daemon) -> anyhow::Result<()>;
pub(crate) fn checked(&self) -> &CheckedSource;
```

`start_terminal::source::StartSource::{Fork,Handover}` delegates those methods.
Final checked-start commitment takes `trust.changing` BEFORE the last blocking
source recheck. Check authority without holding `sessions`, then take `sessions`
and call `check_locked`. Release sessions before synchronous
`ask_spawn`, with no intervening await; retain the trust guard through enqueue.
This final authorization check is the commit point: later sharing/removal does
not revoke an already committed start. Holder OS checks still apply at spawn.
Do not call `ask_spawn` under sessions: its lost-spawn test hook reenters sessions.

The successful exact-source check under `sessions` linearizes the committed
start. Session removal need not take `trust.changing`: removal after this point
is ordered after the commitment, not an invalidation of an already committed
operation. Trust mutations are excluded until enqueue by `trust.changing`.
Do not justify this by absence of await. Lock order is trust guard, short
changing_keys access (released), identity access (released), then sessions.
The final-check test hook runs after releasing sessions and before enqueue,
while retaining the trust guard. Deterministic tests must cover a queued trust
revocation and session removal at this boundary, plus changes before commitment.

The fork worker supplied the shared native snapshot:

```rust
pub(crate) struct ProcessSnapshot {
    pub(crate) session: u32,
    pub(crate) session_started: u64,
    pub(crate) group: u32,
    pub(crate) started: u64,
    pub(crate) image: [u8; 32],
}
impl ProcessSnapshot {
    pub(crate) fn capture(session: u32) -> anyhow::Result<Self>;
    pub(crate) fn recheck(&self) -> anyhow::Result<()>;
    pub(crate) fn folder(&self) -> anyhow::Result<(String, CheckedFolder)>;
}
```

This is the exact equivalent of the earlier folder/directory/binding proposal,
not an outstanding API request. `folder()` returns the path and pinned descriptor
together; `CheckedFolder::identity()` returns device/inode. Handovers already
compute their canonical binding in `request/agent_handover/binding.rs` from the
snapshot fields, directory identity, exact IDs and transport context. Do not add
a second binding implementation to ProcessSnapshot. Its binding covers those facts,
not cached OSC, process name or agent status. Unknown observations fail. Source
may be a helper; destination is always a standalone non-helper private terminal.
`CheckedSource` owns authorization only; fork owns its helper exclusion.

Protocol input types now live in `yori_proto::agent_handover`: `SourceAddress`,
`Source`, `Command`, `Start`, `Target`, `Paste`, `Fingerprint`, `ReviewedBrief`,
`Ask`, `Reply`, `Refusal`. Fingerprints are exactly 32 bytes. The catalog parser
already rejects nonabsolute paths; `Command` therefore requires an absolute path.
Resolve the normal login environment outside the target PTY before strict direct
spawn; preserve interpreter/shebang PATH semantics without a fallback shell.

## Checked holder operations

The types are implemented at `crates/proto/src/holder/checked.rs`, publicly
available as `yori_proto::holder::checked`. Their exact integration points:

```rust
// ToHolder additions; handover worker owns protocol/schema/conversions.
SpawnChecked { spawn: checked::Spawn, checks: Box<checked::CheckedSpawn> },
CheckedPaste(checked::CheckedPaste),
CancelCheckedPaste { request: u64, caller: u64 },
// FromHolder addition; no ordinary Wrote credit for these bytes.
CheckedPasted { request: u64, result: checked::PasteResult },
```

`checked::Spawn` has id/name/command/argv/cwd/env/cols/rows, exactly the
ordinary Spawn fields except argv and cwd are mandatory, not Option.
`SourceProcessCheck` has the five ProcessSnapshot fields, image as Fingerprint.
`DirectoryIdentity` is device/inode. `InstalledCommandCheck` is device/inode/
length/modified:(i64,i64)/changed:(i64,i64)/mode:u32. Canonical encoding is
fixed-width big-endian scalar fields and length-prefixed byte fields, with a
fixed domain tag. Fingerprint is exactly 32 bytes; it is never authority.

`HandoverSource::holder_checks(&self) -> anyhow::Result<checked::CheckedSpawn>`
is implemented now. `StartSource::Handover` uses it when building SpawnChecked,
and must refuse holders without `checked-spawn`, with no ordinary Spawn fallback.
Fork must also use checked spawn for holder-time process, directory and exact
saved-chat revalidation. It carries no handover origin and creates no paste
state. Do not force handover-specific origin rules into generic authorization.

Concrete checks/paste payloads:

```rust
pub struct CheckedSpawn {
    pub source: SourceProcessCheck,
    pub directory: DirectoryIdentity,
    pub command: InstalledCommandCheck,
    pub handover: Option<HandoverOrigin>,
    pub fork_observation: Option<Fingerprint>,
}
pub struct HandoverOrigin {
    pub caller: u64,
    pub source: Fingerprint,
}
pub struct CheckedPaste {
    pub request: u64,
    pub terminal: u64,
    pub origin: HandoverOrigin,
    pub launch: Fingerprint,
    pub observed_output: u64,
    pub brief: ReviewedBrief,
}
```

The protocol worker adds `fork_observation` to the current type/schema. It is the
source launch token hash, never its private UUID. Fork sets it and leaves
handover absent; handover does the reverse. The holder re-reads the bound native
observation and compares its exact native argv, process and folder before spawn.
Parent IDs stay out of Debug/log output; checked Spawn diagnostics must redact
private argv just as public commands do.

Concrete shared production signatures:

```rust
impl StartSource {
    pub(crate) fn holder_checks(&self) -> anyhow::Result<checked::CheckedSpawn>;
}
spawn::Program.checks: Option<checked::CheckedSpawn>
StartProgram.checked_folder: Option<CheckedFolder>
```

StartSource delegates holder_checks to ForkSource/HandoverSource. No separate
StartProgram checks field is needed. Each request supplies checked_folder from
the same immutable source. Ordinary holder dispatch constructs Program with
checks None; checked dispatch supplies Some(checks). Held passes Program intact
to spawn::spawn. The fork worker owns enforcement there: source/process/native
observation, actual cwd identity, and descriptor-based child cwd with no fallback.
The pending link entry retains a clone of the daemon directory descriptor until
the holder reply even when the requester drops its waiter.

The handover worker moves executable metadata rules below request handling to
`holder::checked_command`, shared by request capture and holder enforcement:

```rust
pub(crate) fn capture(path: &Path) -> anyhow::Result<InstalledCommandCheck>;
pub(crate) fn recheck(path: &Path, expected: &InstalledCommandCheck) -> anyhow::Result<()>;
```

The holder layer never imports request-layer command logic. The fork worker
registers this module in holder/mod.rs when supplied. All checked starts require
direct absolute argv[0]/cwd; no ordinary Spawn or shell fallback.

Claimant means this daemon-holder connection, not just a stable daemon epoch;
it is captured from Holder::handle's conn argument, not a claimed wire field.
Each target owns one unused/consumed marker. Holder claimant replacement discards
it. A separate cancel message for `(request, caller)` must cancel an admitted
write on client EOF before request draining, even with a healthy holder link.
Prewrite refusals leave the marker unused; attempted writes consume it.

The holder writer must atomically reject queued or in-progress ordinary input,
serialize all ordinary admissions with checked admission, reject open ordinary
paste or incomplete delimiter prefixes even when pending bytes are zero, and
keep checked write receipts separate from ordinary input credit. Do not queue
behind blocked ordinary writes. Check launch/process/termios/cancellation before
each bounded nonblocking write continuation; never write cleanup framing to a
changed process. Incomplete closing delimiters mean incomplete, not success.
Observed screen mode plus ring offset does not cover bytes still buffered in the
PTY or output reader. This is not native agent readiness or future-reader proof.

## Generated diagnostics

Raw prost `PasteHandover` and holder `CheckedPaste` must use `skip_debug` during
generation, with explicit redacted Debug implementations supplied by proto.
The coordinator assigned the narrow schema-generator change to Carver; never
hand-edit generated Rust. Exact
malformed-wire and redaction tests accompany both boundaries.

## Ownership and outcome checkpoint

Carver owns proto (envelopes, payloads, conversions, schema/generator and redacted
Debug), client roots/handover methods, request roots/area dispatch,
request/agent_handover modules, holder/requests.rs, holder/held.rs and the complete
single-writer admission/paste path, holder/checked_command.rs, shared test roots
and scenario message families. Fork worker does not edit Held or introduce a
second input queue. Checked-write acknowledgement stays separate from ordinary
input credit. Narrow connection.rs ownership is approved for client EOF
cancellation before request draining. Coordinator owns the distinct client
fake-peer test module and its fake.rs registration, not production.

Fork worker retains start_terminal.rs and subtree, request/checked_source.rs,
request/forking.rs and tests, holder/mod.rs, holder/spawn.rs and tests,
holder/checked_folder.rs and tests, native process/kept-chat observations,
link.rs, link/programs.rs and tests, test_hooks/starts.rs, fork client methods
and tests, app fork code and recovery scenario. Carver may add the shallow
CheckedPasted reply routing in link/dispatch.rs, preserving start/pending handling.
Request shallow holder/mod.rs registrations from the fork worker. Only Carver
edits the shared schemas. Package export waits for both complete APIs and checks.

Kill and Forget must set the destination cancellation flag under the input
admission lock before signaling/removing it. A queued job is dropped before any
write; an in-flight job stops before its next continuation. Any attempted write
remains consumed/incomplete, even when the receipt can no longer be delivered.
Closing an attachment channel is only detach, not terminal cancellation. The UI
may cancel a draft before dispatch; it must not promise that hiding a pane or
dropping an awaiting future retracts an already dispatched paste. Explicit
post-dispatch cancellation only stops remaining writes, never erases input.

Launch returns `Reply::StartUncertain` for every error after holder dispatch;
it never interprets cleanup attempts as proof of no child. Wire outcome
is HandoverStartUncertain (client envelope 425), public error HandoverError::
StartUncertain. Pre-dispatch validation/persistence failures alone may be Refused.
Lost transport stays uncertain. All callers must avoid automatic retry.

`Daemon::start_checked(&self, place: Place, conn: &Conn, program: StartProgram)`
now returns `Result<Arc<Terminal>, start_terminal::checked::StartFailure>`.
StartFailure is Refused(anyhow::Error) or Uncertain. It wraps start_for and
retains a per-attempt dispatch marker, set synchronously at successful holder
enqueue. Both fork and handover should use it: final pre-enqueue validation
failures preserve their useful reasons; all later failures stay uncertain. A lost
holder acknowledgement, possibly started child or persistence-settling failure
must never become Refused. Failed cleanup is not evidence of zero effect.
Confirmed Created with delayed/absent listing remains confirmed awaiting exact-ID
discovery, not refusal and never an address-based replacement lookup.

This contract records integration ownership and required behavior, not a claim
that holder enforcement or the final combined tests already pass.

## Native image binding correction — independently approved

Keep ProcessSnapshot's fields and public methods unchanged. Its opaque image
fingerprint must additionally bind the observed executable file identity,
complete bounded literal argv, and the file identity of a script resolved by
the existing interpreter adapter. This is not an agent-name heuristic. The
native platform adapter obtains executable identity; Linux reads the process's
exe inode, while macOS must use native executable vnode facts or explicitly
refuse when unavailable rather than pretend a path stat identifies the image.
Argument reads must reject truncation, not hash a prefix. Two complete matching
observations, including session/foreground group/start identity, are required
before capture succeeds. Recheck applies the same rule; raw argv is ephemeral
and never appears in Debug, errors, listings or persistence.

Regression evidence must use a real local stand-in that execs the same
interpreter with a different literal script while retaining its PID. The old
snapshot must fail recheck even when comm and executable path remain unchanged.
Also cover executable/script replacement, truncated/missing arguments and a
mutation between the two reads. These checks cannot freeze a process after the
last observation, and must not be described as proof of future input readership.
The coordinator now owns the native snapshot/OS implementation; Carver
continues to consume capture/recheck and holder_check without a schema change.

Expected-command binding is a second required boundary: capturing whatever
process appears after spawn is not proof it is the selected command. Capture
an expected native launch before spawn from the selected literal argv, pinned
executable/script facts and the actual spawn PATH. Direct commands match native
executable identity plus argv. Script launches require a validated literal
shebang/interpreter chain; ambiguous interpreter wrappers fail closed, not a
shell-name or agent-name guess. Compare that expected launch with the coherent
post-spawn snapshot before installing an origin, then retain the stronger
snapshot for subsequent writes. Replacing the process before the first capture
must fail as well as replacement afterwards. Carver owns passing the expected
command through the holder launch. The approved native matching API captures
ExpectedLaunch before spawn, including interpreter identity, rather than
reconstructing an expected interpreter from post-spawn filesystem state.

## Active implementation checkpoint

The coordinator may assign a fresh worker
`crates/daemon-scenarios/scenarios/agent_handover.rs`, its subtree and narrow
`scenarios/mod.rs` registration. The handover backend worker has not edited
scenario files. The coordinator owns `client/src/v17/fake/agent_handover.rs`
and its fake.rs registration (twelve public API regressions).

Implemented: validated/redacted typed handover protocol and client API, generated
schemas, exact source observation and binding, shared checked-start launch,
source/command regression tests, one-shot holder admission/framing primitives.
Launch now calls `start_checked`: Refused only before dispatch; later errors are
StartUncertain. Shared `holder/checked_command.rs` now exists; request command
capture delegates to it. Holder root registration, ForkCreated/ForkUncertain
envelopes 426/427, conversions and regenerated schemas are integrated.

The twelve publishable packages, including protocol payloads, boxed holder
checks and public client signatures, are frozen for disposable package export.
The earlier final-dmIU export remains immutable. scenario-fixture-shell.md records
the renewed 04:10 UTC freeze including the new public harness struct field;
export fresh archives. Further public changes require explicit coordination.
Correction: client capability advertisement follows the registry automatically;
the previous claim that paste was not advertised was incorrect. Holder hello now
uses generated HOLDER_PROTOCOL, including checked-spawn and checked-pty-paste
(distinct from the client's checked-handover-paste). Ask::Paste now routes through
the checked writer, not Unsupported. This is implementation work still requiring
verification, not a further product gate. Backend worker retains these pieces:

- Held single input queue/admission state, nonblocking bounded checked writes,
  ordinary-write failure poisoning and separate ordinary/checked credit.
- Holder dispatch, origin installation at strict spawn, claimant/kill/Forget
  cancellation and CheckedPasted control-lane scheduling.
- Link checked-paste reservation/receipt routing and ordinary-input exclusion.
  Narrow root/dispatch additions must preserve Lorentz's pending-start changes.
- Exact source/target current-authority checks with trust-before-sessions lock
  order; consistent observed bracketed mode/output offset; no readiness claims.
- Connection-owned cancellation registered before dispatch; EOF cancels before
  request draining, including already queued requests. No pane-close promise
  of retracting dispatched bytes; terminal removal cancels remaining writes.
- Client full receipt must equal reviewed UTF-8 byte count; mismatches are
  uncertain, never zero-effect refusal (coordinator added regression).

Shared integration is implemented: updated Held spawn signature, holder modules,
CheckedPasted scheduling and routing, explicit major-one-only exhaustive fixture
classifications, EOF cancellation before draining and current-driver admission.
The single writer uses one shared PasteScan framing rule with daemon admission;
both opening and closing partial prefixes refuse even when pending bytes are zero.
Output offset equality applies only at admission; continuation checks process,
directory, termios and cancellation, allowing normal draft echo/repaint.

Verification uses short scratch YORI_HOME/YORI_APP_HOME/YORI_CONFIG_HOME,
NEXTEST_TEST_THREADS=4, CARGO_BUILD_JOBS=1 and scripts/capped.sh throughout.
The signal-9 compiler failure remains recorded in target/agent-handover/focused.log;
subsequent single-job builds succeeded. Schema generation and check passed.
The final-focused-v2.log run passed all 340 selected tests: all protocol tests,
client handover, daemon handover/link/framing/native/display tests and the schema
redacted-Debug generator regression. Its native result predates the final
absolute-script-boundary correction; native-final.log records that rerun.
No installed-agent interoperability or native Mac verification is claimed.
Successful PTY tests use local stand-ins, never credential-bearing providers.
Fixtures stop their own children; scenario evidence is recorded below.

Preview work remains paused and outside all of these ownership assignments.

Native seam is integrated: `ExpectedLaunch::capture(argv: &[String], command:
&InstalledCommandCheck) -> anyhow::Result<Self>` runs before spawn; Intended
retains it. `ProcessSnapshot::verify_launch(&self, expected: &ExpectedLaunch)
-> anyhow::Result<()>` runs before origin installation. Capture failure permits
the checked launch but leaves no paste origin. Linux checks complete argv, actual
loaded executable identity and supported absolute interpreter/script facts.
Checked scripts require an absolute identified path. Unknown short options,
unresolved scripts, module/inline/stdin forms and env/shell wrappers are refused;
there is no path or subcommand guessing. Mac native loaded-vnode facts are
unavailable: checked observations fail closed. Normal login PATH
preservation is now coordinator-owned, including spawn.rs and request-starting
roots (checked-launch-environment-review.md); no new owner decision is needed. Native
tests and local real-PTY replacement/framing/cancellation tests passed in the
combined run. The final absolute-script correction passed all ten native tests
and thirteen existing display/parser tests (native-final.log, 23/23). The native
independent reviewer accepted that correction without further findings.

Quality checkpoint: `SpawnChecked.checks` is boxed to avoid inflating every holder
queue message (clippy large_enum_variant). This is Rust holder representation
only, not a wire or public handover-client payload change. The shared constructor,
codec and holder dispatch now agree on that representation. Post-boxing binaries
including the final native correction built successfully (scenario-bins-final.log);
S-181/S-182 workers received the explicit final-binary handoff. The replacement fixture waits for its
replacement's echoed acknowledgement; a libtest-worker exec does not prove
unchanged kernel birth ticks. The standalone scenario supplies that separate
proof. Earlier evidence remains in scenario-bins.log, focused-capped-j1-v3.log,
proto-all-v2.log and link-all.log under target/agent-handover. Clippy's enum-size
finding was fixed; clippy-v2.log records the remaining shared CheckedSource
needless borrow. Kill and Forget now revoke queued/in-flight checked writes
synchronously during dispatch, before scheduling termination or removing Held;
the real-writer cancellation regression passes in the 340-test run.
Final formatting passes after coordinator-approved import ordering in native
launch.rs and proto client_msg.rs. This source-only formatting drift from the
immutable package snapshot changes no type, wire or API; archives stay untouched.
The coordinated CheckedSource needless borrow is fixed. Offline dependency-policy
checks pass with existing duplicate-version warnings; workspace/all-target Clippy
passes with -D warnings (clippy-final.log). Static test prerequisites passed in
5m15s, capped at one build job. Full workspace tests completed in 1,517.544s:
3,784 passed, seven failed, 53 skipped; all six documentation tests passed.
agent-handover-tests.md preserves the failures and source/history triage:
golden/M9e baseline mismatches, five daemon ordering/redraw failures still
unresolved. This run predates the coordinator's login-environment implementation.
Daemon-rule checks also pass (daemon-rules-final.log), including production-only
Clippy, pins, package verification and both schema checks.
Coordinator-observed S-181 passed in 1.867s
(target/s181-logs/scenario-typed-history.log); S-182 passed in 6.253s
(target/fork-s182-frozen.log). These local stand-ins do not close the Mac,
installed-provider or owner-demo acceptance gaps.
A /proc scan after the full run found no owned scratch-home or handover-stand-in
processes; no other workers' or live processes were changed. Quality is not green.
New login-environment source review found one post-merge internal-variable leak;
16 safe synthetic-shell/real-PTY tests produced 15 passes and its regression
failure (environment-tests-v5.log). The production owner accepted the existing
filter-rule reuse. Full-suite evidence above predates this implementation. See
checked-launch-environment-review.md and agent-handover-tests.md for details.
After the reviewed filter fix, the first final run passes 18/18, followed by
91/91 safe affected library checks. The reviewed explicit fixture-shell harness
passes 3/3 tests; fresh S-181/S-182 pass in 1.793s/6.148s with production capture.
See scenario-fixture-shell.md for failure preservation and exact evidence.
Its public AddedStart field requires downstream source coordination; frozen
archives remain immutable, and public client/proto contracts are unchanged.
Final environment/harness all-target Clippy and formatting pass; the exact
owned-fixture/home process scan is empty. Logs and independent review provenance
are in scenario-fixture-shell.md; the seven full-suite failures remain open.
