# Ordinary PTY writer: full-suite failure review

Status: **Source investigation complete; runtime attribution unresolved**.
Independent bounded review, 2026-12-20. No production/test edits, builds,
test executions, retries, provider runs or service operations. Preview excluded.
Carver retains ownership of the harness and coordinated Cargo execution.

## Evidence and limits

Read [the verification record](agent-handover-tests.md) and the preserved
`target/agent-handover/workspace-final.log`. The log's summary at line 3928
records 3,791 run, 3,784 passed, seven failed and 53 skipped. Five daemon
failures are assessed here; the two already-documented CLI golden/M9e catalog
mismatches are not changed or independently re-investigated.

HEAD is `e824aa41db0d66a12b3dcb1061e4adfe6b541df2`. Direct Git blob comparisons
confirmed current files equal HEAD for `forward.rs`, `catch_up.rs`,
`connection/writing.rs`, `events/subscribe.rs`, `hang_up.rs` under
`crates/daemon/src/`, and `sharing.rs`, `events.rs`, `identity.rs` under
`crates/daemon/tests/`. The scheduler's latest commit is `232bfbb`.
This establishes unchanged source, not an executed baseline pass or failure.
The new ordinary writer can change scheduling even when these files do not
change. The full-suite log has assertions, not the causal interleaving trace.

## Priority: two redraw failures

### P2 investigation — first catch-up is not synchronized with final state

Observed:
- `crates/daemon/tests/sharing.rs:822`: the presence after the first redraw
  says 80x24, expected 100x30 (log line 4020).
- `crates/daemon/tests/sharing.rs:785`: two redraws, expected one
  (log line 4041). This test had already passed its final screen-content check.

The tests generate 4,000 presence transitions before the final resize/input
(`sharing.rs:767`, `:808`). Presence does not debit screen/output credit
(`crates/daemon/src/forward.rs:155`, `credit.rs:31`). The terminal broadcast
holds 1,024 events (`terminal/create.rs:25`). Therefore a blocked subscriber can
overflow the broadcast while its byte credit is whole. Whole credit does not
mean its queued presence messages have reached the transport.

On that exact path, `forward.rs:117` calls `catch_up` immediately when credit
is whole. `catch_up.rs:87` snapshots the screen, presence and new receiver
**before** awaiting any outbound queue space at `:105`. The new receiver can
itself accumulate more than a ring of events while those sends wait. After
delivery, another catch-up is then legitimate under this implementation.

The owner's `until_shows` at `sharing.rs:773`/`:814` establishes the fast
client's final output, not that the slow forwarder has yet to snapshot. Thus
an earlier coherent 80x24 snapshot followed by another catch-up is a concrete
permitted schedule explaining both assertions. `terminal/watching.rs:137`
takes screen, size/presence and receiver under one lock: this inspection found
no evidence that a single resync mixes two sizes. The failed presence is not,
by itself, evidence of a broken PTY resize or corrupted redraw.

**Assessment:** there is a specific missing synchronization assumption in these
tests. Their first-catch-up/latest-final-state and exactly-one-redraw assertions
are stronger than the current sampling boundary guarantees. This is not yet a
classification of either observed failure as baseline-only or harmless. Do not
erase the failures by relaxing assertions or adding sleeps without proving the
schedule and confirming the intended contract.

### Deterministic validation design, for Carver

1. Add a targeted test barrier just after the first lag catch-up obtains its
   Resync and before it sends Screen. Keep it per-test/per-subscriber; do not
   hold the terminal state mutex while paused.
2. Force bounded broadcast lag using presence transitions, with no ordinary
   Input yet. Wait for the barrier. Record snapshot size/revision, whole-credit
   state and receiver position. This isolates the whole-credit path from PTY
   write timing.
3. While paused, resize to 100x30 and obtain the fast client's actual echoed
   marker. For the multiple-redraw case, emit another bounded ring-overflow of
   transitions. Release the barrier and read the slow client to convergence.
4. Assert that each Screen is paired with its sampled Presence, later output
   follows the captured receiver boundary, and eventual size/text/driver are
   correct. Preserve the first old-sized snapshot as evidence, not an error
   silently discarded by a retry.
5. Separately test the strict latest-state promise by holding the slow consumer
   **before** resync, completing the resize/output, then permitting one capture
   with no subsequent mutation. Exactly one final-state redraw is meaningful
   under that schedule.

