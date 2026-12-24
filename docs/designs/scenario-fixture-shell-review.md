# Independent review: explicit scenario shell

Date: 2026-12-20. Status: **Source, focused scenarios and final checks accepted**.
Coordinator review of [the fixture-shell design](scenario-fixture-shell.md).
The implementation owner is separate from this reviewer. This harness change
lets checked-launch scenarios exercise production login-environment capture
without reading the developer's login files. It is not provider evidence.

## Accepted boundary

An explicit absolute executable path belongs to one machine. Validation occurs
before machine startup, without silently replacing an invalid selection. The
default remains `/bin/sh`. Startup, planned restart, crash recovery and ordinary
CLI construction use the stored selection after caller environment additions.
Remote exec carries the selection through its existing typed environment and
refuses a path its UTF-8 wire contract cannot represent.

Added machine kinds receive an explicit optional selection rather than a new
implicit default. The daemon scenario's in-process mode refuses selection when
holders also run in-process. Separate holders receive it through a narrowly
feature-gated test configuration field at process construction. No global
environment mutation, launch-capture bypass or real shell-profile changes are
introduced. The field defaults to absent and is unavailable without test hooks.

The source review accepts the builder/state/startup/restart plumbing, the
test-only holder command seam and the in-process refusal. Tests must still
demonstrate actual restart behavior; pathname-validation tests alone cannot.
Only owned scratch processes may be inspected or stopped.

## Findings and required evidence

The initial draft left remote exec's shell fixed at `/bin/sh`; the implementation
now propagates the selected path with an explicit UTF-8 boundary. Command
overrides must not replace machine selection, including planned restart.

The first scenario marker was written for every login-shell adapter invocation.
That is not specific evidence of checked environment capture: ordinary remote
exec or recovery may also invoke the adapter. Validate the fixed capture payload
before writing the capture marker, or use equivalently specific evidence. Keep
the stand-in's ordinary interactive branch non-login and remove ENV/BASH_ENV;
do not invoke the developer's configured shell to test the new seam.

The first restart test attempted to inspect SHELL from its own daemon's process
environment. It failed with PermissionDenied; that evidence is preserved in
`target/agent-handover/scenario-shell-tests.log`. No protection or permission
was weakened to make the test pass.

The corrected test starts separate fresh machines for initial, planned-restart
and crash-restart cases. It confirms no holder exists before starting an owned
typed marker shell, so an old surviving holder cannot mask a missing selection
in the new daemon. The marker reports its inherited SHELL, without reading
profiles or protected process environments. Command-construction assertions
also cover override precedence. All three harness tests pass in 2.603s
(`scenario-shell-tests-v2.log`). This proves selection and inheritance, not
real-shell profile interoperability or checked capture after every restart.

The scenario stand-in now recognizes the exact fixed capture payload before
writing its marker. Its positive/negative marker test passes once
(`scenario-shell-marker.log`). Rebuilt S-181/S-182 pass in 1.793s and 6.148s
respectively (`environment-s181-s182.log`), exercising production capture with
the safe typed shell. Older passing runs predate this correction. Final
workspace/all-target Clippy passes with warnings denied in 42.18s
(`environment-clippy-final.log`), and workspace formatting passes
(`environment-fmt-final.log`). The owned-process scan finds no fixture/home
matches. The subsequent ordinary-writer test has its own verification status
and is not included in these results.

Require formatting, warning-denied workspace/all-target Clippy, focused harness
tests and both affected scenarios. Preserve failed attempts with their actual
causes rather than retrying them into acceptance. The broader workspace's seven
existing recorded failures remain unresolved by these focused checks.

## Package boundary

The public harness method and AddedStart field differ from the frozen local
package snapshot. The new field requires downstream exhaustive struct patterns
and literals to change; it is not fully Rust source-compatible merely because
the method is additive. Do not mutate the frozen archives, index or checksums.
A consumer needing this API requires a distinct disposable package export and
consumer verification. Public client and protocol contracts do not change.
No publishing, installation or Preview work is included.

A distinct fork-only snapshot now contains all twelve fresh actual archives.
Archive integrity, source stability and offline locked consumer metadata pass;
the prior snapshot remains untouched. Application compilation and the new
successful fork-menu scenario are consumer-owned follow-up, not package-export
evidence. The disposable checkpoint holds reproducible commands and source
inventories; it is not a published release.
