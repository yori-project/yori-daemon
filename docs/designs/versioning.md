# Design T9d.1: Versioning and compatibility

Gate: [M9d](../gates/M9d.md) · Status: **Signed off** by the owner, 2026-12-09 (after reviews 1 and 2),
replacing [the reset to 1](versions-reset.md).

Written before the task's first line of code, reviewed by someone who didn't
write it, and kept true as the task is built (`docs/stage-gates.md`, step 4).
When it is built, what users and other agents need moves into
`docs/protocol.md`, `docs/architecture.md`, `docs/decisions.md` (D5),
`docs/command-line.md` and `docs/sessions.md`, and this file stays as the
record of why.

Its parts:

- this file: the promises, connections, hand-over, holders, how it fails
  and the tests;
- [versioning-files.md](versioning-files.md): every file Yori keeps, its
  number under the flow, and keeping what a release doesn't know;
- [versioning-wire.md](versioning-wire.md): wire types and Yori's own,
  mapping rules, generated code, the schema check, capabilities;
- [versioning-crossing.md](versioning-crossing.md): from 0.1.1: what legacy
  covers and what 0.1.2 keeps so 0.1.1 updates normally;
- [versioning-relay.md](versioning-relay.md): the relay protocol in the
  same flow;
- [versioning-build-order.md](versioning-build-order.md): the tasks and
  the publishing order.

## Why

Every change to the client protocol bumps one number for all of it (39 so
far), and since postcard is positional, every field appended later needs a
"shape" per peer version: 20 `*_SINCE` constants and 444 checks of a peer's
version in 60 files. The holder protocol (revision 9), the state files
(format 15), history (2), pairing (3) and the app's layout (3) bump the same
way. Nothing says how long an old peer is supported, so no compatibility
code can ever be deleted, and going back one release breaks the files.