The existing `pause_when_behind` is insufficient for step 1:
`forward.rs:120` invokes it only when credit is not whole; the failing
whole-credit branch at `:124` bypasses it. It can instead support a separate
credit-exhaustion test with explicit no-grant accounting, as already modeled in
`sharing.rs:1364`, but that does not cover presence-only overflow.

## Two Exited-before-listing failures

Both fail while the subscriber's latest listing still says Running:
`crates/daemon/tests/events.rs:556` and `:602`; log lines 3963 and 3982.
The resume test passed the preceding assertion that Resumed arrived first.

**P2 ordering-contract gap, proven by source schedule:**
`events/subscribe.rs:135` advances delivered after the prior batch was handed
to the outbound queue. `catch_up.rs:137` awaits enqueue, not a socket write.
`events/subscribe.rs:200` / `forward.rs:45` use that delivered progress to
release terminal Exited. `connection/writing.rs:130` round-robins channels,
preserving FIFO only within each channel. That is not a cross-channel causal
barrier for the listing event.

A minimal deterministic scheduler test needs only three frames: queue an older
event and terminal-exited event on channel zero, then Exited on channel one.
The current scheduler pops older event, channel-one Exited, then the terminal
event. No PTY input, nonblocking write or timing loop is necessary for this
ordering counterexample. In a connection-level test, pause the writer, queue
those frames after the subscription progress advances, then release it; include
a resume-generation case to ensure an old delivery mark cannot satisfy a new
subscription's causal dependency.

The implementation-level remedy needs a writer-acknowledged dependency or
equivalent causal barrier, not changing the PTY writer or sleeping before
Exited. Existing FLUSH machinery is a building block to assess, not a reviewed
drop-in fix for subscriber generations and cancellation. The unchanged
scheduler tests cover per-channel fairness and FLUSH, not these dependencies
(`connection/writing/tests.rs:5`, `:42`).

These event tests generate resize traffic and Kill, not an ordinary input
backlog (`events.rs:542`, `:579`). New PTY setup/read scheduling remains a
possible trigger, but ordinary input retry timing is unnecessary to the source
counterexample. Baseline runtime reproduction remains unperformed.

## Removal notification is not guaranteed to be last

`crates/daemon/tests/identity.rs:1295` saw Output as the final received message
(log line 4001). It does not record whether LetInNoMore appeared earlier.

**P2 ordering-contract gap, proven by source schedule:**
`hang_up.rs:39` enqueues LetInNoMore on channel zero after stopping other
producers; it does not flush or install a terminal ordering fence.
The same scheduler can overtake already-queued output. For example, queue two
small Output frames on channel one, then LetInNoMore on channel zero: pop order
is Output, LetInNoMore, Output. A bulk output frame can be overtaken immediately.
Queueing the reason last does not make it last on the wire.

First add that tiny scheduler regression. Then use a gated in-memory writer
and the existing cutoff pause to assert the entire final frame sequence and
exactly one terminal reason, not only its last frame. Record whether the reason
was queued, written, followed by other traffic, or never written before the
bounded flush timeout. `connection.rs:376` can abort a stalled writer, and
`hang_up.rs:40` can time out queueing the reason; the preserved assertion alone
does not distinguish these cases. Do not infer a particular timeout from the
test's elapsed time.

## What the new ordinary writer actually changes

Compared with HEAD's dedicated blocking `write_all` loop in `holder/held.rs`,
all ordinary input now uses `holder/agent_handover/writer.rs`:

- `:16` sets O_NONBLOCK. `holder/held.rs:98` duplicates the same master with
  F_DUPFD_CLOEXEC (`:233`), so file-status flags also affect the reader's copy.
  The companion `holder/output.rs:213`/`:264` now retries WouldBlock instead of
  treating it as EOF. This shared-reader change matters to an A/B comparison.
- `writer.rs:46` retries partial writes and EAGAIN through poll; `:114` polls
  in 20ms slices. It also checks reaped state before each continuation. These
  change scheduling and exit behavior relative to blocking write_all.
- Ordinary jobs remain FIFO and completion increments `written` only after all
  bytes are written (`writer.rs:25`). Admission/framing bookkeeping adds a
  mutex/copy on enqueue and a mutex on completion. No direct ordinary-byte
  reordering was found in the inspected loop.
