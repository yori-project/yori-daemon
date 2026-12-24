# Design T10c.1 — Fork conversation

Gate [M10c](../gates/M10c.md) · Status **Reviewed** (2026-12-20)

## Promises

1. A machine owner may ask to fork a live owner-started agent in an
   unshared session. No helper, no other machine and no terminal address
   reused by another process can supply the source.
2. Use only a native fork of an exact saved chat. Leave the original
   conversation and pane alone. No transcript, prompt or shell command
   is assembled from terminal output. Both agents work on the same files.
3. A fork starts a new private session in another tab. It never claims
   its parent's conversation as its own, even for reboot recovery.

## State and messages

The daemon keeps the existing holder observations and session-start
hook reports. A local command's explicit UUID or the matching foreground
process's hook UUID identifies a saved chat. Never fall back to the last
session, a title, a launch address or a picker. The agent decides how
much history it has saved. A turn still running may not appear yet.

An additive major-one request behind the fork-conversation capability
carries the stable source terminal ID, terminal size and keep preference.
No caller-supplied conversation ID, folder, executable or shell arguments.
The daemon replies with ForkCreated carrying exact stable destination session
and terminal IDs, a definite pre-dispatch refusal, or ForkUncertain. The client
returns those exact IDs without waiting for a listing; a delayed reply cannot
select a replacement at the same address. The typed ForkError separates a
useful Refused reason from Unknown transport/dispatch outcomes. Ordinary starts
retain their address reply behavior. A client with
an older peer gives an update message without sending the request.
A successful launch uses the existing start record, holder ownership,
history, listing and pending-start recovery. No new storage or relay state.

## Transitions

1. On Fork conversation in the terminal pane menu, retain the clicked
   pane's exact terminal and machine. Revalidate that binding at activation;
   never replace it with the subsequently focused pane. Use the normal
   provisional-tab start flow. Keep the active source terminal alive.
2. Require machine ownership before lookup. Check a running non-helper,
   its starter still trusted as an owner, a private source session, a
   live holder and a usable folder. On the blocking pool resolve the
   existing bound foreground report, require its process identity and
   foreground group still match, and validate the folder and UUID.
   Recheck the source before launching. Refuse a changed or missing
   source. No request carries the private ID back to the app.
3. Launch the installed program directly with fixed arguments.
   Codex receives fork and the source UUID. Claude Code receives
   --resume UUID --fork-session. No native fork is offered for agy.
   The new agent owns its new identifier. Recognise a fork launch as
   unidentified until a hook reports its own chat, so recovery never
   resumes the parent based on this command line.
4. Apply the ordinary new-session answer to the provisional tab. A
   refusal closes the pending tab and reports the reason. No success
   claim about agent login or saved history. The agent explains such
   errors in its own pane.

## Failure and verification

A lost answer never triggers a retry. A per-attempt dispatch marker makes every
failure after holder enqueue uncertain, including lost acknowledgement and
record-settling failure; cleanup is not proof that no child ran. Pre-enqueue
validation failures remain useful refusals. Two deliberate requests may
produce two independent forks. A client cannot force a resume, give a
command or launch in another person's shared session. A disconnect,
handover or failed disk write follows existing new-session rules,
including abandonment of pending starts. The fork starts privately
even if sharing begins after validation. A stopped or stale agent
must not be guessed from an earlier process.

Use synthetic private sessions with a stand-in agent for S-182. Assert
the native argv, same folder and a distinct destination, refusal for
unknown IDs, stale observations, helpers or shared sources, an older
peer and unsupported tools. Check the source stays live and the target
does not reserve its ID. Test the action, capability, codec and call
at their boundaries.

### Checked launch commitment

Acquire `trust.changing` before the last blocking source recheck, not after
it: the same foreground process may report a different UUID while waiting
for that guard. Retain the guard through synchronous holder enqueue. Check
current caller and starter authority before taking `sessions`, then check
the exact terminal object, holder, launch and private session under
`sessions`. Release `sessions` before enqueue because the lost-spawn test
hook reenters it. No await separates the final checks from enqueue.