The flow below makes an additive change free (no version, no shape, no
branch), puts every incompatible change behind one number chosen at
connection, the **protocol major**, and makes that number the whole
promise: releases of the same major work together, forward and back,
files included. New words for `docs/product.md` in the same change:
**protocol major**, **legacy** (the protocol major before major 1:
0.1.1's), **capability**, **file major**, **required feature**.

## Promises

1. **One major, one promise.** Every release of protocol major N works
   with every other release of N: clients with daemons, machines with
   machines (pairing, joining, moving, the network), daemons with holders,
   machines with relays, in both directions and in any order of updates.
2. **Files go forward and back.** A release reads every file a release of
   the same file major wrote. Rewriting it keeps every field, and every
   list item, it doesn't understand, byte for byte. A file that needs a
   feature the release lacks is left alone, never written over, and said.
   One exception: a hand-over writes `restart.state` as a new file even
   over one left alone, since it describes the terminals running now.
3. **An addition needs no version.** A new field, message, variant or
   capability changes no number, no shape and no branch on a version.
4. **The major is settled before the first message.** Over the network by
   the connection's application protocol name, on a local socket by a
   preamble. A peer with no major in common is told plainly which side to
   update, before any message.
5. **0.1.1 updates the normal way.** `yori update`, the app's Update and
   `yori connect` from a 0.1.2 machine take a 0.1.1 machine to 0.1.2, in place where its
   service restarts it, keeping its settings, sessions, history, screens and
   every running terminal, including those in holders older than
   revision 9.
6. **0.1.1 and 0.1.2 work together.** Apps, `yori`, machines, pairing,
   joining and the relay (the deployed one and the next), in both
   directions, until the next protocol major. The one exception: `yori
   connect` from a 0.1.1 machine to a 0.1.2 server, which would put 0.1.1
   there, is refused plainly (7).
7. **Going back to 0.1.1 is refused while a 0.1.2 daemon runs**
   (`yori restart`, `yori update`, `yori connect`), with `--force` too,
   naming the release to install instead. With no daemon running, nothing
   can refuse: a 0.1.1 installed by hand leaves the files of the next
   numbers alone, so it starts with no sessions and writes none of them,
   and it can't reach the 0.1.2 holders, whose terminals keep running;
   installing 0.1.2 again brings everything back. The release notes say
   exactly this.
8. **A hand-over that would lose something is refused**, naming it: while
   a running holder speaks a major the successor doesn't, or a file on disk
   is in a file major the successor doesn't read or needs a feature it
   lacks. A successor may be an earlier release of the major.
9. **Tools hold the rules.** `just check` fails a change to a schema that
   isn't an addition within its major, a removed capability within a
   major, and generated code that doesn't match its schema.
10. **Signed bytes are never encoded again.** A signature covers a fixed,
    hand-made layout or the bytes as they arrived, never a re-encoding.

## The model

**Release numbers** follow semantic versioning for people: a patch is
fixes and additions; a minor brings a new protocol major or anything a
person must know before updating. Crates follow it for their Rust API
(checked at release, [versioning-wire.md](versioning-wire.md)). 0.1.2 is
the owner's choice though `yori-proto`'s API changes in it.

**Protocol majors.** 0.1.1's protocols are **legacy**, numbered 0 where a
number is needed; 0.1.2 brings major 1. A release speaks its current major
and the one before. A new major is cut only when the owner decides, and it
is where compatibility code goes: the speaker and readers of the major
before, and every capability's fallback, are deleted in the release after
a new major ships. Each protocol (client, holder, pairing, moving, relay)
has its major; they move together when one moves, so a release has one
protocol major.

**Tagged encoding.** Every message and binary file body is Protocol
Buffers: fields numbered, never removed within a major nor reused; a reader
skips fields it doesn't know and defaults missing ones; enums are open and
a `oneof` may arrive unset.

**Capabilities** say what a peer can do, both ways: the client in its
hello, the daemon in its welcome, holder and daemon in theirs, each side of
pairing and the relay in theirs. New behaviour is used only where the
other side lists it. A capability is the only thing code branches on.

**File majors.** Each kind of file has its own number, continuing from
today's once ([versioning-files.md](versioning-files.md)).

## State

| What | Who holds it | Where | Bounded by, forgotten when |
|---|---|---|---|
| A connection's major | both ends | memory, settled at connect | the connection |
| The other side's capabilities | both ends | memory, from hello and welcome | the connection; at most 256 names of 64 bytes (the relay's: 16 of 32, to fit its frame) |
| A holder's major | daemon; the holder | its terminals' records (`terminals.state`), and `holders/<pid>.major` beside its socket, written by the holder before it listens; none means legacy | the holder |
| A file's major and required features | each file | its header and its body's first field | the file |
| Fields and list items not understood | the release that read the file | memory, beside what it loaded | the next write of that file writes them back; no larger than the file's own limit |
| Each release's schemas | the repository | `crates/proto/released/descriptors.binpb` | replaced at each release |
| Capabilities and the release each came in | the repository | `crates/proto/capabilities.toml` | removed only with a new major |
| Golden bytes of every message and file | the repository | `golden/<release>/` in the crate that owns each (`crates/proto/golden/<release>/` for the protocols' messages) | a major's go with it |

## Messages

### Settling the major

**Network (QUIC).** Each protocol's application protocol name carries the
major: `yori/1`, `yori-movable/1`, `yori-pair/1`, `yori-move/1`; legacy keeps
`yori`, `yori-movable`, `yori-pair`, `yori-move`. A listener lists them
newest major first, the movable name before the plain one within a major,
then a last name, `yori-majors`:

`yori-movable/1, yori/1, yori-movable, yori, yori-pair/1, yori-pair,
yori-move/1, yori-move, yori-majors`

The listener's order decides (the TLS library picks the first of its own
names the dialer offered), so the newest major both speak always wins with
no retry. A dialer offers the names of one purpose, newest first, then
`yori-majors`. A connection settled on `yori-majors` means no major in
common: the listener opens one unidirectional stream at once, sends one
frame on it, `Majors { lowest, highest, release }`, and closes once the
frame is acknowledged or when the handshake time runs out, whichever comes
first, so a lost packet is resent; it never waits on the dialer, and such
connections have a pool of their own (8 in all, 2 from one address), so a
stranger asking for them can't hold pairing's places. That frame's layout is frozen for every major, so any two
releases can read it: a big-endian `u32` length, `YORI`, the lowest and the
highest major as one byte each, a big-endian `u16` length and the release
in UTF-8 (at most 64 bytes). Over the network the release is always sent
empty, since anyone can ask for `yori-majors` before proving a key (owner,
2026-12-09): the majors are enough to name the side to update. The dialer
says "machine X speaks protocol majors 2 to 3; this one speaks 1: update
this machine" (or the other one). A
legacy listener never offers `yori-majors`; every release from 0.1.2 on
speaks legacy or a later major, so it never meets one with no name in
common until legacy is dropped. A moved connection keeps the major its
stream began in; `yori-move` itself settles the move protocol's major.

