# Design T10e.1/T10e.2: Checked agent handover

Gate: [M10e](../gates/M10e.md) · Status: **Independently reviewed; implementing**
(2026-12-20). Coordinator review approved delivery semantics and the concrete
launch integration. Final implementation verification remains open.
[Client/schema contract](agent-handover-api.md) ·
[Verification](agent-handover-tests.md).

## Promises

1. A current machine owner starts from an exact solo, owner-started source
   on this machine. Source session, terminal, launch and reviewed folder
   cannot be substituted by names, focus, cached status or recovered IDs.
2. The chosen installed command runs in a fresh private session, in the
   reviewed directory, directly and without fallback shell. The app adds
   the destination tab and keeps the source open and running.
3. Source inspection and launch contain no brief. The person separately
   confirms the target prompt is ready and asks to paste the reviewed text.
4. Before paste, the daemon rechecks current authority/privacy and the
   holder checks current target launch, process birth, image and foreground.
   A target observed as unknown, shell, replaced, unreachable or stale is
   refused before writing.
5. Yori writes one bounded bracketed paste and no Enter. Receipt means
   bytes written, not agent acceptance or future interpretation. It never
   queues a paste for reconnect or retries an uncertain result.
6. Workflow text stays in memory and out of argv, metadata, Debug and logs.
   Ordinary terminal output/history and the receiving agent may retain
   pasted text; the UI discloses that before paste.

## Readiness and observable limits

Readiness is the user's confirmation of the intended interactive prompt.
OSC status, cached foreground names, prompt marks and elapsed time cannot
supply that confirmation. The existing chat hooks report IDs; no native
agent draft API is required or invented.

Bracketing is checked separately: the target must currently request
bracketed paste, its terminal must be out of canonical line-input mode,
and its current process must match the direct launch. Those conditions
reduce accidental interpretation; they do not prove an input editor is
ready. A blocked/auth prompt is not automatically accepted as ready.

The existing foreground Image binds birth/name/executable path, but is not
by itself an inode-bound executable or interpreter-script identity.
Fresh handover observation must also compare installed image/script
identity and actual arguments needed to identify the launched script.
Use fresh reads before/after observation, never cached Own/Unknown status.

There remains an external-process check/write race: after the last OS
identity check, an agent can exec a shell, change the foreground or let
another process read queued PTY input. No Yori mutex excludes exec in the
agent. Direct spawn removes the ordinary exit-to-login-shell path but
does not eliminate that race. The reviewed contract checks at write and
does not promise the identity of every future reader. Do not add a
native endpoint, debugger attachment or process-freezing protocol to
claim an absolute guarantee. Report a reproduced race with its exact
boundary; independent checked launch continues.

## State: only what earns storage

The published listing lacks a launch generation. A source-inspection
call is therefore needed before context is collected/reviewed. It returns
an immutable source descriptor, not a server-side review ticket.

The descriptor contains exact source IDs, reviewed folder and a bounded
observation fingerprint of daemon epoch, originating connection, holder
instance/terminal ID, launch token hash,
program session/foreground/birth/image and directory identity. The client
also binds it to its current link generation. On start the daemon
recomputes these facts and compares the fingerprint. It is an equality
check, not a credential; current authority is always independently
checked. Use the existing hash dependency with a fixed, length-delimited
encoding. Never expose the terminal token or native conversation ID.

No review registry, random review token, expiry timer, release API or
per-window daemon state is needed. A lost inspection answer leaves no
state. The app keeps its brief and source descriptor in memory. After a
reconnect or identity change it reinspects, clearly requires source review
again, and preserves edits without automatically launching.

A handover destination has one holder-owned paste state:
Unused -> Consumed, with immutable origin metadata. It is bound to the
daemon claimant, originating client connection, source observation and
exact destination launch. A disconnected/replaced claimant invalidates
it; recovery never reconstructs it. This one-shot state earns its place
by preventing replay even when the caller duplicates a wire request.
Ordinary terminals cannot acquire it by ID.

The returned target descriptor contains exact destination IDs and launch
fingerprint, plus the originating source descriptor needed for later
checks. The daemon/holder compare that source to the immutable origin,
never accepting a client-supplied substitute. No random destination or
readiness-preparation token is needed. Source/target descriptors are not persisted in app layout,
terminal records or restart state. Ordinary launch metadata is persisted
by the existing start lifecycle; there is no brief in that metadata.

## Concrete shared launch integration

### Existing code to reuse

