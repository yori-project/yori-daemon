# Checked macOS process identity: interface investigation

Gates: [M10c](../gates/M10c.md), [M10e](../gates/M10e.md).
Status: **Draft — investigation complete; no adapter approved** (2026-12-20).

## Scope and result

Coordinator-delegated, bounded source investigation for handover and fork only.
Read the repository instructions, product, stage gates, standards, existing
[native review](native-image-review.md), and `holder/program/os_macos.rs`,
`source.rs`, `source/image.rs`, `source/launch.rs` under `crates/daemon/src/`.
Preview remains paused and untouched. No production code, dependency, cache,
service, credential, installation or Mac-agent change was made.

**No sound, supported, ordinary-user drop-in recipe was established.** The
blocking missing fact is an OS-authoritative association between this process
incarnation's main loaded executable and its vnode metadata. A mapped vnode is
not necessarily that executable. Complete argv and cross-call coherence also
need stricter contracts than the display adapter provides. This is a bounded
negative result, not a claim that no Apple interface could ever supply them.

Keep both checked macOS functions returning `None`. This continues to block
checked handover and native fork on macOS; it is not completed platform support.
The earlier review remains valid. This document does not approve a region walker
or substitute a name, pathname, UUID or inferred image for loaded-file identity.

## Evidence boundary

This record restates the source-inspection findings and their limits.
External source URLs and revision evidence are preserved in disposable
development artifacts, not cited as repository design records. The delegation
did not authorize an owner exception to repository citation rules. No
third-party implementation was copied.

Kernel implementation evidence is not a supported-SDK compatibility promise.
Apple's libproc header explicitly warns that these interfaces
are private and may change, despite availability annotations. An SDK-exposed
symbol, open-source declaration and stable supported contract are distinct.
No macOS SDK compilation, ABI verification or native execution occurred here.

## Loaded executable: useful pieces, missing association

- `proc_pidpathinfo_internal` starts from `p_textvp` but returns a pathname,
  not the vnode's identity. A subsequent userspace `stat` resolves a name again.
- `proc_pidregionpathinfo` obtains a region's vnode, acquires it by vnode ID,
  and fills vnode metadata. Its selection is by address, not main-image role.
  An exact-size result can still lack usable vnode metadata; size alone is
  insufficient validation.
- `PROC_PIDVNODEPATHINFO` describes cwd/root, not the executable.
  These observations follow the XNU `proc_info.c` query implementation and
  retain the distinction recorded in the [native review](native-image-review.md).
- The inspected `proc_info.h` flavor declarations and
  `proc_info_private.h` extensions do not establish a direct text-vnode metadata
  query. The latter's process UUID is not a device/inode identity.

**Inference:** matching a region pathname to `proc_pidpath`, choosing the first
executable mapping, or checking twice does not establish the missing role.
No replacement-race reproduction is claimed. A future design needs either a
direct kernel-selected main-image vnode result, or a documented authoritative
main-image address bound to the same incarnation, then a vnode query at that
address. This investigation established neither complete route. It did not
expand into a broad debugger/task-port or dyld SPI investigation.

## Literal argv: candidate transport, not checked decoding

XNU's `kern_sysctl.c` implementation, `sysctl_procargsx`, snapshots argc and
argument-area size, then reads process stack memory. It acknowledges stale
information around exec. An undersized buffer follows a compatibility copying
branch; successful return alone does not prove completeness. A size-only query
exists. The output can include environment bytes. `KERN_PROCARGS2` is marked
unstable in the `sysctl.h` declarations.

The local display `arguments` skips every NUL after the executable path and
truncates the decoded list to argc. It does not prove exactly argc terminated
arguments were present. Do not reuse it for checked identity.

Requirements for a separately reviewed decoder, not an implementation approval:

1. Validate size queries, integer conversions, returned lengths and a bounded
   allocation (retain the existing 4 MiB policy); no guessed fallback size or
   acceptance of a buffer that may represent a truncated observation.
2. Establish the argv start from evidenced layout, preserving empty arguments,
   including empty argv[0], instead of treating all leading zeros as padding.
   XNU's `kern_exec.c` string construction pads according to target pointer
   size. A portable, version-supported decoding rule is still unverified.