- The 1,024-byte slice and two-second deadline apply to **checked** paste,
  not ordinary writes. Blaming an ordinary-write 1KiB chunk limit or that
  deadline would be incorrect. Ordinary write failure exits the writer without
  a successful full-byte acknowledgment, as a failed write_all did before.

The redraw failures occur after the fast client observed the echoed marker,
so complete absence of ordinary input is not their symptom. New scheduling can
expose an early catch-up, but does not explain away the missing test barrier.
The removal fixture sends substantial ordinary input and is more sensitive to
output batching; this can change the scheduler's queue mix without creating the
underlying cross-channel ordering gap.

## Safe validation proposal and disposition

No retries or competing Cargo jobs were started. Carver should schedule:

1. Pure scheduler tests for causal Exited ordering and terminal cutoff ordering.
   These require no processes and can fail deterministically on current source.
2. The two gated redraw schedules above, with explicit bounded transitions and
   marker acknowledgments, no sleeps and no repeat-until-pass loops.
3. If ordinary-writer attribution is still needed, a coordinator-owned test
   fixture comparison of blocking versus current nonblocking ordinary writes
   on fresh owned PTYs, with identical controlled barriers/input. Include the
   shared reader descriptor flags, partial writes, EAGAIN, byte order and Wrote
   completion. Do not toggle live services, roll back the active worktree or
   weaken checked-paste protection for an experiment.

Use isolated YORI_HOME/YORI_APP_HOME/YORI_CONFIG_HOME, capped offline workspace
selection, existing caches and no package-only rebuilds. Preserve each failing
run and its exact source identity; do not claim baseline status from an old
binary or one later pass. No new worktree/install/network access is required
for the proposed tests. Any baseline harness extraction must be separately
coordinated inside this worktree's disposable target area, never a source reset.

**Bottom line:** all five daemon failures remain unresolved full-suite evidence.
There are actionable deterministic tests for the unchanged ordering gaps behind
the two Exited cases and cutoff-last, and a specific synchronization flaw to
investigate first in the two redraw fixtures. No evidence here establishes that
the new ordinary writer introduced these ordering algorithms, that it is
regression-free, or that the final quality gate is green.

## Follow-up: changed-path regression coverage design

Status: **Design for review; ownership confirmation and execution approval
pending**. The subsequent instruction limits work to the changed ordinary
writer/shared reader. The ordering tests, redraw barriers, contract changes and
baseline comparison proposed above are not authorized follow-up work. No
production barriers, test edits or Cargo commands have been made for this
follow-up. This section records coverage gaps, not newly reproduced defects.

### Existing evidence

Paths below are relative to `crates/daemon/`:

- `src/holder/agent_handover/writer/tests.rs:5`: checked-paste closure tests
  cover cancellation, framing and injected write errors. They do not exercise
  ordinary jobs or kernel partial writes/EAGAIN.
- `src/holder/agent_handover/pty_tests.rs:179`: a real PTY checks checked UTF-8
  paste, then one eight-byte ordinary job and its cumulative `written` count.
  This is useful separation-of-credit evidence, not pressured ordinary FIFO.
- `src/holder/agent_handover/pty_tests.rs:229`: a blocked ordinary job refuses
  checked admission. It never resumes ordinary input, checks its exact bytes,
  or proves when its writer thread exits.
- `src/holder/agent_handover/admission/tests.rs:21` and `:79`: admission
  bookkeeping and poisoning are exercised directly, without a writer or PTY.
- `tests/holder.rs:237`: three short inputs reach a real holder; total Wrote
  equals total input after exit. This covers eventual ordinary wire credit,
  not absence of partial-job credit while backpressured.
- `tests/holder.rs:352`, `:541`, `:557`: output flow control, child-held PTYs
  and last output before exit already have integration coverage. They do not
  force EAGAIN on the shared reader or blocked ordinary-writer shutdown.
- `src/holder/agent_handover/pty_tests/races.rs:124`: deliberate output-ring
  backpressure tests a checked-paste observation boundary, not reader EAGAIN.

No direct regression for `src/holder/output.rs:264` was found in the inspected
holder tests. The descriptors share status flags (`held.rs:98`): writer
O_NONBLOCK is also reader O_NONBLOCK. An idle nonblocking reader usually waits
in poll and never calls read on an empty queue; an idle-then-output test alone
does not prove the WouldBlock branch ran.

### Proposed minimum tests and falsifiable assertions

