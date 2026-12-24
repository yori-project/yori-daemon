# Checked native image review

Status: **P1 source correction accepted; expanded regression execution pending**
— narrow independent re-review, 2026-12-20. Earlier native six-test rerun passes.

Reviewed the native-image correction in agent-handover-integration.md against
holder/program/source.rs, source/image.rs, source/launch.rs and the checked-only
Linux/macOS adapters. Applicable root instructions and the locked handover gate
apply. Source paths below are relative to `crates/daemon/src/`.
No production edits or Preview inspection/work. At the coordinator's explicit
request this reviewer added the strict-short-option regressions described below.
Holder integration and test execution remain with their assigned owners;
this is not a combined build approval.

## P1 — Unresolved interpreter script identity (source correction accepted)

The following records the original finding, not the corrected implementation.

Evidence: `holder/program/source/image.rs:90` (`script_path`),
`holder/program/source/launch.rs:22-29`,
`holder/program/interpreter.rs:224-245`, and
`holder/program.rs:56` (`MOST_LOOKED_AT = 16`).

The display-oriented interpreter adapter returns the same `None` for a genuine
no-script invocation, an unknown option, and exhaustion of its 16-argument
inspection budget. Both NativeImage and the direct-command ExpectedLaunch
branch interpret that result as a successful native launch with `script: None`.
This contradicts the correction's requirement to refuse ambiguous interpreter
forms rather than silently omit the script identity.

Concrete case: a direct Python interpreter invocation with sixteen `-B`
arguments followed by an absolute script path. The complete argv fits comfortably
within both the request and native-read bounds, but the display parser never
reaches the script. Expected and observed NativeImage both omit its identity.
Replacing that script at the same path therefore does not change this snapshot
while executable, PID/start and argv remain unchanged. A same-PID re-exec of that
same literal command after script replacement is also not distinguished by the
new snapshot. This is not the acknowledged race after the final check: the
changed script is already present when both complete observations are taken.

The same downgrade occurs for valid interpreter options the display parser
does not recognize. Hashing the complete argv does not compensate for omitting
the file identity when the argument bytes remain the same.

Required correction: give the checked path a result that distinguishes native
commands, a resolved script, and unsupported/ambiguous interpreter invocation.
Refuse the latter. Do not alter display parsing semantics merely to make it an
authorization predicate. Retain the existing adapter as the owner of interpreter
knowledge, with an explicit checked result or equivalent shared parsing outcome.

Required regression: capture the sixteen-option case, replace its script, and
verify either that capture was refused up front or that recheck fails. Include
unknown-option and parser-budget exhaustion cases, and compare against a normal
resolved script that succeeds. This finding is from source analysis; the review
did not install an implementation patch or execute a new regression.

### Initial narrow re-review: explicit-result correction accepted

`holder/program/source/image.rs:90` now returns `Result<Option<Vec<u8>>>`.
Only an executable not recognized by the interpreter adapter returns `Ok(None)`.
A recognized interpreter whose script cannot be identified returns an error;
it cannot become a successful snapshot with an omitted script identity.
The error propagates through observed capture (`source/image.rs:62`), direct
expected capture (`source/launch.rs:22`) and shebang expansion
(`source/launch.rs:57`). These paths are relative to `holder/program/`.
The display parser is unchanged, and the new error contains no raw arguments.

This deliberately refuses recognized inline-code, module, stdin and interactive
forms, as well as unjoined unknown long options and parser-budget exhaustion. It does not
pretend to distinguish safe no-script forms from unresolved scripts. That is
conservative compatibility restriction, not complete interpreter support.
The original sixteen-option case now refuses before a snapshot can be accepted;
script replacement need not be detected after an already refused capture.

The sixth test, `holder/program/source/tests.rs:103`, asserts refusal for an
unknown option, inline code, no arguments and a script beyond sixteen options;
it also checks resolved-script success and the native-command no-script case.
The test module is registered for Linux in `holder/program/source.rs:3`.
These assertions directly cover the reported omission. Module/stdin cases and
call-site error propagation were inspected in source, not separately executed.

