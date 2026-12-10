# Design T9d.1: Every version reset to 1

Gate: [M9d](../gates/M9d.md) · Status: **Replaced** (2026-12-09) by
[versioning.md](versioning.md); built and set aside, kept as the record.

Written before the task's first line of code, reviewed by someone who didn't
write it, and kept true as the task is built: a fix that needs a new
mechanism changes this file first (`docs/stage-gates.md`, step 4).
When the task is built, what users and other agents need moves into the
docs it describes, and this file stays as the record of why.

Two parts, kept apart in the code so the second can be deleted whole in
the next release (gate Q7):

- **The reset.** Version 1 of each protocol and file is exactly what
  0.1.1 speaks and writes at its newest. Every path for an older peer or
  file is deleted: the shapes "of the other side" for versions before 1,
  every version a feature arrived in, the numbers that are no version,
  the restart bridges. The protocol's own rule stays (gate, Open during
  build 3): every client version is let in; the connection keeps the
  version its client said; a field appended later is left out for an
  older peer by the shape mechanism, which stays with no field in it;
  and every later version adds a capability, since the Welcome carries
  no version.
- **The crossing.** What lets 0.1.1 and the reset release work together
  for one release (Open during build 2) and a 0.1.1 machine take it by a
  forced hand-over (Open during build 1). It lives in one module of each
  crate it touches, named `crossing`, and nothing outside those modules
  names 0.1.1's numbers: client protocol 39, holder revision 9
  (generation 1), daemon state format 15, history format 2, pairing
  version 3, and the app's layout format 3. The crates with one:
  `yori-proto` (the hello's 39, the holder hello's 9), `yori-net`
  (pairing's 3), the daemon (its files), `yori` (the restart), the app
  (its layout file).

The release and its crates are 0.1.2 (gate Q3, Open during build 4):
`yori-proto` loses its version constants in a patch release, which only
Yori's app uses, its lock moving with each joint release.

## Promises

1. Outside the `crossing` modules every version this repository knows is
   1, and no code branches on a peer's version or a file's format.
2. The bytes of every message and file at version 1 are 0.1.1's at its
   newest: no enum variant is removed or reordered, no field dropped.
3. A reset build says 0.1.1's numbers on the wire (hello 39, holder
   revision 9, pairing version 3) and takes both those and 1 as version
   1, so a 0.1.1 machine and a reset machine work together in every
   direction: a client of either with a daemon of either, pairing and
   joining, the app's Update and its follow-up.
4. On a machine running 0.1.1, `yori update` (from the command line, the
   daemon's Update, or the app's), and `yori connect` to it, install the
   reset release with no `--force` from the person: the reset `yori
   restart` asks the 0.1.1 daemon for a forced hand-over, and only a
   0.1.1 daemon is ever forced.
5. After that, the machine has every session (names, members, roles,
   invites, history, chats), its settings, its device key and trust store,
   and every terminal running, with its screen as it was (a hand-over,
   not a stop).
6. A holder 0.1.1's daemon spoke to (revision 9, or an older revision
   still running from an earlier build) is spoken to exactly as 0.1.1's
   daemon spoke to it, for as long as its terminals live.
7. On its first start the reset daemon rewrites every state file and
   screen it read at a 0.1.1 number, and every history and typing file
   read at 2, at 1 before it serves, so no file keeps 0.1.1's number into
   the next release.
8. Going back to 0.1.1 is not supported, and the release notes and
   `docs/architecture.md` ("Persistence") say so.

## State

- **`state/restart.state`, `terminals.state`, `sessions.state`:** a
  big-endian `u32` format, then postcard, as today, written at 1. Read at
  1; the crossing reads 15 as 1 (promise 2 makes their layouts one), and
  keeps today's readers of the formats below 15 for this one release
  (0.1.1 writes 15 on every change and every hand-over, but a file it
  never rewrote may be older). Any other number is left alone and never
  written over, as a newer file is today. `restart.state` is rewritten or
  removed at start already (`adopt_on_start`).
- **Screens of exited terminals** (`state/screens/*.screen`): each was
  written once, at its build's format. The crossing reads any from 1 to
  15 (the body is a redraw, never changed) and rewrites each at 1.
- **History (`yorihist`):** written at format 1. Read at 1; the crossing
  reads 2 as 1. 0.1.1 loads every history file at start and rewrites an
  older one at 2, so a 0.1.1 machine has none older; one of the old shape
  fails to decode in the new one (its last fields are missing) and is set
  aside as unreadable, never misread.
- **The first start's rewrite (promise 7):** in `Daemon::start`, after
  the holders are adopted and before it returns (the daemon serves only
  after): each state file and screen read at a 0.1.1 number is written at
  1 by the existing atomic writes. History and typing files read at 2 go
  to the history writer as "older", which rewrites them whole, as today;
  the start waits for the writer to finish them before it returns.
- **Daemon, in memory:** nothing new. Every holder is told revision 9.
- **Pairing, client crate, `yori`:** no new state.

