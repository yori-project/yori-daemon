# Gate M9d: Versioning and compatibility

Status: **Done** (2026-12-11)
Owner sign-off: Matthew Hammond, 2026-12-08 (locked), 2026-12-11 (done)

See [../stage-gates.md](../stage-gates.md) for how gates work.

## Goal

Yori goes to its first release with a versioning flow built for fast
releases: messages and binary files in Protocol Buffers, so an additive
change needs no version; capabilities for behaviour; a protocol major
chosen at connection for the rare incompatible change; and one promise,
that every release of a protocol major works with every other, files
included, going forward and back. 0.1.1's protocol is the major before:
the owner's machines on 0.1.1 update the normal way and keep their
settings, sessions, history and running terminals. (Until 2026-12-09 this
gate reset every version to 1; Changes to locked answers.)

## In scope

- Roadmap tasks: T9d.1, versioning and compatibility; T9d.2, 0.1.3, what
  0.1.2's crates didn't carry for the app (rows 27 to 31 of Open during
  build).

## Explicitly out

- The rest of M9 (packaging, the security review, Windows' input matrix,
  performance budgets): their own gate.
- Going back from 0.1.2 to 0.1.1 once 0.1.2 has rewritten the files (Q6).

## Questions

### Q1. What is reset?

- **Proposal:** the client protocol (`PROTOCOL_VERSION`, every version a
  feature arrived in, the numbers that are no version, the restart
  bridges for daemons from before holders), the holder protocol's
  revision, the daemon's state files (`restart`, `terminals`, `sessions`
  and screens), the history file, and the pairing exchange's version.
  Each becomes 1, meaning exactly today's newest, and every path for an
  older peer or file is deleted.
- **Alternatives:** A) renumber without deleting the old paths (keeps the
  code the reset exists to remove).
- **Owner's answer:** as proposed: the roadmap's "reset the client
  protocol, holder protocol and state-file versions to 1 for the first
  release; no versioning before launch".
- **Proven by:** the workspace's tests at version 1; S-139.
- **Changed 2026-12-09:** not reset to 1; the versioning flow instead,
  with 0.1.1's protocol as the major before. See Changes to locked answers
  (Q1).

### Q2. How do the owner's machines on 0.1.1 cross over?

- **Proposal:** keep everything: the reset release reads 0.1.1's state
  and history files and adopts 0.1.1's running holders once, then writes
  version 1.
- **Alternatives:** A) a fresh start: every terminal ended first,
  sessions and history lost (keys and trust kept).
- **Owner's answer:** keep everything.
- **Proven by:** S-139.
- **Changed 2026-12-09:** the answer stands (keep everything), but files
  are written in each kind's next number, not 1, and 0.1.1's holders are
  spoken to until they drain. See Changes to locked answers (Q1, Q4).

### Q3. Which release number?

- **Proposal:** 0.2.0, since 0.1.x and the reset release can't talk.
- **Alternatives:** A) 0.1.2.
- **Owner's answer:** 0.1.2.
- **Proven by:** the release's own version check.

### Q4. How does a 0.1.1 machine install it?

0.1.1's hand-over check refuses any build whose holder revision or state
format is lower than its own, which the reset makes them.