The initial review accepted this explicit-result correction. That acceptance
stands for the `None`-to-error case, but the broader P1 closure is superseded
by the unsupported-short-option finding below. No suite was run by this reviewer.

### Execution evidence and fixture follow-up

Rechecked the correction and all three error-propagating call sites after the
fixture update. At that checkpoint P1 was considered closed. The preserved
`target/handover-native-executed.log` was inspected directly. It records six
native tests executed: five passed, including the P1 interpreter-ambiguity
regression, and one failed. This is observed log evidence, not a reviewer-run
suite or a six-test pass.

The failed executable-replacement fixture reports a utility-name mismatch for
the copied executable named `program`, followed by unavailable native executable
identity. This supports the coordinator's fixture diagnosis; it is not evidence that
the checked snapshot accepted the wrong executable. The corrected fixture at
`holder/program/source/tests.rs:69` now keeps the `cat` basename both before and
after rename and exchanges an explicit `ready` echo before replacement. Its
identity inequality and expected-launch rejection assertions remain intact.
The freshly rebuilt result in `target/handover-native-executed-v2.log` was also
inspected directly: all six tests pass, including the replacement fixture and
explicit-result regression. The fixture rerun is no longer outstanding. Those
tests do not exercise the unsupported-short-option case below.

The coordinator additionally reports six link tests passed and a combined run with
29 passes and one different PTY-transition fixture failure under repair. Those
results have not been independently inspected here and do not establish full
backend readiness. Carver owns the remaining integration verification.

### Follow-up finding: unknown short options (corrected in source below)

Evidence: `holder/program/interpreter.rs:206` scans short-option letters but
only recognizes no-script and value-taking letters; `interpreter.rs:216`
returns `Said::Nothing` for every other letter, without a known-no-value table.
`interpreter.rs:239` therefore continues to the following positional token,
which `interpreter.rs:245` returns as the script. Paths in this paragraph are
relative to `holder/program/` after the first full path.

A concrete source-level trace is argv `["node", "-Z", "/work/option-value",
"/work/main.js"]`. The adapter treats `-Z` as taking no value and returns
`/work/option-value`. `source/image.rs:93` accepts this `Some` as resolved,
so its explicit error cannot protect against this false-positive parse. If
that pathname is an existing regular file, the subsequent identity lookup
does not disambiguate it. Expected capture (`source/launch.rs:22`) and observed
capture (`source/image.rs:62`) share the same misclassification.

This is a parser counterexample, not a claim that a particular installed Node
version accepts `-Z`; no live-interpreter reproduction is claimed. The checked
contract must reject unsupported syntax rather than assume it has no value.
For a real unmodeled option that consumes the next token, the bound file is its
value, not the actual script. Replacing the actual script then does not change
the selected file identity or literal argv. Consistent expected/observed parsing
does not repair their shared incorrect identity. Unknown letters in clusters
have the same unchecked assumption.

Required correction: the existing interpreter adapter must own a checked parse
that distinguishes supported no-value options, supported value-taking options,
no-script forms and unsupported syntax. Refuse unsupported short options in
the checked path, including clusters. Reuse the adapter's option knowledge;
do not duplicate option tables in image/launch or add a file-existence heuristic.
Only a known value-taking option establishes that the remaining joined bytes
are its value rather than further option letters. Conservatively refusing
unmodeled forms is acceptable; do not silently broaden supported syntax.

Required regression: unknown standalone and clustered short options followed by
an existing option-value file and a distinct script must refuse, not return the
value as a script. Retain positive cases for supported no-value flags and known
joined/separate value-taking flags, plus the current long-option/budget cases.
Exercise checked expected/observed capture rejection where practical. These are
missing regressions, not failures in the recorded six-test run. Native Mac stays
unavailable and unapproved; no production changes were made by this review.