The lock order matches trust mutations: `trust.changing`, short
`changing_keys` access, identity access, then `sessions`. Never acquire
identity or `changing_keys` while holding `sessions`; never keep a standard
mutex guard across an await. The final source check is the authorization
commitment. Later removal or sharing cannot revoke an already committed
start; holder process and directory checks still apply before spawn.

Capture an open directory descriptor with its device/inode identity. Keep
that descriptor pinned by the pending holder reply even if the requesting
future is canceled. The holder opens and compares the expected directory,
then uses `fstat`, `fchdir` and a final absolute-path `stat` in the child.
Missing, unlinked or replaced folders refuse without home fallback. The
descriptor prevents a replacement path from redirecting the child's cwd;
no portable promise freezes the namespace through exec. Holder-link loss
ends the pending pin, so the holder must acquire its own descriptor before
performing those checks. Search-only directories remain valid.

Independent source review accepted this descriptor mechanism with the
pending-reply lifetime requirement. A synchronized regression reproduced a
UUID change while waiting for trust; the full source recheck now runs after
that wait. Linux descriptor tests are distinct from macOS interoperability,
which requires its own host run.

## Review

S-150 and S-182 run Rust stand-ins under agent names in the scratch
machine's executable search path. They report synthetic chat IDs through
the local hook and expose argv, current folder and input counts for checks.

Independent review, 2026-12-20. Keep the source UUID out of the
command shown and recorded. Never recover the fork with its parent ID,
even on a matching report. Use strict folder handling and check source
identity and ownership after any blocking lookup.

## Reviewed build detail

The existing private active observation's required `agent` is a string for
ordinary starts and an object containing `name` and `fork_parent` for native
forks. The old reader requires a string, so it rejects a fork observation
and falls back to a shell instead of accepting an excluded parent from a
hook. Native fork argv supplies the exclusion, never the active chat ID.
The matching hook's UUID is accepted only when its normalized value differs
from that parent; recovery and live lookup apply the same rule and reject
malformed exclusions. Ordinary observations retain their existing meaning.
No parent UUID enters
listings, session records, history or errors: the shared command-display
function redacts native fork commands before those records are made.

Live lookup binds the observation to the terminal's program session,
foreground group, process start and executable image, reads the actual
foreground folder, and checks them again after lookup. Before launching,
the request rechecks current caller/starter ownership, terminal identity,
private session, live holder, source process and effective chat ID after
each holder selection and pending-start write, immediately before sending
the actual spawn. A stable ID must name a terminal, never a singleton
session. Folder identity is checked against the process's actual cwd so a
deleted path recreated for another directory is refused. The existing strict-folder
spawn mode is also used for native fork commands, so a disappearing folder
fails instead of opening elsewhere. The ordinary private start lifecycle
handles persistence and abandonment.

The exclusion belongs to the fork's launch lineage, not just its first
argv. `saved` returns it alongside a distinct child ID. Kept-chat recovery
passes it to the new holder launch in an internal spawn-only environment
entry (like strict-folder mode), stripped before the agent starts. The
holder keeps this exclusion with that launch's observation writer and
always writes the required object representation, including after a
foreground change. A native fork derives the same lineage directly from
its fixed argv. These starts use the current daemon build's holder, as all
new starts do. The parent is never a public conversation reservation.
After any number of child recoveries, a hook repeating the excluded parent
is still rejected, including when the source has ended. Without a known
distinct child, a fork lineage refuses chat recovery and uses the existing
shell fallback; it never opens a picker. Ordinary non-fork recovery keeps
its existing behavior. A malformed lineage record cannot be downgraded
into an ordinary observation.

Independent detail review caught the downgrade risk of an optional field;
the required agent object's shape makes old readers fail closed. Tests
exercise old-reader decoding, parent/child/parent reports and mixed-case
UUIDs, alongside ordinary-record compatibility. Recovery tests stop the
source first and cross at least two holder launches/new tokens, checking
that only the child recovers and that parent hooks never become resumes.