**A. Real PTY write-piece backpressure and continuation.** In the proposed
`src/holder/agent_handover/writer/ordinary_tests.rs`, open an owned raw PTY,
duplicate its master, and call production `nonblocking` and `write_piece`.
Assert F_GETFL sees O_NONBLOCK on both duplicates. Keep the slave open but
undrained; use bounded, distinct byte patterns and record each returned count.
Require an actual short positive write and a zero continuation on a nonempty
slice before draining; zero maps to retry, not successful completion. Establish
WouldBlock with a direct nonblocking write on the same owned, undrained PTY,
checking its real error kind. A returned zero alone could also mean EINTR.
Do not assume a hard-coded PTY capacity or equate a large payload with EAGAIN.
Fail with captured counts if the bounded fixture cannot establish the required
state, rather than skip or repeat the test into passing.

Drain and resume using the real production helper; compare the full stream
against exactly the prefixes accepted, including any saturation probe bytes.
Use poll/channel events and bounded buffers, not sleeps. This test covers the
actual syscall/poll helper and shared flags, not the ordinary queue or reader
loop. It would catch treating EAGAIN as failure, mishandling short counts or
losing bytes on continuation; B covers queue/accounting integration.

**B. Ordinary FIFO and complete-only credit through the actual holder.** Use
`Held::spawn`, `Held::ordinary_input` and `output::pump`; do not replace `run`
with a test algorithm. A local Rust stand-in sets raw mode, acknowledges READY,
and reads only on explicit commands over a separate owned control channel.
Control messages must not travel through the deliberately blocked PTY input.
Queue two distinguishable multi-chunk jobs followed by a small marker. Permit
bounded reads in stages and compare all received bytes to their concatenation,
with no extra bytes, duplication, omission or interleaving.

Collect actual `FromHolder::Wrote` from the production pump, not just the
atomic counter. Every cumulative credit must be a completed-job boundary;
coalescing several jobs into one Wrote is legal. The final credit must equal
the exact concatenated length. At a demonstrated incomplete-job checkpoint,
credit must still equal the preceding completed-job total. Receipt by the
slave is not that checkpoint: the kernel can already hold the remaining bytes.
The fixture must establish remaining backpressure, not infer it from elapsed
time or a child having read only a prefix. If a deterministic checkpoint cannot
be established without an additional seam, retain the FIFO/final-credit test
and report the negative-credit assertion as unimplemented, rather than adding
an unapproved barrier or claiming the absence assertion passed.

The existing Prompt helper is private to sibling `pty_tests`; it cannot simply
be imported here. Coordinate either a narrowly shared test fixture with Carver
or an ordinary-only owned stand-in in the new module. Do not duplicate checked
launch/snapshot setup that this test does not need. All queue, continuation,
admission and credit logic remains the production implementation.

**C. Abort a pressured job without crediting it or leaking its worker.** Reuse
B's controlled stand-in, with a previously completed prefix job, a large
unfinished job and a queued tail. End only this owned child while it is not
draining input; await real reaped state and the reader's final Exited event.
Assert no credit for the unfinished job or tail. Also await writer receiver
closure (sender observes disconnection without injecting bytes), not merely
`out.exited`: `output.rs:257` publishes exit before sending the writer's stop
message, and `writer.rs:18` discards its JoinHandle. A fresh incomplete job
must not be called proven merely because it was enqueued before the kill.
Use the same explicit pressure evidence as B or report this limitation.
Cleanup must release output flow control, close control endpoints, end/reap
only the owned child and bound every wait, including failure paths.

**Shared-reader branch: separate ownership needed.** The no-hook tests above
can verify shared O_NONBLOCK, continued output and orderly shutdown, but cannot
deterministically force the reader's poll/read stale-readiness window. Do not
introduce a second racing reader and hope it wins. A minimal output-owned test
can perform a real empty nonblocking PTY read and immediately invoke production
`retryable_read_error` on that same thread, before any syscall overwrites errno;
then separately check output after an idle period through the actual reader.
That proves native error classification plus reader liveness, not a forced
whole-loop EAGAIN interleaving. `retryable_read_error` is private to output, so
this requires output test ownership/registration beyond the offered writer
files. It is a proposal only; no reader edits or new barriers are authorized.

### Ownership, review and execution gate

