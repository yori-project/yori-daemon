# Checked launch login environment

Status: **Independently approved for implementation**, 2026-12-20.
This completes the existing login-environment requirement in M10e and the
shared checked-start contract; it adds no owner decision or wire message.
The refinements in [the independent review](checked-launch-environment-review.md)
apply, including truthful cancellation, child-only descriptors and target PWD.

## Ownership and behavior

The holder obtains the normal login environment before a checked direct spawn.
The existing login-shell adapter owns shell syntax and fallback behavior. The
target remains a direct executable in the pinned folder: no shell is placed in
its PTY and no confidential brief participates in environment capture.
Ordinary unchecked terminals and execs retain their existing behavior.

Use a separate login-shell child without a controlling terminal, through the
existing exec preparation. Its stdin, stdout and stderr are null. A dedicated
inherited pipe descriptor carries only environment records; profile output
cannot enter the capture stream or target PTY. The login adapter runs fixed
arguments for the system's non-login shell: `/usr/bin/env -0` writes to that
descriptor, and only success appends an empty NUL record. This fixed command
contains no user data; the system utility, not shell quoting or line parsing,
serializes environment bytes. An unavailable NUL-output utility refuses.
The daemon library owns the typed byte decoder. No private CLI/self-executable
protocol, embedding-specific helper lookup, disk file, environment diagnostic
or raw-environment Debug is introduced.

The utility writes NUL-delimited records using Unix environment bytes, including
non-UTF-8 values. The parent accepts only records followed by the success sentinel,
rejects malformed records/duplicate keys, and never includes bytes in errors.
Limit capture to one MiB and five seconds. The reader is nonblocking with bounded
polls; no detached reader thread or unbounded pipe read survives a failure.
Completion, timeout and failure always terminate the capture process group and
reap its leader. Keep the leader unreaped until group cleanup so its identifier
cannot be reused before that signal. This terminates profile background jobs
that remain in the helper group; deliberately detached descendants are not a
new sandbox guarantee.

The result exists only in holder memory. Reapply explicit launch overrides
after capture, using the existing environment merge/filter rule. Yori-generated
session, terminal, token, home and integration variables cannot be overwritten
by a profile. Existing forbidden propagation keys remain forbidden. Retain the
login PATH and other ordinary exported user variables. Neither launcher args nor
saved launch records contain captured environment values.

Pin and validate the reviewed folder before the helper starts, so capture never
starts in a replacement directory. Final checked source/process/command/folder
validation repeats after capture, immediately before direct spawn. A changed
source refuses; capture failure has no target spawn or unchecked fallback.
A dropped spawn task cancels the helper
through an owned cancellation flag; timeout is an additional bound, not the
sole cancellation mechanism. Existing authority commitment and uncertain-result
semantics are unchanged. Interpreter/env-wrapper identity support remains a
separate native-image requirement; capturing PATH alone does not authorize it.

## Verification

Use only scratch homes, typed Rust stand-ins and fixture shell profiles, never
the developer's real profiles or credential-bearing agents. Add regressions for
exported PATH/value preservation; explicit generated override precedence;
non-UTF-8 values; malformed, duplicate, truncated and oversized frames; noisy
profiles; hung capture and cancellation; process-group cleanup; and refusal
after source/folder/command change during capture. Demonstrate the current
missing login-export behavior before implementation. Re-run affected spawn,
handover/native-fork tests and S-181/S-182 against rebuilt local binaries,
then formatting and workspace Clippy. The capture changes no public protocol or
client API. A typed scenario-harness shell setting is separately coordinated so
startup and restart use the same safe fixture. Frozen package archives remain
immutable; any newer harness export requires a distinct disposable snapshot.
No publishing, installation, real service change or Preview work is involved.