### Adapter correction: design and actual implementation accepted

An adapter-owned `checked_script` calling a shared parser with named
`Display`/`Checked` policy is acceptable for this finding. Display semantics
stay unchanged. Checked parsing refuses every short-option letter not covered
by the existing value-taking/no-script rules, including an unknown letter before
a known letter in a cluster. A known value-taking letter ends option scanning:
its remaining bytes are the joined value, not unsupported option letters.
The source image adapter must call `checked_script`, not the display entry point.

No guessed no-value short-flag list is required. Consequently even legitimate
unmodeled no-value short flags, such as Python `-B`, refuse checked snapshots;
document this conservative compatibility restriction. Existing supported long
no-value flags can retain their positive cases. This is design acceptance for
the short-option correction only, not a fresh audit of every interpreter form.

Added regression `source/tests.rs:135`,
`unsupported_short_options_cannot_bind_an_option_value_as_the_script`, uses an
existing option-value file and a separate script. It requires refusal for
standalone/clustered unknown short options, an unknown letter before a known
value-taking letter, and the conservatively unsupported Python no-value flag.
The accompanying `checked_script_preserves_known_option_value_boundaries` test
requires separate and joined known values, plus a supported long no-value flag,
to retain the actual script. Paths here are relative to `holder/program/`.

The new refusal test targets the pre-correction parser; that expected failure
was established by source inspection, not an executed baseline. Neither new
test has been compiled or executed by this reviewer. The preserved six-test
pass predates these additions.

Actual-diff review: `interpreter.rs:221` returns `NoScript` for an unrecognized
short-option letter only under `Purpose::Checked`. Existing no-script and
value-taking rules run first (`interpreter.rs:214` and `interpreter.rs:217`),
so a known joined value is not rescanned as option letters. `script` explicitly
selects Display (`interpreter.rs:234`), while `checked_script` selects Checked
(`interpreter.rs:238`). Shared traversal and option tables otherwise remain
unchanged. `source/image.rs:93` now uses `checked_script` and converts refusal to
an error, which the previously reviewed capture/launch call sites propagate.
No guessed flag lists or duplicate option knowledge were introduced.

The implementation worker also added `source/tests.rs:125`, checking known
separate option-value handling and unchanged Python `-B` display behavior versus
checked refusal; `source/tests.rs:107` adds an unknown-short file-like-value case.
At that checkpoint, the two reviewer-added tests brought the module to nine.
The actual source change addresses the reopened P1 without a new narrow finding.
P1 has source-review acceptance; runtime closure remains pending Carver's rebuilt
expanded native run and the relevant display-parser regression suite. No full backend
readiness or expanded interpreter support is implied.

### Absolute script candidate restriction: accepted for the reported ambiguity

The coordinator identified another display-parser ambiguity: a bare interpreter
subcommand can be returned as the candidate script. Treating an existing file
with that name as its identity is not proof that the process executes it.
Examples are `node inspect`, `deno task`, and `run` after global options, where
the existing first-argument subcommand handling does not apply.

Requiring the original candidate argument to be absolute in the shared checked
`script_path` is a sound conservative correction for these cases. Check the raw
candidate before any cwd join or canonicalization; making a relative candidate
absolute first would restore the bug. Do not scan onward for another path after
refusal. No vendor reserved-word lists or new subcommand heuristics are needed.
This deliberately rejects legitimate bare/relative scripts, including `./file`,
and unmodeled subcommand placements. It does not claim complete interpreter or
provider interoperability merely because a path is absolute.

The correction was already present when inspected:
`holder/program/source/image.rs:88` obtains the checked candidate and `:92`
requires its literal path to be absolute. Observed capture at `:62` propagates
failure and stats that absolute path without resolving it against the process
cwd. Direct expected capture (`source/launch.rs:22`) and shebang binding
(`source/launch.rs:56`) use the same boundary; script identity is not silently
omitted. The duplicate direct-launch absolute check has now been removed; the
shared boundary owns that rule. Display parsing is unchanged by this restriction.