- `request/checked_source.rs::CheckedSource::lookup/check` already binds
  terminal object, holder link, session, starter, launch hash and process
  session; it checks current trust, sharing, reachability and handover.
- `request/forking.rs::ForkSource::recheck` surrounds blocking native-chat
  lookup with CheckedSource checks. Chat/UUID rules stay there.
- `start_terminal/program.rs::ask_holder` currently rechecks
  `StartProgram.source` after current-holder acquisition and record_start,
  immediately before ask_spawn.
- `start_for` owns ordinary pending-start cleanup, kept-record settling
  and exact terminal return. Reuse it rather than introducing another
  terminal lifecycle.
- Holder strict-folder mode currently suppresses home fallback but still
  uses path-based current_dir. It does not yet prove that a directory
  replaced between validation and spawn is the reviewed directory.

### Exact proposed integration seam for the fork worker

Add `start_terminal/source.rs` with a closed two-case enum, not a generic
callback framework:

```rust
pub(crate) enum StartSource {
    Fork(ForkSource),
    Handover(HandoverSource),
}

impl StartSource {
    pub(crate) async fn recheck(&self, daemon: &Daemon) -> Result<()>;
    pub(crate) fn checked(&self) -> &CheckedSource;
}
```

Change `StartProgram.source` from Option<ForkSource> to
Option<StartSource>. Fork wraps its existing value; its native lookup and
parent exclusion do not change. The existing ask_holder recheck call
continues to dispatch to the relevant case. Add strict-directory
preconditions to StartProgram as typed data, not a caller-controlled
environment variable or detection of special argv.

Move the helper restriction out of CheckedSource's generic available()
into ForkSource lookup/recheck. Add exact expected-session comparison for
handover. No duplicate owner/current_owner implementation is added;
handover also uses the shared checks for its destination at delivery.

HandoverSource owns CheckedSource plus a fresh ProcessSnapshot,
DirectoryIdentity and InstalledCommand. Place generic OS observation in
`holder/program/source.rs`, separate from kept-chat recovery. Extract the
existing folder-identity/foreground checks there only where both callers
need them; do not move native conversation rules. Proposed API:

```rust
impl ProcessSnapshot {
    pub(crate) fn capture(session: u32) -> Result<Self>;
    pub(crate) fn recheck(&self) -> Result<()>;
}
```

The handover recheck runs shared checks, a blocking snapshot/directory/
command recheck, then shared checks again. It runs after source lookup,
session naming, pending write, environment resolution, holder acquisition
and record_start. One final snapshot goes to the checked holder spawn;
it is not enough to rely on an earlier check in the daemon.

### Current authority at commitment

The final authorization step reuses `trust.changing` to serialize with
trust/share changes. Acquire it after filesystem awaits, then inspect the
source under the sessions lock with a shared check that accepts the
already-locked Sessions rather than locking it recursively. Validate
current requester/starter, exact terminal membership and daemon handover.

That final check is the authorization commit point. Release the short
sessions lock and synchronously enqueue the spawn without another await,
then release the trust guard. A removal/share after that commit is a
later action, not grounds for retroactive cancellation. No std mutex
crosses an await. Keep the test-only ask_spawn/holder_gone path outside
the sessions lock: it may re-enter session state. Audit lock ordering
against trust mutations while implementing this shared seam.

### Strict holder spawn

Add an additive checked-spawn field/message behind a holder capability,
containing SourceProcessCheck, DirectoryIdentity and InstalledCommandCheck.
The coordinator owns its schema/root integration. Current-holder selection
already supplies the current build; a missing capability refuses, never
falls back to ordinary unchecked Spawn.

The holder rechecks source identity and opens the reviewed directory,
compares its actual device/inode with DirectoryIdentity and enters that
open directory in pre_exec using fchdir. It checks the pathname still
names that directory before commitment. If a concurrent rename happens
after commitment, the open descriptor still prevents entering a
replacement directory. A deletion/replacement that wins before commitment
refuses. No home or root fallback.

Executable selection is an absolute installed path and structured argv.
Preserve the catalog's login-environment semantics by resolving the
machine login environment before target creation, without a shell reading
the target PTY. Only allow a proven direct executable or identified
interpreter/script chain for paste. A launcher that cannot be identified
may open normally but paste is unavailable with an honest explanation;
never guess its final process by basename. All such launch resolution
contains no brief.

## Public operations