- **Proposal:** the normal update: the reset release's `yori restart`
  recognises a daemon from before the reset and crosses over by stopping
  it and starting its own daemon, the way that machine starts it, instead
  of asking for a hand-over. `yori update`, the app's Update and `yori
  connect` then work unchanged. Screens are rebuilt from what the holders
  kept, once.
- **Alternatives:** A) the migration script only; on 0.1.1, `yori
  update` and Update fail with the hand-over refusal.
- **Owner's answer:** the normal update.
- **Proven by:** S-139.

### Q5. What happens when a machine on the reset release meets one on 0.1.1?

- **Proposal:** it says so plainly: a peer from before the reset (a
  pairing or join at the old pairing version, a client or daemon at the
  old client protocol) is refused with a message naming the machine to
  update, instead of a pairing refusal blaming the wrong side or an app
  that quietly lacks chat and update notices.
- **Alternatives:** A) no code for it; mixed pairs misbehave until every
  machine has moved.
- **Owner's answer:** say so plainly.
- **Proven by:** S-140.
- **Changed 2026-12-09:** 0.1.1 and 0.1.2 work together, with no refusals,
  until the next protocol major. See Changes to locked answers (Q5, Q1).

### Q6. Is going back to 0.1.1 supported?

- **Proposal:** no, and the release notes and the docs say so: 0.1.1
  would misread version-1 files. A failed crossing is fixed forward.
- **Alternatives:** A) the reset release copies 0.1.1's files aside
  before rewriting them, for a manual rollback.
- **Owner's answer:** no rollback, said plainly.
- **Proven by:** the release notes and `docs/architecture.md`,
  "Persistence".

### Q7. When does the crossing code go?

The crossing code: reading 0.1.1's file numbers, speaking to 0.1.1's
holders, the crossover in `yori restart`, and recognising a peer from
before the reset.

- **Proposal:** in the first release after the reset release, once the
  owner confirms every machine runs it.
- **Alternatives:** A) kept until the first public announcement.
- **Owner's answer:** the next release.
- **Proven by:** that release's own gate task; S-139 and S-140 go with it.
- **Changed 2026-12-09:** the crossing code goes in the release after the
  next protocol major, not the next release. See Changes to locked answers
  (Q7).

## Acceptance

The stage is done when all of these hold:

- [x] T9d.1's design in `docs/designs/` reviewed before it was built (signed off 2026-12-09)
- [x] The workspace's tests, and every scenario, pass under the versioning flow
  (at sign-off, 2026-12-11: the daemon's `just check` on 0.1.3, 3414
  passed, and its scenarios on 8cf14ee, 69 of 69; the app's `just check`
  on 4ab00de, 956 passed, its scenarios 51 of 51 and its smoke on X11 and
  Wayland. S-120 passed with the cached 0.1.3 build made executable by
  hand: the harness ran a fetched build it hadn't made executable, fixed
  for the next release)
- [x] Scenarios: S-139 (0.1.1 updates and keeps everything) and S-140
  (0.1.1 and 0.1.2 work together) pass (2 and 5 runs, in the sign-off run
  above)
- [x] The schema check fails a change that isn't additive within a major
  (its tests: a field removed, renumbered, retyped, relabelled or moved
  into a oneof, a message, enum or oneof removed, a capability removed or
  moved; and the release workflow's check against the last release's
  baseline, which 0.1.3 passed against 0.1.2's)
- [x] Docs updated: `docs/protocol.md`, `docs/architecture.md`,
  `docs/decisions.md` (D5), `docs/command-line.md`, `docs/sessions.md`
  (the docs' last pass, T9d.1m, and 0.1.3's own)
- [x] Owner demo: the owner's machines on 0.1.1 take 0.1.2 by Update,
  each keeping its sessions and running terminals (they took 0.1.3, the
  latest by then, by Update on 2026-12-11; signed off the same day)

## Open during build

Questions found while building. Each one blocks the work that depends on it.
The recommendation is the right option, never the built one
([../stage-gates.md](../stage-gates.md), "What a good recommendation
looks like"); what was built while waiting goes in its own column.

| # | Question | Options and recommendation | Built meanwhile | Raised by / date | Owner's answer |
|---|---|---|---|---|---|
| 1 | Q4 asks for the crossing by stop and start. A forced hand-over (0.1.1 skips its refusal under force; its hand-over bytes are the reset's) keeps screens exactly, restarts a service daemon in place, and needs no stop, start or `setsid`. | Recommended: the forced hand-over. Or: stop and start, as locked. | nothing | design review, 2026-12-08 | The forced hand-over (2026-12-08). |
| 2 | Q5 asks for 0.1.1 peers to be refused plainly. Refusing 0.1.1 clients makes 0.1.1's app report a failed update after a crossing that worked. Since the bytes are the same, the reset release can say 0.1.1's numbers (client 39, holder 9, pairing 3) and let in both those and 1, so the two releases work together. | Recommended: work together for this release, no refusals. Or: refuse plainly, as locked, with Update showing a failure. | nothing | design review, 2026-12-08 | Work together for this release (2026-12-08). |
| 3 | After the reset, is every version still let in, with features found by the daemon's capabilities (`docs/protocol.md`'s rule), or is only 1 let in? | Recommended: keep the rule; it is how the protocol grows after launch. | nothing | design review, 2026-12-08 | Keep the rule (2026-12-08). |
| 4 | Removing the `*_SINCE` constants breaks the published `yori-proto`'s API; a 0.1.2 crate that breaks 0.1.x users goes against semver. | Recommended: the release and its crates are 0.2.0. Or: 0.1.2 anyway (only the app uses them, its lock moves with it). | nothing | design review, 2026-12-08 | 0.1.2 anyway (2026-12-08). |
| 5 | The app repository's own state file is at version 3: in this gate's "every state file"? | Recommended: in, as the app's part of T9d.1, read at 3 once as 1 by the same one-release crossing. | nothing | design review, 2026-12-08 | In (2026-12-08). |
| 6 | Holders started before revision 9 still run under 0.1.1's daemon, which speaks their revision; the reset daemon speaks only 9's, so their terminals would be unreachable after the crossing. | Recommended: the crossing keeps 0.1.1's daemon-side handling of revisions 1 to 8 for this release, so every running terminal is kept (Q2). Or: `yori restart` refuses the crossing while one runs, naming its terminals. | nothing | code review, 2026-12-08 | Keep speaking to them (2026-12-09). |
| 7 | A later daemon that no longer reads hello 39 and pairing 3 as 1 takes a 0.1.2 client or machine for a newer one. Can the next release delete the crossing whole (Q7)? | Recommended: keep reading those two numbers as 1 until no 0.1.2 machine or app is left. Or: delete it all; a 0.1.2 machine or app updates before it talks to the next release. | nothing | code review, 2026-12-08 | Delete it all with the next release (2026-12-09): its gate requires every machine and app past 0.1.2 first. |
| 8 | The schema check can't tell a file's top message, where field 1 must be `repeated string required`. | Recommended: a message option `(yori.file) = "<kind>"` on each file's top message, the one place each file kind's name lives. Or: list them in the tool's config. | nothing | T9d.1b's build, 2026-12-09 | The option in the schema (2026-12-09). |
| 9 | Should a release's tag be refused when its committed schema baseline isn't its own schemas? | Recommended: yes, a step in the release workflow, so a forgotten baseline never loosens the next release's check. Or: the release steps alone. | nothing | T9d.1b's build, 2026-12-09 | Yes (2026-12-09). |
| 10 | `yori-schema` must be published before the relay's task can pin it, and a new crate's first publish needs the owner's token. | Recommended: the owner publishes it by hand at 0.1.1 once its task merges; then its trusted publisher is set up and required. Or: a version line of its own. | nothing | T9d.1b's build, 2026-12-09 | 0.1.1, by hand (2026-12-09). |
| 11 | The history file is a header then entries written one by one; the schema check refuses a file-schema message nothing holds that isn't a file's top message. How is such a record marked? | Recommended: a message option `(yori.record) = "<kind>"`, exempt from the held rule. Or: a wrapper message never written. | nothing | T9d.1b's build, 2026-12-09 | The record option (2026-12-09); built with the keeping helpers, where the schema check's file rules are. |
| 12 | The `Majors` answer, sent when two ends share no protocol major, can be asked for by anyone before a key is proved. Should it name the listener's release? | Recommended: no, the release is sent empty, over the network and by the relay; the majors are enough to name the side to update. Or: the release, which helps tell machines or relays apart. | nothing | the relay design's review, 2026-12-09 | No: majors only, the release empty (2026-12-09). |
| 13 | A history file is only appended to; a new kind of entry needs a required feature, so an older release then reads none of the history. May records grow like keyed list items? | Recommended: yes; an older release skips a record it can't understand and copies its bytes, still reading the rest; a kind older releases mustn't ignore is still marked required. Or: the strict rule. | nothing | T9d.1i0's build and review, 2026-12-09 | Records may grow (2026-12-09). |
| 14 | "An unset `oneof` beside unknown fields is read-only" misfires after any plain addition, and the rewrite silently drops the release's own change. How is it fixed? | Recommended: read-only only inside keyed list items, map values and records, where it is exact; a `oneof` has its message to itself; a rewrite never drops a change silently. Or: refuse a `oneof` directly in a top message (leaves nested messages frozen). | nothing | T9d.1i0's build and review, 2026-12-09 | Narrow the rule, as recommended (2026-12-09). |
| 15 | A text file's unknown number beyond 64 bits comes back rounded, and a float can be off in its last bit. How is exactness held? | Recommended: integers within 64 bits in text files (a rule for review), and exact float reading; only a hand-written out-of-range number would round. Or: arbitrary precision in the JSON library, changing number handling in every crate. | nothing | T9d.1i0's fix round, 2026-12-09 | The 64-bit rule and exact floats (2026-12-09). |
| 16 | How does a record's required feature reach its file's header? | The record writer returns its features with its bytes, worked out by the body's rule, and the kind adds them to `required`; follows row 13's answer that a record kind older releases mustn't ignore is still marked required. | nothing | T9d.1i0's fix round, 2026-12-09 | Follows row 13 (2026-12-09). |
| 17 | A file left alone, or items kept but not understood (a later release's tab, pin or entry), are only in the daemon's log; the design says they are said to the owner's clients too, and no message carries them. | Recommended: a protocol addition in major 1: the daemon's status names each file kind it left alone and why (a newer major, or the features it lacks), and `Structure` and `Pins` say how many items are kept unseen, so the app and `yori` show them. Built with the client-message tasks. Or: the log only, until a later release. | the log | T9d.1i1 and T9d.1i3's builds, 2026-12-09 | In the protocol (2026-12-09). |
| 18 | The file tasks' schemas live in the crate that owns each kind but share the package `yori.files.m1`, so two kinds' message names can clash, and names can't change once released. | Recommended: only a file's top message and its records sit at the package's top level; every other message is nested inside the one that uses it, and the schema check refuses any other top-level message in a file schema. Or: prefix names with their kind, by convention. | nothing | T9d.1i1 and T9d.1i2's builds, 2026-12-09 | Nest inside each file (2026-12-09). |
| 19 | A release keeps an item it doesn't understand whole, then writes its own item at the same key (a terminal's fresh status, a device's new report): the write is refused, so the file can't be written again until a release that understands the item runs. | Recommended: the fresh item replaces the kept one at that key, and the daemon logs that it did; a key names one fact and the newest wins. A kind that would lose a later release's richer item that way (a terminal a later release started) doesn't write at that key. Or: keep refusing. | nothing | T9d.1i1 and T9d.1i4's builds, 2026-12-09 | The fresh item replaces it, logged (2026-12-09). |
| 20 | A holder sends its whole list of terminals in one frame, at most 1 MiB; about 200 terminals with long folders pass it, and the holder's terminals can't then be reached. | Recommended: while holder major 1 is unreleased, the list goes in pieces, each within a frame and saying whether more follow; the daemon gathers them within its greeting's time and a bound on the whole (16 MiB), refusing and logging a holder past it. Or: cap a holder's terminals; or one frame, logged. | nothing | T9d.1f's fix round, 2026-12-09 | In pieces (2026-12-09). |
| 21 | While the sessions file is left alone, the daemon holds none of its sessions and answers a chat request for one "no such session"; clients take that as the end of their membership and let the chat go. | Recommended: while the sessions file can't be read, the daemon answers such a request that it waits (a later release's file), which every client of the major already waits on and lets nothing go. Or: a new refusal value; or leave it, in the release notes. | nothing | The chat-loss fix, 2026-12-10 | It waits (2026-12-10). |
| 22 | A damaged sessions file (one that can't be decoded, not a later release's) is moved aside; waiting on it protected its sessions' chats for one daemon lifetime only, and its wait reason made clients offer a drop that can't work. | Recommended: protect while the moved-aside copy is kept, with a new wait reason. Or: its sessions are ended at once, said in the log and status; or as built, documented. | nothing | The chat-loss fix's review, 2026-12-10 | Ended at once: the sessions a damaged file held end at that start (only those with running terminals come back), said in the log and status (2026-12-10). |
| 23 | The hand-over check refuses a successor for a file needing features it lacks, even one the running daemon already leaves alone, so after going back a rebuilt release can't take over. | Recommended: refuse only when the running daemon reads a file the successor wouldn't; a file both leave alone blocks nothing. Or: as the design says. | nothing | T9d.1h's review, 2026-12-10 | Only what it reads (2026-12-10). |
| 24 | The go-back refusal says "this machine runs 0.1.2", untrue from 0.1.3 on. | Recommended: name the release running. Or: keep the words fixed. | nothing | T9d.1h's review, 2026-12-10 | Name the running release (2026-12-10). |
| 25 | A terminal taken over without its record (the terminals file lost, damaged, or a later release's left alone) has no token the daemon knows, so a member's terminal reaches the daemon as the owner until it ends (0.1.1 too). | Recommended: while holder major 1 is unreleased, the holder says each terminal's token when the daemon takes its terminals over, and takeover rebuilds the record from it and the sessions file's starter. Or: an honest limit for 0.1.2, added later behind a capability. | nothing | The starter fix's review, 2026-12-10 | Add it now (2026-12-10). |
| 26 | A call presenting a token the daemon doesn't know is taken as the owner's: from a terminal whose holder hasn't answered after its record was lost, or a leftover process of a member's ended terminal once the daemon restarted or forgot it (after 4,096 more) (0.1.1 too). | Recommended: the daemon signs the tokens it makes; a token it made but doesn't know is refused, a foreign one (another home) is as now; ended terminals' tokens are kept across restarts. Cost: a leftover process of a terminal ended 4,096 terminals ago is refused, saying why, even an owner's. Or: after 0.1.2, the limits documented. | nothing | The starter fix's final review, 2026-12-10 | Close it now (2026-12-10). |
| 27 | Major 1's `Build` says a daemon's release and binary hash, not its commit or whether the release pipeline built it, so the app's machine card lost `(a1b2c3d, local build)`. | Recommended: add them to `Build` in 0.1.3, an addition within major 1. Or: the release alone. | nothing | the app's task, 2026-12-11 | Bring them back in 0.1.3 (2026-12-11). |
| 28 | The client crate has no call for row 17's files left alone and set aside, so the app can't show them; and the app shows nothing for chat items a later release replaced. | Recommended: release 0.1.2 as built, then 0.1.3: the daemon tells owners' clients the lists and each change, the client keeps them; the app shows both. Or: hold 0.1.2 for them. | nothing | the app's task, 2026-12-11 | 0.1.3 after 0.1.2 (2026-12-11). |
| 29 | The client's `Session.shared` and `role` are still `Option`, though every daemon able to connect says both. | Recommended: plain values in 0.1.3, the app's paths for `None` gone. | nothing | the app's task, 2026-12-11 | 0.1.3 after 0.1.2 (2026-12-11). |
| 30 | Rows 27 to 29 change the published crates' API in a patch release, as row 4 did. | Recommended: 0.1.3 anyway, as for 0.1.2. Or: 0.2.0. | nothing | 0.1.3's plan, 2026-12-11 | 0.1.3 anyway (2026-12-11). |
| 31 | The app's server scenario can't check that a server's daemon runs the build it was sent: the hash rule is in an unpublished crate, and no command says a binary's build id. | Recommended: publish the hash crate so the harness checks it. Or: `yori --version` says its build id and the harness compares it with `yori holders`; or leave it. | nothing | the app's task's review, 2026-12-11 | `yori --version` says its build id (2026-12-11). |

## Changes to locked answers

| Q | Was | Now | Date | Why |
|---|---|---|---|---|
| Q4 | The crossing stops the 0.1.1 daemon and starts the reset one. | The reset `yori restart` asks 0.1.1 for a forced hand-over. | 2026-12-08 | 0.1.1 skips its refusal under force and its hand-over bytes are the reset's: screens are kept exactly and a service daemon restarts in place (Open during build 1). |
| Q5 | A peer from before the reset is refused plainly. | For the reset release, 0.1.1 and it work together: it says 0.1.1's numbers and lets in both those and 1. | 2026-12-08 | Refusing 0.1.1 clients made 0.1.1's own Update report a failure after a crossing that worked (Open during build 2). |
| Q1 | Every version reset to 1, the old paths deleted. | The versioning flow (`designs/versioning.md`): Protocol Buffers, capabilities, a protocol major chosen at connection; 0.1.1's protocol is the major before, spoken until the next. Paths older than 0.1.1 are deleted. | 2026-12-09 | Renumbering to 1 collided with what 1 means to every peer alive, needing a forced hand-over, numbers said that differ from those meant, and a flag day; the owner asked for a flow that follows real standards and scales with fast releases. |
| Q4 | A forced hand-over. | 0.1.1 hands over normally: the new build speaks 0.1.1's holder revision and reads its state format. | 2026-12-09 | Follows from the change to Q1. |
| Q6 | Going back to 0.1.1 not supported. | Unchanged for 0.1.1; from 0.1.2 on, any release can go back to an earlier one of its protocol major. | 2026-12-09 | Follows from the change to Q1. |
| Q7 | The crossing code goes in the next release. | The legacy speaker and readers, and every capability's fallback, go in the release after the next protocol major, cut when the owner decides; compatibility follows the protocol major. | 2026-12-09 | The owner's answer: no window of time; the major is the promise. |
| Out | The relay protocol is out of scope. | In: the relay protocol follows the same flow (Protocol Buffers, a protocol major chosen at connection, the relay protocol of the deployed relay and 0.1.1's machines, `yori-relay-protocol` 0.1.0, as the major before), built in the relay's repository and the relay client. | 2026-12-09 | One rule for every Yori protocol. |