- Carver retains `writer.rs` and Cargo scheduling. Request explicit permission
  for new `writer/ordinary_tests.rs` and only its `#[cfg(test)] mod` registration;
  confirm whether a shared test fixture is already being added before writing
  one. No confirmation has been received in this review session.
- No agent-message tool is available here. The coordinator must relay the
  ownership request and this design; no external contact was attempted.
- Parent independent review must approve the concrete test diff before any
  execution. Carver then schedules one capped offline workspace build and the
  exact new tests plus relevant existing holder/writer regressions. No full
  suite retry, baseline claim, production barrier or unrelated contract repair.
- Use scratch YORI_HOME/YORI_APP_HOME/YORI_CONFIG_HOME and only owned PTYs/local
  stand-ins. No provider/profile/service operations. Preserve first-run failures
  and source identity. Real PTY behavior is native-I/O evidence, not agent
  interoperability or cross-platform verification.

**Disposition:** high-value missing coverage identified; A is directly testable
without new production seams. B/C need a reviewed deterministic pressure
checkpoint; reader branch coverage needs separate file ownership. No tests
have been added or executed, and all seven full-suite failures retain their
previous unresolved status.

### A implementation checkpoint — awaiting independent review

The coordinator approved A only and authorized the new test module plus its
narrow registration, with coordination relayed to Carver. This supersedes the
ownership wait above for those two files only; B/C remain proposals, not this
checkpoint's requirements. Output test ownership remains unassigned.

Implemented
`crates/daemon/src/holder/agent_handover/writer/ordinary_tests.rs` and its
test-only registration in `writer.rs`. One owned raw PTY, no child or Prompt
fixture: production `nonblocking`/`write_piece`, shared-descriptor flag checks,
recorded offered/accepted write lengths, positive short write, zero continuation
and a direct WouldBlock probe before draining. Probe bytes that do fit are
included in the expected stream. Subsequent production-helper continuations
and exact slave reads verify the accepted stream through the final payload.
The trailing read checks currently available extra bytes, not future output.

The payload is 256 KiB, saturation attempts are capped at 1,024, and loops have
a five-second deadline with bounded polls. Descriptor ownership is RAII; no
thread, process, service, profile or provider is started. Failure to establish
saturation within those bounds is a diagnostic failure, not a skip or retry.
This is helper-level native-I/O coverage, not ordinary queue/Wrote coverage or
execution of the shared output reader's WouldBlock branch.

The exact test diff is ready for parent independent review. No build, lint or
test execution has been performed; Carver retains Cargo scheduling. Production
behavior, output.rs, B/C, ordering contracts and Preview remain untouched.

### A execution checkpoint — first run preserved

After coordinator review and source-copy freeze release, executed once with
scratch YORI_HOME/YORI_APP_HOME/YORI_CONFIG_HOME, NEXTEST_TEST_THREADS=4,
CARGO_BUILD_JOBS=1, CARGO_NET_OFFLINE=true and CARGO_TARGET_DIR unset. Used
`scripts/capped.sh`; no fallback-to-uncapped message occurred. No competing
daemon Cargo was observed before starting. Public crate trees were not edited.

Logs are under `target/agent-handover/`:
- `ordinary-writer-a-first.log`: locked/offline workspace/lib nextest, `-j1`,
  retries explicitly zero, selecting the exact new ordinary test and existing
  `holder::agent_handover::writer::tests::` helpers. **5 run, 5 passed, 729
  skipped**, 16 other binaries skipped; exit 0. Build 26.59s, selected run
  0.058s, new real-PTY test 0.033s. No unchanged retry.
- `ordinary-writer-a-fmt-first.log`: `cargo fmt --all --check`, **exit 1**.
  Only reported differences are import ordering in `writer.rs:6` and `:8`.
  Preserved that failure without editing production imports or rerunning.
- `ordinary-writer-a-clippy-first.log`: locked/offline workspace/all-target
  Clippy, `-j1 -- -D warnings`, **passed**, exit 0 in 20.86s.

The new test passed its actual short-write, direct WouldBlock, shared-flag and
exact accepted-byte-stream assertions. Successful output does not print syscall
byte counts, so no particular PTY capacity or partial-write length is claimed.
This remains helper-only Linux native-I/O evidence, not queue/Wrote, shared
reader-loop, native-agent or other-platform verification. B/C and output tests
were not added/run; no production behavior, credentials or live services changed.
The earlier full-suite failures remain unresolved; this is not a green full gate.