The implementation worker owns fixture updates and execution: supported direct
and shebang cases must use absolute script paths; negatives should cover the
reported subcommands even when same-named files exist, global options before
`run`, and bare/relative script arguments. The reviewer added no tests or
production changes for this slice. Source/proposal acceptance is narrow;
expanded-test execution is still required before freeze. No actual-provider
research or interoperability run was performed. Mac remains unavailable.

Applied-diff follow-up: accepted with no new narrow correctness finding.
`holder/program/source/tests.rs:167` adds the tenth test: Node `inspect`, Deno
`task`, Deno `run` after a global option, and bare/relative Python script tokens
must refuse. Explicit first-position Deno `run` with an absolute script token
is accepted. This exercises the syntactic boundary, not a running interpreter
or an existing script file. File presence cannot bypass the absolute check,
which runs before identity lookup. Existing positive boundary tests now use
absolute script tokens or absolute scratch-file paths. The separate parser-only
test may still return relative candidates; rejection belongs to `script_path`.

Compatibility remains deliberately restricted: a legitimate relative entrypoint
or unsupported subcommand placement cannot provide a checked source snapshot
or expected script identity. Record that limitation in the feature's integration
documentation before readiness approval, rather than implying all interpreter
launches work. The tenth test and updated positives were inspected, not executed
by this reviewer; the earlier six-test log does not verify this latest source.
No production or test edits were made during this applied-diff follow-up.

## Sound changes, subject to tests

- Linux checked executable identity uses metadata of `/proc/<pid>/exe`, not
  metadata obtained by statting the pathname returned by readlink
  (`holder/program/os_linux.rs`, `checked_executable`). Thus replacing an
  executable's filesystem pathname does not silently identify the already
  loaded old inode as the newly installed file.
- ProcessSnapshot now compares two complete observations, including session and
  group birth identity plus the native fingerprint (`holder/program/source.rs:31`).
  Recheck repeats that operation. Different literal script argv under the same
  PID and interpreter is therefore covered, independently of comm or executable
  pathname equality. Stable same-inode/same-argv re-exec is not an exec-generation
  detector and must not be advertised as one.
- NativeImage binds complete bounded argv with boundaries preserved. The Linux
  reader requests one byte past its cap and the complete-arguments decoder
  rejects oversize/non-terminated input instead of accepting a prefix.
  Internal empty arguments remain significant. Missing/empty observations refuse.
- NativeImage, FileIdentity, ExpectedLaunch and ProcessSnapshot do not derive
  Debug or serialization. The snapshot's wire representation remains the opaque
  fingerprint; the reviewed errors do not interpolate argv or script contents.
  No raw-argv logging or persistence was introduced by these leaf modules.
- ExpectedLaunch is constructed from the selected command before spawn rather
  than trusting whichever image is first observed afterwards. It rechecks the
  selected executable's InstalledCommandCheck before and after capture. The
  verification compares the expected native image and repeats process recheck
  (`holder/program/source.rs:51`). This is the right boundary, provided holder
  integration captures and retains that object before dispatch/spawn.
- A literal supported shebang is expanded to interpreter argv, script path and
  original arguments, with expected interpreter and script file identities
  (`holder/program/source/launch.rs:41`). Unknown shebang interpreters, env
  wrappers and unsupported chains currently refuse instead of guessing a shell.
  That is safe restricted support, not complete interpreter/PATH interoperability.
  The prelaunch check does not eliminate filesystem or process changes after the
  last observation; no future-reader/readiness guarantee follows from it.

## macOS: safe current refusal, not completed support

