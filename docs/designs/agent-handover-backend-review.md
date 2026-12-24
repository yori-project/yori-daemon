# Checked handover backend review

Status: **Linux corrections verified; broader acceptance incomplete**, 2026-12-20.
Coordinator review against [M10e](../gates/M10e.md),
[the design](agent-handover.md) and [the test plan](agent-handover-tests.md).
This is not owner acceptance or installed-agent interoperability evidence.

## Current disposition

The required corrections below are historical findings, now implemented and
covered by focused regressions. Linux local-stand-in S-181 and S-182 pass;
the final native/display selection passes 23 tests. Workspace Clippy, formatting,
schema and dependency-policy checks pass with the documented duplicate warnings.
The broader workspace run completed with 3,784 passed, seven failed and 53
skipped; six documentation tests passed. Two failures have concrete baseline
source mismatches; five daemon ordering/redraw failures remain unresolved
baseline-versus-regression questions. No clean full test-suite result is claimed.
The test plan owns their evidence, without retrying or rewriting failures away.

Acceptance remains open for native macOS observations, real login-shell
interoperability, unsupported interpreter launch chains, installed-provider behavior,
the handover app's native IME review and the owner demo. These gaps are not
resolved by passing stand-ins or by failing closed on unsupported platforms.
The chronological evidence below preserves earlier failures and corrections.

The subsequent [login-environment correction](checked-launch-environment.md)
passed independent design review and is implemented. The completed full
suite predates it. Its initial workspace library check passes. Independent
source review found that the final merge could reintroduce internal shell
handoff variables; the prepare-route regression reproduced that leak before
the existing direct-launch filter was reapplied. All 18 focused capture tests
now pass (`target/agent-handover/environment-tests-final.log`), including live
source/folder/executable races and cancellation. Another 91 affected backend
checks pass with an explicit typed login-shell stand-in
(`target/agent-handover/environment-affected-final.log`). Rebuilt S-181 and
S-182 now pass in 1.793s and 6.148s respectively, using the independently
reviewed per-machine shell fixture (`environment-s181-s182.log`). The exact
capture marker distinguishes checked environment capture from other login
adapter calls. Three harness selection/restart tests and its marker regression
also pass; [the independent review](scenario-fixture-shell-review.md) records
the initial protected-process inspection failure and its safe correction.
These are native local stand-ins, not installed-provider or macOS evidence.
The harness change does not alter the immutable packaged snapshot; downstream
Rust source compatibility and fresh package verification remain separate.

The subsequent real-PTY writer-helper regression and four existing writer
tests pass on their first run (5/5). Warning-denied workspace/all-target Clippy
passes in 20.86s. Two import-order differences were corrected; final formatting
passes in `ordinary-writer-a-fmt-final-v2.log` and the public-package freeze
inventory still matches. The preceding formatter invocation failed only because
Cargo was absent from that command's PATH; its log is preserved. This helper
coverage does not establish ordinary queue/Wrote or shared-reader-loop behavior,
nor resolve the seven broader-suite failures.

## Original required corrections

1. The checked process observation currently fingerprints executable path and
   command name only (`crates/daemon/src/holder/program.rs`, `Image`). Two
   different scripts running through the same interpreter can therefore have
   the same observation after a same-PID exec. Checked delivery must bind the
   intended process image and literal command, including the interpreter case,
   without exposing arguments in diagnostics. Unknown or incomplete native
   observations refuse. The native-process owner is correcting this shared seam;
   demonstrate the same-interpreter replacement regression before advertising
   paste support. This still cannot guarantee the identity of a future reader
   after the last OS observation, as the approved design explicitly explains.
2. The public client's complete paste response currently accepts a byte count
   different from the reviewed brief (`crates/client/src/agent_handover.rs`).
   A contradictory complete receipt is uncertain, not success or a zero-effect
   refusal. Compare it to the exact reviewed UTF-8 byte length. The regression
   `v17::fake::agent_handover::a_complete_receipt_must_cover_the_entire_reviewed_brief`
   covers zero, short and oversized complete counts without retry.
3. Initial target binding captures whichever process happens to be present after
   spawn (`crates/daemon/src/holder/agent_handover.rs`, `bind_handover`). If the
   selected launcher already execed a different program, that replacement must
   not become the trusted intended agent. Retain expected installed command
   identity and literal arguments through launch; compare the actual process
   before installing origin, with explicit interpreter/shebang semantics or a
   definite refusal when identity cannot be established. Test replacement both
   before initial binding and after binding. Process-name allow/deny lists are
   not an equivalent check.