## Messages

No message changes its bytes (promise 2). What changes is the numbers
said and what each side concludes:

- **Client hello.** Every client of this build (the command line, the
  client crate, the scenario harness) says 39, from one constant in
  `yori-proto`'s crossing. A reset daemon lets in any version, as today,
  and keeps the version said, 39 read as 1; with no field gated yet, every
  client gets version 1's shape. A 0.1.1 daemon serves a reset client
  (39) in full, which is version 1's shape. A client older than 39 is
  served version 1's shape without notice (2 to 38 now name later
  versions).
- **Welcome.** The capabilities list stays, as today (the rule kept).
  Every check of a capability stays with it (`in-place`, `release`,
  `history`, and the rest), each covered by a test.
- **Holder hello.** The daemon says revision 9 to every holder, by a
  crossing constructor apart from the holder's own hello (which says 1).
  A 0.1.1 holder speaks the smaller of the two, 9, as under 0.1.1; a
  reset holder speaks 1, and with no branch on the number on either side,
  behaves the same. The holder-revision branches go from the holder. On
  the daemon's side, a holder that says a revision below 9 (one started
  by a build before 0.1.1 and still running under it) is spoken to as
  0.1.1 spoke to it: its handling of revisions 1 to 8 moves into the
  daemon's `crossing`, the only place the link asks a holder's revision. `BuildInfo` says holder revision 1 and state
  format 1: only the holder hello says 9.
- **Pairing.** A reset machine says pairing version 3 and accepts 3 and
  1, so pairing and joining work both ways with 0.1.1; the refusal of any
  other version names the side to update by `yori-net`'s crossing, not by
  comparing with 1.
