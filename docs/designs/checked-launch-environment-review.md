# Checked launch environment independent review

Status: **Revised fixed utility design approved with refinements below**, 2026-12-20.
Reviews the revised `checked-launch-environment.md`, including pre-capture folder
pinning and repeated final checks, before implementation. No new owner decision
or public protocol/package change is required.

## Preferred fixed utility adapter

The reviewed alternative uses the existing login-command adapter to execute
fixed argv for `/bin/sh -c`, whose fixed program runs `/usr/bin/env -0` into a
dedicated inherited descriptor and writes one additional NUL only on success.
Use the unambiguous fixed printf format `\000`. No user value is interpolated
into shell source. Environment serialization belongs to the utility, not shell
expansion or stdout parsing. The extra shell never reads the target PTY.

This is preferable to the hidden Yori helper for embedding correctness: no
assumption that an in-process holder's executable implements a CLI, no new
embedding configuration contract and no helper selection fallback. It depends
on the system utility supporting NUL output; absence or unsupported options
must fail closed, with no newline-parser or inherited-environment fallback.
Current Apple utility documentation describes NUL output, but no macOS runtime
was tested. The local utility identifies itself as uutils, not GNU coreutils.

Decode complete `key=value` records separated by NUL; an empty record terminates
the frame only after the fixed utility command succeeded. Empty values remain
ordinary records. Reject duplicate/empty/invalid keys, incomplete records,
oversized frames and trailing bytes already present in the same read. An absent
sentinel cannot be success even if all preceding records appear complete.
Do not wait for pipe EOF after the sentinel: a background profile job may retain
the descriptor. Kill the still-owned group and reap the unreaped leader.

The extra non-login `/bin/sh` can normalize shell-maintained or non-shell-variable
environment entries; do not promise a byte-identical snapshot of every entry
the original login shell could export. Required ordinary exported PATH/values,
unsets and non-UTF-8 values need tests. No helper-only descriptor or marker may
reach the target. A deliberately hostile same-user profile can access the
inherited descriptor; this is framing/isolation, not authentication or sandboxing.

The descriptor, limits, cancellation and final-check requirements below still
apply. Preserve that descriptor (64 or more: a login shell may close lower ones) only in the child, after existing descriptor hygiene and
limit setup, accounting for descriptor collisions and FD_CLOEXEC when source
and destination are identical. No globally inheritable parent descriptor.
Test unsupported utility and failed utility after partial output, not just the
success path. Ordinary launches remain unchanged.

## Capture and descriptor lifetime

The dedicated pipe is preferable to parsing stdout or shell-produced strings:
profile chatter cannot be mistaken for environment records. This is not a
sandbox against a deliberately hostile profile, which inherits the descriptor
and runs with the same user's authority. Profiles closing it fail closed.

Create descriptors close-on-exec in the parent. In the capture child only,
preserve the selected write descriptor after `close_on_exec_from(3)`, without
making a parent descriptor inheritable during concurrent spawns. Check internal
descriptor invariants before spawn. Close the parent write end promptly and
ensure the capture descriptor never reaches the target.

Bound the entire capture before growing the input buffer, retain
Unix bytes, reject empty or invalid environment keys, NUL bytes, duplicate keys,
truncation and malformed framing. Do not print record contents in diagnostics.
Define completion by the validated frame, not indefinite EOF: a profile child
may retain the pipe. Cleanup on success is necessary as well as on failure.
Document whether trailing bytes invalidate the frame; never accept a partial
environment as success.

The unreaped session leader protects the process-group identifier during cleanup.
No `try_wait`/`wait` may reap it before the final group signal. A poll/read error,
cancel, size limit, timeout and success must all converge on that same owned
cleanup path. Signal the proven group, reap the leader, close all descriptors;
do not signal it again after reaping. Detached descendants remain outside the
stated process-group guarantee. Apply existing process limits to the capture
child, not only to the eventual target.

## Cancellation and final checks

`spawn_blocking` does not stop when its join future is dropped. An async-side
drop guard must set the shared flag; the blocking capture loop checks it between
bounded polls, and the spawn path checks it again after capture before starting
the target. Define that last check as the cancellation boundary: a later cancel
cannot honestly promise no child. Preserve uncertain-start outcomes.

There is a concrete transport distinction: `holder/claimed.rs::serve_claimed`
awaits `received`, which awaits `start_requested`, before calling `next` again.
Consequently EOF on that connection does not itself drop a pending capture
future promptly. Do not label a dropped-future test as an EOF test, or promise
immediate EOF cancellation without separate transport observation. Keeping the
existing post-dispatch uncertain-start contract is acceptable; the five-second
capture bound is not proof that a disconnect prevents target creation.

The capture child must itself enter the prechecked directory through the pinned
descriptor, not a second pathname-only chdir. A pathname/devino check before
spawning alone leaves a replacement race. Reuse CheckedFolder's pre-exec fchdir
and validation; repeat source/process/command/directory checks after capture,
outside daemon session/trust locks. Existing authorization commit semantics remain in
force; changes after that commit are not retroactively rejected as no-effect.
Keep expected native launch identity captured before target spawn; capture does
not permit blessing whichever process happens to exist afterward.