The coordinator independently accepts the native image/expected-command
correction recorded in the integration contract. Scope the stronger observations
to checked launch/paste rather than every display-name probe. Reject truncated
arguments, require coherent native executable identity and validate literal
interpreter/shebang semantics without agent-specific guesses. Unknown wrappers
or unavailable OS facts refuse explicitly. In particular, failing closed on
unavailable macOS facts is not evidence of working macOS interoperability;
platform support and execution remain outstanding until demonstrated.

## Integration requirements, not additional defect findings

At this checkpoint paste deliberately refuses Unsupported. Admission/framing
primitives are present, but the complete single writer, live binding, source and
target authority checks, cancellation and receipt routing are being connected.
The capability must stay absent until those checks are actually reached. The
registry currently feeds client advertisement directly, while the holder hello
still lists no checked-spawn capability. The implementation owner was asked to
complete these advertisement paths coherently with enforcement; the earlier
checkpoint's statement that paste was not advertised was not yet true in code.

- Cancel on client EOF before draining already queued requests. Cancellation
  must reach admitted/in-flight writes without requiring a holder-link failure.
- Admission covers both queued and in-progress ordinary input. Never place a
  confidential checked write behind a blocked ordinary writer. Keep ordinary
  credit separate from checked receipts, and never silently lose ordinary keys.
- An ordinary write failure poisons framing knowledge: accepted delimiters do
  not prove that their bytes reached the PTY. Refuse checked paste after such a
  failure even when the ordinary pending count reaches zero.
- Kill, Forget and claimant replacement revoke under admission synchronization
  before signaling/removing the target. Attempted writes consume the one-shot
  slot, including partial closing delimiters and lost acknowledgements.
- Check cancellation, current process and termios before every bounded write
  continuation. Do not write cleanup delimiters to a changed process.
- Apply the observed output-offset check at initial admission, not after each
  slice: ordinary prompt repaint caused by the pasted text must not truncate
  an otherwise valid transaction. Exercise repaint between slices explicitly.
- A coherent screen mode and applied output offset check is consistency only;
  it excludes neither uninserted reader bytes nor output still in the PTY.
  It must never be presented as native prompt readiness.
- Use the shared checked-start dispatch marker. Before enqueue, refusals retain
  a useful reason; after enqueue, lost results remain uncertain without retry.

## Client regression evidence

The coordinator added twelve public-API fake-peer tests in
`crates/client/src/v17/fake/agent_handover.rs`, registered in `fake.rs`:
exact destination IDs before listing, missing launch/paste capabilities, legacy
peers, original-link invalidation, refusal versus uncertain launch, explicit
UTF-8 paste without Enter, complete-count validation, incomplete receipts and
lost-paste no replay after reconnection. These are synthetic peer tests, not
native-agent or end-to-end holder evidence. Additional cases cover address/zero
ID rejection before sending and a lost launch reply without replay.

Initial workspace-filtered nextest compilation failed before executing them:
the protocol's exhaustive fixture classifications lacked handover cases.
A subsequent workspace-lib attempt failed because the newly declared fork
response schemas had not yet been regenerated. Logs are
`target/handover-client-regressions.log` and `target/handover-client-unit.log`.
Both failures were relayed to the protocol owner; neither is a passing result.
All commands used isolated Yori homes and four nextest workers. No live service,
provider agent, credential, installation or Preview work was involved.

After integration corrections, the workspace-lib build produced the current
client test binary but failed elsewhere: a handover daemon fixture returned a
borrowed value from its trust-change closure, and new scenario imports were
still being integrated. The coordinator executed that freshly built binary's
twelve named handover tests through `scripts/capped.sh` with isolated homes and
four test threads. All twelve passed (416 unrelated tests filtered out),
including contradictory complete-count refusal. Evidence:
`target/handover-client-executed.log`. This is focused client evidence, not a
passing workspace build, writer test or end-to-end scenario.

Final review requires the actual writer and cancellation wiring, the focused
regressions, S-181, disposable packaged app integration and workspace quality
checks. Historical leaf-test passes do not establish those results.

## Native binding implementation checkpoint

The coordinator implemented the native snapshot correction after taking that
slice from the fork worker. Linux now binds the loaded executable inode through
the process filesystem, complete bounded arguments and supported interpreter
script identity. Two matching observations are required. Six new focused tests
cover truncation, literal argument boundaries, script replacement, native
executable path replacement, expected-launch refusal and ambiguous interpreter
forms. Execution is pending.
The existing real same-PID interpreter replacement regression remains required.