**Local socket (the daemon's and each major-1 holder's).** The connecting
side writes the preamble first: the four bytes `YORI` (`59 4F 52 49`), then
one byte, the lowest major it speaks of those after legacy, then one byte,
the highest. The answer is `YORI`, then one byte: the major chosen (the
highest both speak), after which that major's frames begin; or `YORI`, a
zero byte, a big-endian `u16` length and that many bytes of UTF-8 (at most
1024) saying which side to update, then the connection closes. Read as a
legacy frame's length, `YORI` is about 1.5 GB, past 0.1.1's 16 MiB limit:
a 0.1.1 daemon refuses it from those four bytes alone, logs "connection
ended" and closes without writing anything. A 0.1.1 daemon may also
write first: a legacy `Refused` greeting, before reading anything, to a
connection from a terminal whose starter has lost access. So a client that
speaks legacy reads **an answer that doesn't begin `YORI`, or none** (end
of file, a reset, or a broken pipe) as "a daemon of 0.1.1" and says its
legacy hello once, on a new connection, where it hears that refusal in
legacy if that was it. A daemon of this flow therefore always answers a preamble
before closing, a malformed one with a refusal. A daemon tells a preamble
from a legacy hello by those first four bytes: no legacy frame is
longer than 16 MiB, so its first byte is 0 or 1, never `Y`.

### Frames of major 1

Every protocol's frames are a big-endian `u32` length (the limits stay:
16 MiB for the client protocol, 1 MiB for holders), then one Protocol
Buffers message: the **envelope**.

- Client protocol: `ToDaemon { uint32 channel = 1; uint64 id = 2; oneof
  message { … } }` and `FromDaemon` alike. The channel and the request id
  sit outside the `oneof`, so a request whose message a daemon doesn't know
  (the `oneof` arrives unset) is still answered on its channel and id with
  `Unsupported { field }`, and the connection carries on, as today. The
  library doesn't say which field it skipped, so the daemon finds it by
  walking the envelope's tags once more, in one place. A client ignores an
  event it doesn't know.
- First frames: `Hello { name, capabilities }`; `Welcome { client_id,
  role, capabilities, build }` or `Refused { why }`. No hello carries a
  version number. Roles still come from the transport (D3).
- Holder protocol: `ToHolder { oneof … }`, `FromHolder { oneof … }`, first
  `HolderHello { release, build, pid, instance, capabilities }` each way.
- Pairing, joining and moving: their messages unchanged in meaning, in
  envelopes of their own, with no version field.

### The build, and asking for a hand-over

