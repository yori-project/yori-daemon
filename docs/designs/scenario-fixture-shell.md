# Explicit scenario fixture shell

Status: authorized test-harness completion of the independently reviewed
checked-launch environment design; implementation review requested.

Add `MachineBuilder::shell(&Path) -> Self`. The selection is a literal absolute
executable path, validated before starting the machine. The default remains
`/bin/sh`. Keep the selected path in machine state and in initial/restart launch
parameters. Every harness-owned daemon startup, crash/reboot restart, planned
restart and ordinary/background yori-command environment uses this selection;
per-command environment additions cannot silently replace it. Carry the explicit
selection in `AddedStart` for added machine kinds, without silently changing
their existing default. S-181 uses an in-process daemon with real capped holder
processes: it needs a test-only daemon `holder_shell: Option<PathBuf>` config
seam applied when constructing those holder processes. The production owner
approved this narrow test-hook addition and independently accepted its source.
A purely in-process holder configuration refuses an explicit shell rather than
silently using the host process's shell or mutating global environment.

S-181/S-182 compile one shared typed Rust stand-in under this worktree's target,
with warnings denied. Each scenario explicitly selects its stand-in named bash.
For login capture it validates the existing adapter's argv and directly execs
its fixed payload without reading profiles. Only the exact fixed capture argv
writes the capture marker; ordinary remote exec/recovery cannot produce it.
For ordinary interactive source
terminals it execs the system shell in non-login mode with ENV/BASH_ENV removed.
The stand-in preserves the scratch machine's PATH; production capture remains
enabled and the actual environment utility/success frame still execute.
No HOME/CODEX_HOME override, inherited host-shell selection or scenario-name
switch is introduced. Existing harness scratch HOME behavior remains unchanged.

Verify the validated default/explicit paths, command environment precedence,
and the same setting after crash/restart. Remote Exec propagates the selection
through its existing environment, explicitly refusing a non-UTF-8 shell path.
This coordinated, unpublished harness change differs from the frozen final-dmIU
archive. Although the builder method is additive, the new public AddedStart field
is not Rust source-compatible with downstream exhaustive literals/patterns;
those consumers must explicitly handle `shell`. Leave the archive immutable;
consumers needing this contract require a fresh disposable export. Public
client/proto contracts do not change. No dependencies or publication are added.

## Implementation checkpoint

The coordinator's independent review accepted the builder/state/startup/restart,
remote Exec and separate-holder seams, with specific-marker and verification
requirements (`scenario-fixture-shell-review.md`). `AddedStart.shell` is now
consumed by the daemon end; `Config.holder_shell` is feature-gated, defaults to
None, and affects only spawned holder commands. Both binaries compile together
(`target/agent-handover/scenario-shell-build.log`, 31.84s).

The first runtime attempt passed both path-validation tests, but the restart
test failed reading `/proc/<owned-daemon>/environ`: PermissionDenied, consistent
with the daemon's non-dumpable secret protection. Preserve that failure in
`scenario-shell-tests.log`; do not weaken permissions/dumpability or elevate.
The replacement test compiles a marker-only Rust shell under target. Its only
action is writing inherited SHELL into its scratch Yori home, then exiting.
Three separate worlds start their first holder only after initial startup,
planned restart or crash restart respectively, so no adopted holder can mask
the restarted daemon's selection. The test asserts no existing holders/marker
before the default-shell launch. Command-construction assertions separately
cover override precedence; no real shell/profile is used by this probe.
This is environment-wiring evidence, not capture during holder adoption.
S-181/S-182 assert the exact capture marker after initial checked launch only.
The replacement test passes with both path-validation tests: 3/3 in 2.603s
(`scenario-shell-tests-v2.log`). The exact-payload marker test passes separately
(`scenario-shell-marker.log`), with standalone warning-denied compilation.
Fresh production-capture-enabled scenarios pass: S-181 1.793s and S-182 6.148s
(`environment-s181-s182.log`), through `just scenario run S-181 S-182 --json`.
All invocations use scratch Yori homes, capped jobs and the already cached relay
binary. These are local stand-in results, not installed-agent interoperability.

The preceding environment production fix passed its first full post-fix run:
18/18, including the v5 filtering regression. The safe affected backend filter
passed 91/91 before the harness addition; the separate harness/scenario results
above validate the subsequent wiring. Final workspace/all-target Clippy passes
with `-D warnings`, locked/offline and capped `-j1`, in 42.18s
(`environment-clippy-final.log`). `cargo fmt --all -- --check` passes after
restoring configured edition formatting (`environment-fmt-final.log`); the
initial formatting failure is retained in `environment-fmt-check.log`.
All touched/new paths were measured in `file-lengths-final.log`; this slice adds
no over-limit source/docs. Review of the complete harness diff found no unrelated
behavior change. The read-only owned-fixture/owned-home process scan found no
matches (`environment-owned-processes-final.log`); no process was signalled.
The coordinator accepts source and focused scenarios. Additional ordinary-writer
test work is separate and not included in this final verification claim. The
earlier seven full-suite failures remain unresolved; this is not `just check`
or completed Mac/provider/owner-demo evidence.

## Public package freeze

2026-12-20 04:10 UTC: the twelve public package source trees are frozen after
final formatting/source edits, including the reviewed MachineBuilder::shell and
AddedStart.shell contract. Export may proceed while daemon-only writer tests
evolve. The package set is yori-chat, yori-client, yori-install-folders, yori-net,
yori-proto, yori-relay-client, yori-release, yori-scenario, yori-scenario-macros,
yori-schema, yori-version and yori-vt. No further public source edits are planned;
any required correction must be coordinated before changing these inputs.

`target/agent-handover/public-freeze-shell.sha256` inventories those source trees
and workspace manifest/lock/toolchain/schema configuration; its verification log
is public-freeze-shell-verified.log. The exporter still checks the complete
snapshot's stability and creates fresh immutable archives/Cargo homes. Do not
mutate final-dmIU. This freezes package inputs, not feature acceptance or the
entire daemon tree. The source-incompatible public struct extension above must
be handled by downstream exhaustive literals/patterns in the fresh app snapshot.