ExpectedLaunch is captured before spawn, with executable facts and literal
arguments. A single absolute, supported-interpreter shebang can be expanded;
environment-dispatched wrappers, relative interpreter scripts and unknown
wrappers receive no checked-paste origin. This is an explicit compatibility
limit, not a fallback to unverified paste. Resolving additional wrappers needs
the actual launch environment and pinned interpreter chain, not a process-name
guess. The ordinary new terminal remains available.

Independent review found that the display parser's unresolved-script result
could omit script identity. The checked adapter now refuses any recognized
interpreter whose script cannot be identified, including scan-budget exhaustion,
unknown options, inline/module/stdin and interactive forms. Routine display
parsing is unchanged. The new regression covers those conservative refusals.

The macOS adapter currently refuses checked snapshots because this implementation
does not yet obtain native loaded-executable vnode identity. A path stat is not
substituted. This blocks checked handover and native fork there and is an unmet
implementation/verification item, not completed Mac support. Native mapping APIs
are under review; no Mac worker has been resumed. A fresh independent reviewer
is checking this coordinator-authored slice before acceptance.

The first execution of six native leaf tests passed five and exposed a fixture
startup issue: this host's cat executable checks its invocation name, while the
test copied it under another name. The fixture now keeps its basename and waits
for an echoed readiness marker before replacing the pathname. The initial
failure is retained in `target/handover-native-executed.log`; a rebuilt execution
is pending. This was not counted as a production pass or silently rerun.

The combined handover test run compiled successfully and passed all six link
reservation/framing/cancellation regressions. Its overall daemon result was
29 passed, one failed: a same-PID replacement fixture sampled an exec transition
before the replacement was stable. The backend owner is correcting that
synchronization. Evidence: `target/agent-handover/focused-capped-j1-v2.log`.
Earlier compile failures and a signal-9 compiler termination remain in their
separate logs; the later build used one Cargo job inside the existing cap.

After the fixture corrections, the focused workspace handover run passes:
twelve client tests, thirty daemon tests and nine protocol tests, including all
six link tests and real PTY writer/replacement/cancellation coverage. The nested
stand-in invocation is fixture execution, not an additional independent test.
Evidence: `target/agent-handover/focused-capped-j1-v3.log`.
The coordinator separately ran all six native leaf tests from that freshly
built daemon test binary: six passed, in `target/handover-native-executed-v2.log`.
The actual scenario binaries now build; S-181/S-182 and broad quality checks
remain separate required results. These are Linux local stand-ins, not real
provider agents or native Mac verification.

A follow-up parser audit found a second ambiguity: display parsing treats an
unknown short option as taking no value. The interpreter adapter now exposes a
checked entry point using the same parser and existing option rules; unknown
short options refuse there while display behavior stays unchanged. The checked
path also conservatively refuses no-value short flags not classified by those
rules. A seventh native test covers known option-value skipping and unchanged
display parsing. The prior six-test pass predates this correction; final
combined execution and independent review must include it.

The independent reviewer accepted the strict checked-parser correction and
added two boundary regressions using real files as option values. The native
module now has nine tests. The review accepts the source correction, not final
runtime closure; see [native image review](native-image-review.md). Display
parsing stays unchanged and is included in the required final regression run.

A final boundary audit requires the resolved checked script argument to be an
absolute path. A display parser's bare word can be an interpreter subcommand,
not a script, even when a same-named file exists. This generic restriction avoids
inventing a list of vendor subcommands; relative and bare script launches now
refuse checked capture. Existing absolute entry points and literal supported
shebangs remain eligible. A tenth regression covers ambiguous words and the
explicit absolute-path form. Final review/execution must include this change.

The final absolute-path correction is independently accepted by source review.
Its rebuilt native/display selection passes all 23 tests: ten checked-native
tests and thirteen existing display-probe tests. Evidence:
`target/agent-handover/native-final.log`. This closes the leaf execution gap,
not the separate Mac/provider interoperability or end-to-end stage gates.

The coordinator observed both final standalone scenario results: S-181 passes
in 1.867 seconds (`target/s181-logs/scenario-typed-history.log`), and S-182 passes
in 6.253 seconds (`target/fork-s182-frozen.log`). S-181's earlier failures are
preserved: its owner transport did not match the local public client's source
authority, then its history helper assumed a protocol actor after switching to
a CLI actor. The scenario worker corrected fixture transport and used typed
client history; production authority checks were not relaxed.
Final workspace Clippy completes successfully in
`target/agent-handover/clippy-final.log`; cargo-deny reports advisories, bans,
licenses and sources all OK in `target/agent-handover/deny-final.log`.
Full workspace tests, current packaged desktop smoke and owner review remain
separate acceptance evidence, not implied by these passes.