`holder/program/os_macos.rs:113-118` returns None for both checked argv and
checked executable identity. NativeImage capture therefore fails closed; it
does not reuse the weaker public-display process information. This also blocks
forks that use ProcessSnapshot on macOS, not only handover delivery. Keep that
limitation explicit in readiness reports until a real native adapter is tested.

A verified native building block is libproc's
`proc_pidinfo(..., PROC_PIDREGIONPATHINFO, ...)`, returning
`proc_regionwithpathinfo`. Apple's kernel implementation obtains the mapped
region's vnode and fills vnode metadata from it. That is stronger than statting
a current pathname. The structure includes `vnode_info_path` and its vnode stat
facts. The reviewed native declarations expose this query as flavor 8; the
kernel query obtains the mapped vnode before filling its metadata. This is a
region identity observation, not a declaration of main-executable identity.

This is **not yet a reviewed drop-in main-executable identity algorithm**.
Selecting any executable mapping, or the first mapping with a matching path,
does not establish which vnode is the process's main loaded executable. A Mac
implementation must reliably identify that image/region, validate permissions
and exact return sizes, bracket reads with process identity, and use bindings
checked against the supported SDK. No guessed Rust structure layout, constants
or private kernel ABI is recommended here. The current dependency's libc module
was inspected; it does not supply the complete proposed region-query binding.

`proc_pidpath` alone is not enough: Apple's implementation obtains a path from
the text vnode, but a later userspace stat is another pathname lookup. Similarly,
PROC_PIDVNODEPATHINFO's cwd/root vnode fields are not main-executable identity.
These are distinct native query results, not interchangeable identity proofs.
No immediately usable complete public API recipe was established in this narrow
review; retaining explicit refusal is safer than claiming one was.

### Proposed bounded region walker: not approved as executable identity

Matching an EXECUTE region's pathname to proc_pidpath is still a pathname
correlation, not a native assertion that the region belongs to the text vnode.
Arbitrary executable file mappings are possible; rename/replacement and mapping
changes are not atomic with either query. A bound on the walk, requiring one
matching inode, and two matching reads do not supply that missing association.
Treat this as an inference from the two APIs' separate documented results, not
a tested macOS exploit or a claim that every normal process is ambiguous.

The current Apple header does show four u32 fields, one u64, fourteen u32
fields, then address and size u64 fields for proc_regioninfo. That count is not
ABI verification: use the supported SDK's named fields and check sizeof,
alignment and offsets against C on each supported architecture, including the
enclosing proc_regionwithpathinfo and libc::vnode_info_path. Exact-size returns
and checked monotonic region advancement are necessary but do not fix image
selection. Do not ship a hand-counted layout or a first-path-match heuristic.
Keep checked macOS snapshots unavailable pending a verified main-image anchor.

## Integration and verification still required

The integration changed during review: requests/starting.rs:41 now captures
ExpectedLaunch before Held::spawn, and agent_handover.rs:38 passes the retained
object to verify_launch. The initially observed obsolete call signature is no
longer an outstanding finding. Combined compilation and runtime verification
are still the implementation owners' work; no success is inferred here.

Parent-owned regressions should cover same-PID interpreter exec with a different
script, replacement before first destination binding, executable/script changes,
full argv differences beyond the old display limit, truncation/missing argv,
mutation between observations, supported shebang success, env/unknown-wrapper
refusal, and the corrected interpreter-ambiguity regressions above. Run the
combined checked launch/paste and fork tests after Carver's rebuild. The Linux test
results cannot establish Mac support. No test suite or process fixture was run
by this review; artifact whitespace and line count are checked with scratch
YORI_HOME, YORI_APP_HOME and YORI_CONFIG_HOME only.

The coordinator reports 560 fork-app tests and clippy passing; this reviewer did not
rerun them. Shared backend rebuild and fixture verification remain in flight,
not a newly reported production defect or an all-green result.
Native Mac support remains unapproved and explicitly
unavailable. No Mac implementation was made or authorized by this review.