`BuildInfo`'s numbers go. A daemon's status says `Build { release, build }`
(release `0.1.2`, build the binary's hash, as today). A hand-over asks with:

`Handover { Successor successor; bool force; bool check }` (and
`HandoverInPlace` alike), where `Successor { release, build,
repeated uint32 protocol_majors, repeated uint32 holder_majors, repeated
FileReading files }` and `FileReading { kind, repeated uint32 majors,
repeated string features }`: everything a successor speaks and reads,
said by the successor's own `yori restart`. The running daemon checks it:

1. every running holder's major is among `holder_majors`, else refused,
   naming that holder's terminals ("end them first");
2. every file on disk that the running daemon reads is in a file major the
   successor lists for its kind, and needs no feature it doesn't list, else
   refused, naming the file; a file the running daemon itself leaves alone
   blocks nothing, and stays as it is for the release that wrote it;
3. nothing about release order: an earlier release of the major may take
   over (promise 1).

A holder running no terminals blocks nothing, since nothing is lost with
it, and neither does a damaged file, which the successor passes over as
this release does. Requests in major 1 are numbered from 1: the envelope
reads id 0 as none.

Text files and binary files are checked alike: a text file's `required`
list is its features (versioning-files.md).

`--force` is still accepted, because 0.1.1's updater passes it on, but
none of these refusals yields to it: each guards terminals or data that
would be lost. A daemon of 0.1.2 or later refuses every `Handover` that
arrives in legacy: only a release before 0.1.2 speaks it, and that one
can't read the files (promise 7).

### Interfaces between releases that aren't messages

- **The in-place exec's arguments**, which one release's image gives the
  next's: `daemon --service --in-place lock=<fd>,socket=<fd>,core=<n|unlimited>
  --installed <path>`. From 0.1.2 on, a key the image doesn't know in
  `--in-place` is ignored (0.1.1 refuses one), so a later release of the
  major may carry more; the flags themselves are frozen for the major.
- **Holder sockets** stay `holders/<pid>.sock` in every major: 0.1.1's
  `yori connect --uninstall`, run from another machine, and a daemon
  adopting holders on start both read the name as a pid. The major is in
  the records and `<pid>.major`, never the name.
- **Output and files read by another release**: [versioning-crossing.md](versioning-crossing.md).

## Transitions

1. **Connecting locally.** Preamble; answered major → Hello and Welcome in
   it. No answer and the client speaks legacy → a new connection, legacy
   hello 39 ([versioning-crossing.md](versioning-crossing.md)). Refused → the refusal's words,
   exit non-zero.
2. **Connecting over the network.** TLS settles the name; `yori-majors` →
   "update this machine" or "update that machine", never a retry.
3. **Updating from 0.1.1**: [versioning-crossing.md](versioning-crossing.md),
   "The update, step by step".
4. **Hand-over within major 1.** `yori restart` of the new build connects
   (1), sends `Handover` with its `Successor`; the running daemon checks it
   (above), saves screens and seals as today (each write reaches the disk
   first, as today); the successor starts or is exec'd, reads every file
   (5) and reaches every holder (6).
5. **A daemon reads its files.** For each file: a legacy number → read by
   the legacy reader, converted, rewritten in the file's major (written to
   disk before the daemon answers anyone); its own major → read, what isn't
   understood kept beside it; a newer major or a missing feature → left
   alone, said in the log and to the owner's clients, not written.
6. **Reaching a holder.** Its major from `holders/<pid>.major` (the
   holder listening now wrote it), else from its terminals' records
   (records that disagree: the highest, logged); neither → legacy hello
   at revision min(theirs, 9); a major → the preamble, then
   `HolderHello`. Never by trying.
7. **Starting a holder.** The daemon's build starts one, which writes
   `holders/<pid>.major` and then listens at `holders/<pid>.sock`; the
   major goes in each terminal's record (to disk before the terminal is
   answered as started, as today).
8. **Going back within major 1.** As (4); the earlier release reads every
   file of its file majors and writes back what it doesn't know.
9. **Going back to 0.1.1.** Refused while a daemon runs, naming 0.1.2;
   with none running, as promise 7 says.
10. **A new protocol major, later.** Its release speaks it and the one
    before, writes it in its holders' records and `.major` files and moves
    the file majors that change, and keeps the
    readers of the file majors before; the release after it deletes them.

## How it fails

- **Killed at a write.** Every rewrite is whole and atomic, as today; a
  converted file is written before anything is answered, so a crash
  leaves the old file or the new, and the old one is read again. History
  appends keep their torn-tail rule.
- **Network loses or cuts.** Settling the major happens in the TLS
  handshake or the preamble's first bytes; a cut there is a failed
  connection like any other. A cut after a preamble looks like 0.1.1 to a
  client, whose legacy hello a daemon of this flow still serves.
- **Two at once.** Two `yori restart`s: one is refused, as today. Two
  clients of different releases writing the chat folder: within a major
  each keeps what the other wrote; see the crossing for a 0.1.1 app left
  open.
- **A hostile peer.** A preamble's majors are bounded bytes; a bad one is
  refused in at most 1,031 bytes. An envelope with an unset `oneof` is
  answered `Unsupported`, never a crash. Every wire value is checked as it
  becomes Yori's own (ranges, lengths, UTF-8, key sizes) and a value out
  of range refuses that message alone. Capability lists are bounded.
- **The disk fails a write.** As today: the daemon carries on with what it
  has and tries again at the next change; a converted file not yet written
  is converted again next start.
- **An older peer.** Same major: it skips what it doesn't know, and
  capabilities keep new behaviour away from it. Legacy: spoken until the
  next major. No major in common: said before any message.
- **Hand-over.** Refusals as above. A successor that fails to start leaves
  the old daemon's files as they were, so it starts again on them.
- **A file of a newer major or a missing feature.** Left alone, said,
  never written; the daemon carries on without it, and a hand-over to such
  a release was refused before it got there.
- **A non-additive schema change** without a major: `just check` fails.

Not covered: going back to 0.1.1 with no daemon running (promise 7), and a
0.1.1 app left open
after its machine updates, whose chats stop until it is reopened
([versioning-crossing.md](versioning-crossing.md)).

## Tests and scenarios

- **S-139**, 0.1.1 updates and keeps everything: a 0.1.1 machine with
  terminals in a revision-9 holder and in an older holder, history at
  formats 1 and 2, screens, structure, chat, pins and an app layout takes
  0.1.2 by `yori update`, by the app's Update and by `yori connect` from a
  0.1.2 machine; once restarting in place under a service, once by
  hand-over. Every terminal, screen, session, history entry and setting is
  there after; the old holders drain; going back to 0.1.1 is refused even
  with `--force` while the daemon runs.
- **S-140**, 0.1.1 and 0.1.2 together: a 0.1.1 app and `yori` with a
  0.1.2 daemon and the reverse; pairing, joining, moving and dialing
  between a 0.1.1 and a 0.1.2 machine both ways, directly and through the
  deployed relay and the new one; `yori connect` from 0.1.2 to a 0.1.1
  server works, and from 0.1.1 to a 0.1.2 server is refused plainly.
- **Going back within a major**, from the major's second release on: the
  current build hands over to the major's first and its latest released
  binaries and back, through `just released` (no build of its own, so
  "One build" holds), and nothing is lost. For 0.1.2, the first of its
  major, the keeping helpers' tests and the golden bytes stand in.
- **Golden bytes:** every message and file of 0.1.1 (captured from its
  release before anything changes) is read by the legacy speaker and
  readers; every message and file of each major-1 release is read by
  every later one.
- **The schema check fails** on each kind of change it refuses (a test per
  rule); **the preamble** against a real 0.1.1 daemon (the released
  harness), one that writes a legacy refusal first, and a fake that closes,
  resets or answers garbage; **the hand-over check**'s each refusal; **the
  keeping helpers**' rules: list items matched by key, kept items' places
  in ordered lists, items and messages not understood, open enum numbers.

## Build order

[versioning-build-order.md](versioning-build-order.md): the tasks, what
each waits for, what runs alongside, and the publishing order.

## Questions for the owner

Answered 2026-12-09: Protocol Buffers; compatibility follows the protocol
major (no window of time); 0.1.2; before the first public release; the
relay in the same flow now. And 2026-12-09, the three below, each as
recommended:

1. **`--force`.** Every refusal of the flow guards terminals or data.
   Recommended: `--force` accepted (0.1.1's updater passes it on) and
   overriding none of them. Or: it overrides the file checks (files left
   alone by the successor), never the holder and legacy ones.
   **Owner's answer:** `--force` accepted, overriding none of the refusals.
2. **The generator and schema check in the relay's repository.**
   Recommended: published as a crate of their own (`yori-schema`), which
   the relay's repository installs at a pinned version, so the rule lives
   in one place. Or: a copy in each repository.
   **Owner's answer:** Published as `yori-schema`, installed at a pinned version.
3. **A 0.1.1 app left open after its machine updates** can't read chat
   files a 0.1.2 client has rewritten since. Recommended: it says so and
   Reopen Yori fixes it (the update pill already asks). Or: 0.1.2 clients
   leave the chat folder in legacy while a 0.1.1 client is registered in
   it, which keeps a legacy writer alive for the chat folder.
   **Owner's answer:** It says so; Reopen Yori fixes it.

## Review

- 2026-12-08: the reset-to-1 design was reviewed and partly built; the
  owner then replaced it with this flow (gate, Changes to locked answers).
- **Review 1** (2026-12-09, read-only, against 0.1.1's code): the
  crossing works as written; the first draft's file headers collided with
  numbers 0.1.1 already uses; Protocol Buffers in Rust drops unknown
  fields, so "going back, files included" needed a keeping helper; legacy
  needed frozen types; a holder's major had to be known before the daemon
  speaks; nothing refused going back to 0.1.1; the in-place exec's
  arguments are text and cross a version; the relay, `yori-movable`, the
  listener's order, the preamble's bytes, the envelope, output that
  crosses releases, generated code and the capability promise needed
  saying. All folded in above and in the linked parts.
- **Review 2** (2026-12-09, a fresh reviewer, with prototypes): a frozen
  0.1.1 crate under another name can't sit beside 0.1.2 for a crates.io
  user, so legacy's types are a module of `yori-proto`; keeping unknown
  fields would undo an older release's change to a `oneof`, so file
  schemas may grow a `oneof` or an enum only inside keyed list items or
  behind a required feature, and the schema check holds it; fields are
  never removed within a major; text files carry `required` too; holder
  sockets keep their names; going back to 0.1.1 is refused only while a
  daemon runs; the build order gained publishing, the release and the demo.