- **Hand-over.** `version::refusal` compares a successor's holder
  revision and state format with its own, now 1 and 1, as today. The
  reset `yori restart` reaches a 0.1.1 daemon at hello 39 and sends the
  `Handover` or `HandoverInPlace` that 0.1.1 reads, with `force`. The
  reset binary takes 0.1.1's in-place exec as it is (`daemon --service
  --in-place lock=…,socket=…,core=… --installed <exe>`).

## Transitions

**A 0.1.1 machine updates (promise 4).** 0.1.1's `yori update` fetches
and checks the reset release, then runs its `yori restart --check` and,
once installed, its `yori restart`:

1. The reset `yori restart` connects at hello 39 and asks for the
   daemon's `Status`.
2. If its build says generation 1, holder revision 9 and state format 15,
   all three (0.1.1), it is a crossing: `--check` reports that it will
   cross over by a forced hand-over and exits 0; otherwise it asks with
   `force` set. Force skips every check 0.1.1 makes, so nothing else is
   ever forced: any other daemon is asked without force, as today, and a
   refusal from one older than 0.1.1 points to the migration script
   instead of `--force`.
3. The 0.1.1 daemon hands over as it always has: in place when a service
   started it, else to a new process. The reset daemon adopts every
   holder, reads the sealed state through the crossing, rewrites the
   files at 1 (promise 7), and serves.

`yori connect` to a 0.1.1 server copies the reset build there and runs
its `yori restart`, so it takes the same path. 0.1.1's app follows the
update by `LastUpdate` on the same machine, which the reset daemon
answers (promise 3), so it reports success and asks to reopen Yori.

## How it fails

- **Killed during the hand-over:** as any hand-over today: the old
  daemon keeps running until the new one has taken the holders.
- **Killed during the first start's rewrite:** each write is a temp file,
  fsync and rename; a file is at its old number or at 1, both read, and
  the next start rewrites what is left.
- **A crossing file fails to decode:** set aside as `.corrupt-<secs>`,
  as today. Proven not to happen with a real 0.1.1's files by S-139.
- **No daemon running at the update:** `yori restart` says so, and the
  next daemon starts cold on 0.1.1's files, read through the crossing.
- **Two updates at once:** as today.
- **A hostile peer:** nothing new is read from the network.
- **An older version than 0.1.1** (0.1.0 and 0.4.39 speak 39 too and
  write format 15): treated as 0.1.1. An older daemon is never forced.
- **The next release** deletes the crossing whole (gate, Open during
  build 7), the hello's 39 and pairing's 3 included: its gate requires
  every machine and every app past 0.1.2 first, since it takes a 0.1.2
  client or machine for a newer one. It says 1 to holders. A 0.1.1 holder still alive
  then would be told 1 and skip what the daemon waits for, so its
  terminals become unreachable: the next release's gate requires that no
  holder of version 0.1.1 or older is alive on any machine (`yori
  holders` lists each holder's version), or keeps saying 9.
- **Going back to 0.1.1:** it reads the format-1 `sessions.state` as "no
  build wrote it" and moves it aside, and may misread `terminals.state`.
  Not supported (promise 8).

## Tests and scenarios

- **S-139 (new):** a machine on released 0.1.1 (pinned, not the latest)
  with a session, a member, history and a running terminal takes this
  build by `yori update`, run twice: its daemon started as a service (the
  in-place exec) and not. Afterwards everything is there, the screen
  exact, every file at 1. Proves promises 4 to 7.
- **S-140 (new):** a 0.1.1 machine and this build's pair, join each
  other's session and attach both ways. Proves promise 3.
- The harness's client says the crossing's 39 and so reaches a released
  0.1.1 daemon as it is; S-138's released run needs nothing else.
- Unit tests: each holder revision from 1 to 9 adopted and spoken to as
  0.1.1 spoke to it, each crossing reader, the rewrite at start, the restart's
  crossing decision (forced only on all three numbers), the in-place
  exec's arguments, and that nothing outside `crossing` names 0.1.1's
  numbers.

## The app's part

The app repository's own state file (`layout.json`, version 3) is reset
too (the gate's Open during build 5): written at 1, read at 1. Its
`crossing` reads 3 as 1, 2 as one window, and a file at 1 whose `tabs`
are not empty as 0.1.1's part 1 (0.1.1 writes 1 while part-1 tabs
remain); the app saves once at launch whenever it read anything but the
new 1. The app takes the 0.1.2 crates and drops its test of every
protocol version. Its repository's roadmap and gate carry that part.

## Review

2026-12-08, a reviewer who didn't write it, against the code. Seventeen
findings, on the first draft; this second draft follows the owner's
answers to the questions they raised (the gate's Open during build, 1 to 4).
The ones that change it:

- **A forced hand-over crosses with less and keeps more.** 0.1.1 skips
  its refusal under `force` (`daemon/src/handover.rs`), and its
  `Status`, `Handover` and `HandoverInPlace` bytes at 39 are the
  reset's. A reset `yori restart` saying hello 39 and asking with force
  keeps screens exactly, restarts a service daemon in place, leaves the
  0.1.1 updater a child as 0.1.1 expects, and needs no stop, start or
  `setsid` (which fails for a process-group leader). Changes gate Q4.
- **Refusing 0.1.1 clients breaks 0.1.1's own Update.** The 0.1.1 app
  and `yori update --on` follow an update by polling `LastUpdate` on the
  machine; a reset daemon refusing hello 39 makes them report failure
  after a crossing that worked. Encoding at the newest version is
  byte-identical to no shape logic, so a reset daemon can let hello 39
  in as 1, and a reset client saying 39 is served by 0.1.1 in full:
  the two releases then work together. Changes gate Q5.
- **Every version let in, and capabilities, are the protocol's rule**
  (`docs/protocol.md`, "Rules for changing the protocol"); "only 1 is
  let in" and "any capability means 0.1.1" would drop it and misread
  every post-launch version. Recognise 0.1.1's exact numbers only.
- **Files must be rewritten at start, not at the first save:**
  `terminals.state` and `sessions.state` are written only on a change,
  so a quiet machine would keep format 15 for the next release, which
  reads it as newer and never writes it.
- **History needs no new magic:** 0.1.1 loads every history file at
  start and rewrites an older one at format 2, and an entry of the old
  shape fails to decode in the new one, never misreads.
- **0.1.1 holders outlive the crossing:** a holder told revision 1 by
  the next release skips `StartedFolders` and its terminals become
  unreachable. The next release's gate must require no revision-9
  holder alive (`yori holders` lists it), or 0.1.2 keeps saying 9.
- **The published crates:** removing the `*_SINCE` constants breaks
  `yori-proto`'s API, which the app takes at `"0.1"`; a 0.1.2 that
  breaks 0.1.x users goes against semver.
- Also: every capability check must go with the list or features vanish
  (`"in-place"`, `"release"`, `"history"`); holder-revision branches go
  on both sides at once; the harness needs the crossing too (S-138's
  released run, S-139's setup on 0.1.1); the app's own state file is at
  version 3; a glossary entry for the crossing; the docs the gate lists.

**Second review**, 2026-12-08, on the second draft: eleven findings, no
blocker, each folded in above. Force only on 0.1.1's three numbers
together. The shape mechanism and the connection's version kept, empty,
for the rule the owner kept, and 39 read as 1 while 0.1.2 clients live.
Screens at any format, and older state formats, read by the crossing. The
app's layout file's formats 1, 2 and 3. S-139 in place and not, and the
in-place exec's arguments. The holder hello's 9 apart from `BuildInfo`.
Pairing's crossing in `yori-net`. History rewritten by its writer, after
serving begins. Clients older than 39.

**Code review**, 2026-12-08, of the built change: bytes and the kept
branches confirmed. Holders below revision 9 would be lost (now kept,
the owner's answer); history must be rewritten before serving, not after
(the start waits for the history writer); the next release can't keep
hello 39 working once the crossing goes (the owner's answer: it goes
whole, every machine and app past 0.1.2 first); the restart's crossing
words and tests naming 0.1.1's numbers move into the crossing modules.