Use the captured environment as the base, not only as an overlay on inherited
variables: login profiles may unset variables. Apply explicit Yori launch
overrides afterward, with existing forbidden-key filtering. Preserve the intended
scratch home and terminal token rather than values a profile writes. The helper
descriptor and capture-only markers must not escape to the target. A profile
may also change directory: the target must still enter the reviewed pinned
folder, with PWD reflecting that folder rather than the capture shell's final
directory. Cover that case explicitly.

## Required evidence

Exercise both in-process and real process holders without executable inference.
Test unsupported utility, drop during a hung capture, group cleanup after complete
frame with an open descendant pipe, descriptor isolation between concurrent
spawns, oversized/incomplete frames and non-UTF-8 values. Distinguish process-group
cleanup from a claim about detached descendants.

Fixture shell selection must not source the developer's real login files or
repoint HOME/CODEX_HOME. A typed stand-in shell can test plumbing and overrides,
but is not proof of real-shell profile interoperability; label that distinction.
Test final source/folder/command changes while capture is paused and ordinary
unchecked launch behavior. All runs remain capped and use scratch Yori homes.

## Implementation review and focused verification

Reviewed the implemented capture reader, byte decoder, process-group cleanup,
descriptor duplication, checked-spawn precheck/final check and cancellation guard.
The child-only descriptor survives exec without changing parent inheritable
state. The leader stays unreaped until its group is killed; success does not
wait for descendant-held pipe EOF. Capture cancellation checks its owned flag,
with final spawn cancellation checked again. This is not a promise that merely
closing a connection immediately drops a request already being awaited. Kernel
kill/reap completion is not an absolute wall-clock deadline guarantee.

One concrete filtering finding was reproduced for the production owner: reapplying
`program.env` after capture can reintroduce `YORI_ZSH_DIR` and `YORI_BASH_RC`,
even though the initial direct-launch `apply_shell_env` stripped them. Profiles
can also introduce those internal hand-off variables. Reapply the existing
direct-launch stripping rule after the final merge, not a second list of keys.
The prepare-route regression covers both explicit and profile-provided values.
`environment-tests-v5.log` records 15 passing tests and this one failure:
`YORI_ZSH_DIR escaped final environment filtering`. The preceding v3 run failed
standalone-fixture compilation on the daemon-only command-construction lint;
the fixture now has one narrow, reasoned exemption because capture already
unblocks its signals and the fixture never blocks them. The v4 run exposed a
test setup error: explicit PATH correctly won over login PATH. Removing that
unintended explicit override allowed the real filtering failure to be observed.
These failures are retained, not represented as passing baseline evidence.

The focused fixtures compile with `clippy-driver --edition=2024 -Dwarnings`
into worktree `target/agent-handover/environment-fixtures`, not scratch homes.
Their login-shell adapter is a Rust stand-in and never reads real profiles;
its fixed non-login system shell invokes the environment utility. The real PTY
source is a local native byte-copy utility, not an installed provider agent.
Tests cover prepare-route overrides/PWD, successful direct launch leaving the
source intact, and source exit/folder replacement/executable replacement while
capture waits at an explicit fixture barrier. Every owned source/target child
has kill-and-wait cleanup, including assertion unwind. Runtime results are
recorded separately; writing these tests is not passing evidence.

No other production blocker was found in this source review. The production
owner accepted reusing `apply_shell_env(..., false)` after the final merge.
At that checkpoint scenario reruns were held: harness startup and restart paths forced
`SHELL=/bin/sh`, so an outer environment override cannot select the typed
stand-in. A fixture-shell setting carried through both paths needs coordination
with the frozen harness package before either scenario can safely run again.
The two added count-limit/cancellation regressions also pass: v6 records 17/17
with the known filtering failure excluded. The production owner's exact fix,
`apply_shell_env(..., false)` after the final merge, is independently accepted:
it reuses the direct-launch rule without changing profile PATH or PWD precedence.
The first full run after that fix passes 18/18 in 3.766s
(environment-tests-final.log), including the previously failing regression.
Safe affected handover/fork/native checks pass 91/91 in 27.005s with an explicit
typed login-shell stand-in (environment-affected-final.log). These are not
installed-shell/provider or Mac interoperability evidence.
All-target warning-denied Clippy passed before the subsequent harness addition
(environment-clippy-v2.log); final harness checks remain separate.

The coordinator-approved explicit shell seam is now implemented and reviewed
separately in scenario-fixture-shell-review.md. Its fresh-holder restart/override
checks pass 3/3. S-181 and S-182 pass again with production capture enabled and
typed synthetic login shells (1.793s/6.148s, environment-s181-s182.log). Only the
exact fixed capture argv writes their initial-capture marker; neither ordinary
Exec nor recovery can create it. No post-restart capture is inferred from a
pre-restart marker. Native Mac/provider/owner acceptance gaps remain open.
Final workspace/all-target warning-denied Clippy passes in 42.18s
(`environment-clippy-final.log`); configured workspace formatting and diff
whitespace checks pass. The exact owned-fixture/home process scan is empty.
Full-suite seven-failure evidence and the original permission-refused fixture
attempt remain preserved, not superseded by focused success.