3. Consume exactly argc NUL-terminated byte strings, preserving non-UTF-8 bytes
   and boundaries. Never interpret the remaining environment as missing argv.
4. Treat these as observed mutable argument bytes, not immutable exec history.
   No raw arguments or environment in logs, Debug, persistence or messages.

Bounds and a parser do not supply the missing executable identity or atomically
bind separate observations. Empty-first-argument and environment-boundary cases
must be demonstrated, not excluded merely because normal agent launches differ.

## Process incarnation and coherence

Current `started` uses the BSD start timestamp. `ProcessSnapshot::capture`
requires two matching complete observations with foreground checks. That is
the existing contract, not proof of every intervening exec.

The `proc_uniqidentifierinfo` structure exposes `p_uniqueid` and
`p_idversion`. XNU's `kern_exec.c` changes the latter during exec,
including avoiding immediate equality with its previous value. The
`proc_info.c` query implementation exposes those values and comparison checks.
These are promising incarnation facts, not a complete adapter: supported SDK
bindings, availability and publication ordering across exec remain unverified.

**Design requirement:** bracket all image/argv/folder reads with the same
process-incarnation observation, retain foreground/session checks, and reject
changes or unavailable facts. Before relying on such bracketing, independently
prove that the OS publication order cannot expose mixed old/new facts while
both brackets still match. Merely discovering an exec version field is not
that proof. Do not repurpose the existing microsecond `started` field to carry
a different concept or claim a future-reader guarantee after the final check.

## Supported event API: relevant, not a minimal replacement

Endpoint Security's documented `es_process_t` record includes an executable
file and audit token. Its `es_file_t` record includes metadata;
`es_exec_arg` supplies indexed, length-bearing argument tokens.
These supply relevant facts at event time rather than an on-demand replacement
for the current same-user process queries.

Creating an ES client requires the Apple-granted
`com.apple.developer.endpoint-security.client` entitlement and user Full Disk
Access approval under the documented `es_new_client` requirements.
Neither was requested or changed. Adopting this would require a separate owner
decision and design for privileges, previously running sources, event gaps,
exec/exit ordering, restart and current-state revalidation. No completeness or
coherence claim is made for such an unbuilt event cache. It is not recommended
as a silent implementation detail of these gates.

## Minimal next design and failure contract

No new wire messages, persistent state or runtime transitions are proposed.
Older peers and current refusal behavior remain unchanged. Missing permissions,
unsupported interfaces, disappeared processes, ambiguous images, incomplete
arguments and inconsistent observations must refuse, without pathname fallback.
Source terminals stay open; exact-ID fork semantics and explicit delivery stay.

Before code, a new adapter proposal must close these three specific gaps:

1. Main-loaded-vnode association available under Yori's actual privilege model.
2. Complete literal argv decoding with supported layout and mutation semantics.
3. Coherent incarnation binding across those observations, with explicit bounds
   on what repeated observations can and cannot prove.

Then verify SDK-derived declarations against C sizes, alignments and offsets
for supported native architectures; do not hand-count FFI layouts or patch a
dependency cache. Document metadata normalization against `FileIdentity`'s
existing fields and prelaunch `ExpectedLaunch`; do not compare only filenames.
Mac verification, when separately authorized, needs owned native fixtures for
rename/replacement while running, misleading executable mappings, same-PID exec,
PID turnover, empty/non-UTF-8/large argv, access denial and changes between reads.
No Mac agents or tests are authorized or run by this investigation.

## Review and verification

This is an independent investigation of the existing implementation, not an
independent approval of its own proposed follow-up requirements. **Any new OS
adapter design still needs a different reviewer before production code**, as
required by the repository's [stage gates](../stage-gates.md).
No owner product decision is needed to retain the current fail-closed boundary.
Adopting privileges or weakening an identity promise would require one.

Evidence is source/document inspection on Linux, not native runtime proof.
The documentation correction removes false owner attribution and moves source
provenance into disposable evidence without further investigation. Document
length and whitespace are checked; no code changes, builds or tests are made.