See [API/schema](agent-handover-api.md). One source observation, one checked
start and one explicit paste replace the earlier six ticket operations.
The app blocks duplicate Start while it is pending. A lost start answer
is uncertain and is never retried. A separate deliberate start can create
another target; the existing source is not changed.

Start returns exact destination IDs from the terminal returned by
start_for, not a name resolved after a listing delay. Failed start
preserves the draft and source; ordinary unstart cleanup applies only
to the destination. A lost answer may leave a real destination, which
the normal listing shows.

## Checked paste path

Independent review additionally requires cancellation on client EOF before
draining requests, carried to queued/in-flight holder writes even while the
daemon-holder link remains healthy. Reject open ordinary paste framing and
partial delimiter prefixes independently of pending byte counts. Admission
must reject both queued and in-progress ordinary input atomically, not wait
behind a blocked writer. Checked write acknowledgements never pay ordinary
input credit. Partial closing delimiters still mean incomplete delivery;
never emit cleanup bytes into a changed process. Tests cover disconnect,
claimant replacement, blocked writes, split delimiters, simultaneous input,
and output paused between PTY read and ring insertion.

1. User confirms the exact target prompt and clicks Paste. The app tells
   them this does not press Enter and normal terminal/agent storage
   applies. No status-driven button action or timer initiates input.
2. Pin the original client link. Recheck current machine owner, both
   source and target solo/owner-started identities, current driver/input
   latch and exact launch. A changed source folder requires renewed review.
3. At the holder input writer, not merely its request receiver, check
   the target's one-shot state and live process/foreground/image,
   claimant connection and PTY state immediately before any write.
   Use the same serialization point as ordinary input so keys cannot
   split the paste. Refuse if older input remains pending rather than
   holding confidential text behind it.
4. Reject controls except LF/TAB, empty or over-64-KiB text and embedded
   paste terminators. Require current bracketed-paste mode, wrap once,
   and append no Enter/CR. Do not use Link's reconnect/held-input queue.
   The daemon supplies its screen's mode and applied output offset; the
   holder requires that offset to equal its current output end before
   writing. New ring-buffered output refuses instead of assuming an old mode.
   This checks consistency of observed mode and offset only: bytes may
   already be waiting in the PTY or an output reader before ring insertion.
   It does not establish current agent readiness or a future-reader guarantee.
   The holder still checks live termios/process facts itself. A changed
   output offset is a definite zero-effect refusal, not automatic polling.
5. After all preconditions pass, consume the attempt before the first
   write. Pre-write refusal leaves it unused for another explicit action;
   nothing retries by itself. Use a bounded nonblocking write transaction,
   checking cancellation and
   identity before every continuation. A partial write/timeout consumes
   the attempt and reports uncertain/partial delivery; it is never safe
   to retry the complete text automatically. No cleanup bytes go to a
   changed process. A complete receipt counts brief bytes, not delimiters.

The single input thread accepts dedicated CheckedPaste jobs and completion
results. Ordinary Input enqueue is not a checked-write receipt. The writer
uses nonblocking slices and bounded polling; the shared output reader treats
WouldBlock as retry, not EOF. The observed-offset check runs only before
writing; normal draft echo/repaint between slices does not invalidate it.

## Failure and verification

Disconnect/restart/recovery invalidates client descriptors and holder
paste authority. No brief is written to recover a transfer. A second
client cannot target another connection's launch. A malicious owner can
ask for starts, but cannot turn an ordinary terminal into a handover
paste target by inventing a fingerprint. Boundary decoding, authority,
one-shot state and fresh process checks still apply.

Errors never echo command arguments or brief text. Script replacement,
same-PID exec, directory replacement, stale records, unreachable holders,
trust revocation and pending writes have deterministic refusal tests.
The [test plan](agent-handover-tests.md) distinguishes checked observations
from the acknowledged external-process race, and synthetic fixtures from
real-agent evidence.

## Scope, ownership and review

The handover worker owns protocol/client handover, daemon authority/routing,
holder single writer/cancellation and dedicated tests. Shared checked-start and
strict spawn remain with the fork worker; native image observation is assigned
to the coordinator. Current exact ownership and evidence are recorded in
[the integration checkpoint](agent-handover-integration.md).

New source files stay at most 400 lines; functions at most 60 lines,
five parameters and complexity 10. Group request/spawn facts in named
types; do not grow existing over-limit functions. No new registry,
native endpoint or generalized policy framework is justified.

Coordinator review accepted explicit user-confirmed paste and the
workflow-storage boundary and shared launch seam before implementation.
Final independent implementation review follows stable focused tests.
