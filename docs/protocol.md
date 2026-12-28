# Protocol

Status: version 39 is **Built** (`crates/proto`), and it is the only version
the daemon serves: every earlier one is gone, and `yori restart` says
hello only in this one, to a daemon of 0.1.1 (A daemon older than 0.1.1,
below). Its events and snapshots are **Built**, and so are
`Remove` and `Keep` and exec, files and put (Exec, files and put,
below). Version 5
added this machine's key and who may connect (`Key`, `Net`, `Trust`,
`Untrust`, `TrustName`, `TrustAdd`), members' fingerprints, `lost (kept)`
terminals, and `keep` that may be left to the daemon's setting. Version 6
adds the machines a home dials (`Machines`, `MachineAdd`, `MachineRemove`,
`MachineName`) and where each network connection is in `Net`; the same
messages go over the QUIC transport between machines (Transports, below).
Version 7 adds pairing (`PairOpen`, `PairDial`, `PairConfirm` and a
pairing's channel) and the machines nearby (`Nearby`); pairing itself runs
on its own ALPN (The pairing exchange, below). Version 9 adds the structure
documents: each session's tabs and splits in its listing, the machine's pins
in an Owner's snapshot, their changes as events, and their edits (`Arrange`,
`EditPins`; Structure, below), every message appended after the others.
Version 10 adds each terminal's foreground program
(`program` appended to `TerminalInfo`, capability `"program"`; Events and
snapshots, below). Version 11
adds leaving a session for good (`LeaveForGood`, appended after every
other message; capability `"leave-for-good"`). Version 12 adds history
before attaching (`AttachWithHistory` and `History`, each appended after
every other message; capability `"history"`; History before attaching,
below). Version 13 adds which client a connection is (`Instance`, appended
after every other message; no capability: every version 13 client sends it),
so that driving comes back to the client that drove (Control per terminal,
below), and what a machine said when it refused this home's key: `refused`
appended to `MachineInfo`, and `MachineReached` appended after `Instance`
(Requests and answers; Transports, "A machine that no longer trusts this
home"). Version 14 adds the news that the machines this home dials changed
(`Change::Machines`, appended after the other changes, with nothing in
it; no capability: every version 14 client hears it; Events and snapshots,
below), so a client that shows them asks `Machines` again rather than when
its window gains focus. Version 15 adds the SSH address this home opens a
machine's folders in an editor over: `ssh` appended to `MachineInfo`, and
`MachineSsh` appended after every other message (no capability: every
version 15 client speaks it; Requests and answers, below).
Version 16 adds who looks at a terminal now: `Looking` on a terminal's
channel, appended after every other message, and `looking` appended to
`Present` (no capability: every version 16 client speaks it; Looking at a
terminal, below). Version 17 adds updating a machine through its daemon:
`Update` and `LastUpdate`, appended after every other message, and the
answer `LastUpdate`, behind the capability `"update"` (Requests and answers,
below). Version 18 adds asks to drive that end and say how: `TurnDown`,
`CancelAsk` and `AskControl` on a terminal's channel, `AskEnded` and
`AskWithdrawn` back (with `AskOutcome`), each appended after every other
message, and `asking` appended to `Present`, behind the capability `"asks"`;
and it is the version driving became between people, not windows (D26;
Control per terminal, below), which retires `Instance`: a daemon of this
version takes it and passes over it, and this build's clients don't send it.
Version 19 adds changing a member's role:
`MemberRole`, appended after every other client message and answered
`Done`, behind the capability `"roles"`. It is a new message, never a
field added to one both versions read: a daemon of 18 can't read it and
refuses only that request (`this daemon couldn't read that message`),
and the client crate doesn't send it to a daemon that doesn't list
`"roles"`.
Version 20 has the daemon tell what only it knows (D27),
as values a client words, never sentences: how control moved
(`ControlMoved`), handing back decided by the daemon (`HandBack`), its
notices, a "Not now" refusal and an invite's end as values (`Notice`,
`Refused`, `InviteOver`) and that who has access changed
(`AccessChanged`, which takes no `seq`), each appended after every other
message; the subscriber's role in a session (`Change::Role`), appended
after the other changes; who said "Not now" (`AskOutcome::TurnedDown`'s
`by`);
and who is you, the order of asks, the role in each session and an
invite's time left, as fields appended to types every version reads
(`Present::you` and `ask_order`, `MemberInfo::you`, `SessionInfo::role`,
`InviteInfo::expires_in`), each in the other side's shape (Rules for
changing the protocol, below); behind the capabilities `"control-news"`
and `"access-news"`.
Version 21 adds an agent's status on its terminal's channel:
`AgentStatus`, appended after every other message, behind the capability
`"agent-status"`, never sent to a client of an older version (the terminal
channel's messages, below). Version 22 adds each session's history (Session
history, below): `SessionHistory` and `SessionsEnded`, appended after every
other client message, their answers `SessionHistory` and `SessionsEnded`
(with `HistoryEntry`, `Happened` and `EndedSession`), and `HistoryAdded` (a
new entry, no event: it takes no `seq`), appended after every other server
message, behind the capability `"session-history"`; and the terminal's id in
`Attached` (`terminal_id`, appended to it in the other side's shape),
which a client attaches again by. Version 23
(`yori_proto::AGENT_LIST_SINCE`, the one place its number is written) lists
each terminal's agent status to everyone who may see the terminal:
`started_by` and `agent` (`AgentInfo`: the program's own record, with the
report's `title`, `msg` and `progress` and how long its state has held,
`since`) appended to `TerminalInfo`, sent in the other side's shape, behind
the capability `"agent-list"` (Events and snapshots, below). `AgentStatus` on the terminal's channel stays as it is.
Version 24 (`yori_proto::SEEN_SINCE`, the one
place its number is written) keeps each person's **seen** turn of a
terminal's agent: a client says what its person has seen (`Seen { turn
}` on the terminal's channel, appended after every other message), and
each subscriber is told only its own person's (`AgentInfo::seen`,
appended to `AgentInfo`, in the other side's shape), behind the
capability `"seen"`.
Version 25 (`yori_proto::ORCHESTRATE_SINCE`,
the one place its number is written) is orchestration: `Run`, `Send`,
`Keys`, `Read` and `Caller` with their answers (`Ran`, `Text`,
`Caller`), appended after every other message, the refusals they come
with appended to `Refusal`, `HelperStarted`, `TypedInto` and
`TypingDropped` in the session history, and each terminal's `parent`
and its agent's `asked_at` and `moved_since_asked` appended to
`TerminalInfo` and `AgentInfo` in the other side's shape, behind the
capability `"orchestrate"` (Orchestration, below).
Version 26 (`yori_proto::SHARED_SINCE`, the one
place its number is written) is two homes for a layout: each session says
whether it is **shared** (`SessionInfo::shared`, appended in the other
side's shape; `Change::Shared`, appended after the other changes), and
only a shared session has a structure: a solo session's tabs are each
device's own, never sent, and its edits are refused. Behind the capability
`"shared"` (Structure, below).
Version 27 (`yori_proto::PRIVATE_MOVE_SINCE`, the
one place its number is written) is the private move: `MovePrivate`,
appended after every other client message, its answer `MovedPrivate` and
the channel's `TakenPrivate`, appended after every other server message,
`Change::TakenPrivate`, appended after the other changes (26's `Shared`),
`Happened::TakenPrivate` after the other history entries and
`ControlHow::TakenPrivate` after the other ways control moves, behind
the capability `"private-move"` (The private move, below). Since
2026-11-13 the move is silent: a daemon
never sends the channel's `TakenPrivate`, sends `Change::TakenPrivate`
and `ControlHow::TakenPrivate` only to those who may see the private
session, and records no `Happened::TakenPrivate`; all four stay in the
format, read from a daemon built before that, so no version changed.
Version 28 (`yori_proto::MACHINE_SEEN_SINCE`,
the one place its number is written; built on 27) has this home's daemon
keep when a client of the home last reached each machine it dials, in
`trust.json` (`last_seen`, an optional field: the format stays 1), so
across restarts and crashes, and say how long ago by its own clock:
`seen_ago` appended to `MachineInfo` in the other side's shape, behind
the capability `"machine-seen"`. What tells it is `MachineReached` with no
refusal, unchanged (Requests and answers).
Version 29 (`yori_proto::REACH_KIND_SINCE`,
the one place its number is written; built on 28) has a client say what
kind of reach of a machine it tells: `ReachedMachine { id, key, kind }`,
appended after every other client message, with `ReachKind` (`GotIn`,
`Answering`, `Ended`), behind the capability `"reach-kind"`, never sent
to an older daemon. Only a reach that got in forgets a refusal this home
keeps, so a connection that got in before another client was refused and
ends after it never undoes the refusal. A refusal is still told by
`MachineReached`, and so is every reach to an older daemon, which keeps
today's meaning.
Version 30 (`yori_proto::NEARBY_PUSHED_SINCE`, the one place its number is
written; built on 29) has the daemon tell each machine nearby as it finds
it, and as it goes, for as long as a client watches: `WatchNearby { id }`,
appended after every other client message, answered `WatchingNearby` on
a channel of the watch's own, where `NearbyFound` and `NearbyGone`
follow, and `NearbyEnded` if the daemon's looking ends by itself (each
appended after every other server message), behind the
capability `"nearby-pushed"`, none of them ever sent to an older peer. A
client that shows the machines nearby never asks again to learn of one;
`Nearby` stays, for one look (`yori pair --nearby`) and for an older
daemon.
Version 31 (issue #186;
`yori_proto::RESTARTING_SINCE`, the one place its number is written;
built on 30) has a daemon that restarts say so to the other
machines connected to it. No message is added: it closes their
connections with the transport's close code 3, "restarting", where it
closed them with code 0 (Transport, "A daemon restarting"), behind the
capability `"restarting"`. A peer older than this reads code 3 as a
close with nothing to say, as it reads any code it doesn't know, so it
is sent to every peer.
Version 33 (`yori_proto::RELEASE_SINCE`, the one place
its number is written; 32 is no version: it was kept for the
worktrees, which merged after 33 was released and so took 34; nothing
ever spoke it (`NO_VERSIONS`))
has the daemon tell every Owner of the machine the newest signed release
it knows of: the server message `Release`, appended after every other,
behind the capability `"release"`, never sent to an older client or to
anyone who isn't an owner (New releases, below).
Version 34 (`yori_proto::WORKTREES_SINCE`, the one
place its number is written; built on 33) has the daemon list its
machine's git worktrees and remove one, for an Owner of the machine
only: `Worktrees` and `RemoveWorktree` (each appended after every other
client message), answered `WorktreeList` and `WorktreeRemoved` (each
appended after every other server message), behind the capability
`"worktrees"`, none of them ever sent to an older peer (A machine's
worktrees, below).
Version 35 (`yori_proto::WORKTREE_SIZES_SINCE`, the one
place its number is written; built on 34) lists only what can be cleaned
up, with its size on disk: to a peer of 35 a `WorktreeList` holds linked
worktrees only, never a main checkout nor a repository without a linked
worktree, each `Worktree` with its `size` appended, and comes a second
time for one ask once the sizes it lacked are measured; behind the
capability `"worktree-sizes"`. A peer of 34 was answered as 34 always
was; this build lets in no peer before 39.
Version 37 (`yori_proto::CONVERSATION_SINCE`, the one
place its number is written; built on 35: 36 is no version, kept for
relays and the chat, which merged after 37 was released and so took 38
and on; nothing ever spoke it (`NO_VERSIONS`)) keeps an agent's
**conversation** with the terminal whose program runs it: `Create` and
`Start` say it (`conversation`), the listing tells it
(`TerminalInfo::conversation`), and the history records it with the
folder on `TerminalStarted`, each field appended in the other side's
shape, behind the capability `"conversation"` (Version 37, below).
Version 38 (`yori_proto::RELAY_SINCE`, the one place
its number is written; built on 37) is what relays need between a
client and a daemon: `ClientMsg::Relay` and `ServerMsg::HomeRelay`, each
appended after every other, and fields appended in the other side's
shape, behind the capability `"relay"` (Version 38, below).
Version 39 (`yori_proto::CHAT_SINCE`, the one place its
number is written; built on 38) has a session's daemon relay its chat:
`ChatWatch`, `ChatOpen`, `ChatPost`, `ChatKeyPackages`, `ChatKeyPackage`,
`ChatTaken`, `ChatCannotFollow`, `ChatDrop` and `ChatRead` (each appended after
every other client message, after `Relay`; chat's version, unreleased,
changes in place),
answered or followed by `ChatWatching`, `ChatItem`, `ChatNews`,
`ChatEnded`, `ChatPosted`, `ChatKeyPackage` and `ChatRefused` (each
appended after every other server message, after `HomeRelay`), behind
the capability `"chat"`, none of them ever sent to an older peer (Chat
in a session, below; Version 39, below).
The holder protocol is **Built** in major 1 (Holder protocol, below): a
holder this build starts speaks it alone, and its daemon still adopts
and drives a holder of 0.1.1 or older in legacy, at that holder's
revision up to 9: execs (5), what it wrote of each
terminal's input (6), each terminal's foreground program (7), the
folder its foreground process is in (8), and the folder each terminal's
program started in, with its start and with the terminal list (9). State
format 15 keeps the agent's conversation in each terminal's `sessions.state`
entry, written before its start.

Nothing is released yet: before the first release every client protocol
version, holder protocol generation and revision, and state-file format is
reset to 1. Until then the numbers below
only keep builds on the dev machine apart.

At that reset these become messages of their own, which today ride on
others:

- **`history` as a field of `Attach`**: `AttachWithHistory` is `Attach`
  with the lines of history it asks for, a message of its own only so
  that version 12 appends rather than changes one.

The input notices that rode on `Error` became a message of their own in
version 20 (`Notice`). What a client before 20 is still
sent in their place goes at the reset: those `Error` notices, which it
tells from a refusal by their whole text (`yori_proto::input_taken_again`,
`input_refused_once`), the "Not now" `Error`, and `InviteEnded`.

## Framing

A connection is two byte streams. Each frame is a big-endian `u32` length
followed by that many bytes. A frame over 16 MiB is refused from its
length alone, before anything is read for it. The framing does not depend
on the transport.

**The protocol major** is settled before the first message. Legacy, the
protocol of 0.1.1 that the versions below describe, is major 0; major 1
frames Protocol Buffers envelopes. This build speaks both: its daemon
answers either, and its clients (the client crate, `yori`'s own
connection and the scenario harness's) offer major 1 and speak
whichever major settles. With a daemon of this build every connection
settles major 1; with one of 0.1.1, legacy: on this machine's socket that
daemon answers no preamble, and across the network it agrees on a name of
legacy's.

- *On this machine's socket* the client writes a **preamble** first:
  `YORI` (`59 4F 52 49`), then the lowest and the highest major it speaks
  of those after legacy, one byte each. The daemon answers `YORI` and the
  major chosen (the highest both speak), one byte, after which that
  major's frames begin; or `YORI`, a zero byte, a big-endian `u16`
  length and that many bytes of UTF-8 (at most 1024) saying which side to
  update (`the daemon speaks protocol majors 0 to 1 and this client
  protocol majors 2 to 3: update the daemon`), and closes. A malformed preamble
  (a lowest major of 0, or above the highest) is refused the same way, so
  a preamble is always answered. The daemon tells a preamble from a legacy
  hello by its first four bytes: no legacy frame is over 16 MiB, so its
  first byte is never `Y`; a legacy hello is read whole after them. A
  daemon of 0.1.1 reads `YORI` as a frame too long and closes without a
  word, and may write a legacy refusal before reading anything, so a
  client reads an answer that doesn't begin `YORI`, or none (end of file,
  a reset, a broken pipe), as a daemon of 0.1.1, and says its legacy hello
  once on a new connection. A daemon of 0.1.1 handing its socket over to a
  later one in between leaves that connection in legacy with the later
  daemon: the client crate asks its status there, and when its release is
  past 0.1.1 settles again, once, on a fresh connection with the preamble
  (a client that isn't an Owner of the machine isn't told the release, and
  stays). An answer that begins `YORI` and can't be read (a major the
  client didn't offer, a refusal past its bound) is no daemon for the
  client, never reached again; only a connection lost while settling is
  tried again. A connection refused at its hello (a terminal
  whose starter has lost access here) is refused in the major it settled.
- *Over the network* the connection's ALPN carries the major (Transports,
  below). A connection settled on `yori-majors` shares no major: the
  listener opens one unidirectional stream at once, sends one frame on
  it and closes the connection once the frame is acknowledged (a lost
  packet resent meanwhile), or when a handshake's time runs out,
  whichever comes first; it never waits on the dialer, which sends
  nothing. The frame's
  layout is the same for every major: a big-endian `u32` length, `YORI`,
  the lowest and the highest major, one byte each (the lowest never past
  the highest), a big-endian `u16` length and a release in UTF-8 (at most
  64 bytes). Over the network the release is always empty: anyone may ask
  before proving a key, and the majors name the side to update. The
  dialer compares them with the majors of the names it offered and says
  `studio speaks protocol majors 2 to 3, and this machine protocol major
  0: update this machine` (or `update it`, when the other machine is the
  older). Every dial offers
  `yori-majors` last: the client protocol's, pairing's and joining's, and
  a move's.

**Major 1's frames** are the same big-endian `u32` length and 16 MiB
limit, then one Protocol Buffers message, the envelope (`yori.client.m1`
in `crates/proto/proto`): `ToDaemon { channel = 1, id = 2, oneof message
}` and `FromDaemon` alike. The first frames are `Hello { name,
capabilities }` (no version: the major is settled) and `Welcome {
client_id, role, capabilities, build { release, build, commit, released
} }` or `Refused { why }`; at most 256 capabilities of at most 64 bytes
each. The build is the daemon's release, the hash of its binary, the
commit it was built from (empty when it doesn't say) and whether the
release pipeline built it, as its stamped version says them (`yori
--version`); a daemon of 0.1.2 says neither of the last two, and a
client shows its build by its release alone. A build said released
without a commit is read as one that doesn't say, and logged: a released
build always says its commit. A restart in place records its successor's
build before the successor runs, so with no commit. No connection
outlives its daemon's build: a hand-over's daemon exits, and a restart in
place closes every connection at its exec (only the home's lock and the
listening socket cross it), so a client learns a new build from the next
welcome, and nothing else tells it. The hello's
`capabilities` are what the client reads, never the daemon's list: the
client crate's own list; and for `yori`'s own connection and the
harness's client, the capabilities 0.1.1 had (`in-place` among them,
which only `yori`'s connection asks of) and none registered since, as
they read none of what those bring. The daemon keeps them for
the connection and uses a later release's behaviour only where they list
the capability it came with (`files-not-read-news`, below, the first
registered after major 1 began). The welcome's are what the daemon can
do. Legacy's hello lists none, and its welcome lists 0.1.1's own
capabilities, frozen, so a client of 0.1.1 is never sent a name
registered after it. The hello's
frame is held to 64 KiB, before anything in it is decoded: a longer one
is answered `Refused` (`a hello is at most 65536 bytes`) and the
connection ends. Since the
channel and the id sit outside the `oneof`, a request whose message the
daemon doesn't know (the `oneof` arrives unset) is answered on its channel
and id with `Unsupported { field }`, the field number it skipped (0 for an
envelope with no message at all), and the connection carries on. A
request on a channel past 256 is refused alone: `RequestRefused { why }`
on channel 0 with its id, and the connection carries on. `Refused` is
only ever a connection's refusal, at its hello: after the greeting a
client takes one as an error. A request's id is never 0, which says
"no id": a client numbers its requests from 1. A second hello, or a
frame that isn't an envelope, ends the connection. Every client
message is in major 1, each area's in its own file:

**sessions and terminals** (`answers`, `sessions`,
`terminals`, `channel`, `control` and `status` in
`crates/proto/proto/yori/client/m1`): subscribing and the listing's
snapshots and events, creating, starting, joining, leaving, attaching
(with the history's lines as a field of `Attach`), input, resizing,
credit, closing, ending, removing, keeping, looking, seen, control and
asks, and status; **structure and pins** (`structure`): a shared
session's tabs in its listing, the machine's pins in an Owner's
snapshot, their changes, `Arrange`, `EditPins`, and the private move
(`MovePrivate`, answered `MovedPrivate`, told as the change
`TakenPrivate`; the channel's `TakenPrivate`, no longer sent, isn't
carried); and **machines, trust and invites** (`trust`, `net`,
`machines`, `relays`, `invites`, `pairing` and `nearby`): this machine's
key, its network's status and whether it goes direct, who may connect to
it (devices and members, adding, naming, removing them and members'
roles) and the news that it changed (`AccessChanged`), the machines this
home dials (listing, adding, naming, removing, their SSH addresses, how
they were last reached) and the event that they changed, what is asked
of relays and this machine's home relay, invites (making, waiting on,
listing and taking one away, and on an invite's channel each join asked,
its answer and end, and how the invite ended, `InviteOver`: its words,
`InviteEnded`, are legacy's alone), and pairing and the machines nearby.
A time in them is milliseconds since 1970, read as whole seconds by
Yori's own types, and one past what milliseconds hold is said as the
latest they do; a key is its 32 bytes and a fingerprint its 8, and one of
another length refuses the message. Then **orchestration**
(`orchestration`): which terminal a connection was made from (`Caller`,
answered `CalledFrom`, none from outside every terminal), starting a
helper (`Run`, answered `Ran`), typing into a terminal and pressing keys
as an agent does (`SendText`, `Keys`: each key a character, a named key
or a function key, with its modifiers; one this release can't press
refuses the request) and reading its screen (`ReadScreen`, answered
`ScreenText` with what its agent says); **worktrees** (`worktrees`):
listing them, once or twice under one id as in legacy, and removing one
with what became of its branch, each case of what a worktree has checked
out, what reading it gave, what it was compared with and what became of
the branch a `oneof` whose absence refuses the message; **exec, files and
put** (`files`): the requests, and on a transfer's channel what opens it,
the bytes each way (`UploadBytes`, `ReadBytes`, `ExecOutput` from a stream
named as an enum), the credit back (`UploadCredit`) and how it ends; a
file's times exact, seconds and nanoseconds, before 1970 too, so a stamp
compares alike (nanoseconds past a second's refuse the message); a
folder's entry of a kind this release doesn't know read as anything
else; **updates** (`updates`): `Update`, how the last update went
(`LastUpdateReport`, when it started in milliseconds since 1970),
the newest signed release the daemon knows of (`LatestRelease`) and the
machine's usage ID (`GetUsageId`, answered `UsageIdReport`, 0.1.29) with
the system its daemon was built for (`UsageIdReport`'s `system`, 0.1.31); and
leaving a session for good (`leaving`). These take the envelope's fields
310 to 359, and **ports** (`ports`, 0.1.7): `Ports`, its answer
`PortList` and the change `TerminalPorts`, 410 to 459. Every request,
answer and event of this release is carried
then, but what is legacy's alone, which no client or daemon of this
flow says: the hand-over in 0.1.1's words, which client a connection is
(`Instance`), the daemon's words for an invite's end (`InviteEnded`) and
the channel's `TakenPrivate`; histories, below, take their own block.
Moved too: **the hand-over** (`handover`): `Handover {
successor, force, check }` and `HandoverInPlace { successor, force }`,
answered `HandoverOk { terminals }` and `HandingOverInPlace { terminals
}`, in their own block of the envelope's fields (210 to 259). `successor`
is `Successor { release, build, protocol_majors, holder_majors, files:
[FileReading { kind, majors, features }] }`: the client protocol majors
and holder protocol majors that build speaks, and for each kind of file
it knows the file majors it reads and the features it knows. A build
fills its own from the kinds of file its readers declare, each beside
its own code, with the readers' own oldest numbers and features: the
daemon's, its clients' (the chat folder's, which the client crate
declares) and the trust store's. A test holds that list to every kind
the daemon's and the client's schemas mark as a file (`(yori.file)`),
and the trust store, each once. A major past 255, a kind said twice or
a list or text past its bound refuses the request alone
(`RequestRefused`). The daemon checks it (the successor
check, below). The daemon serves both majors from one loop: the major
only decides how a frame is read and written, and every permission
check, role and grant is the same in both, as is a trust change or a
hang-up reaching a connection. A request with a value Yori's types can't
hold (a size past 65535) or without a field it requires refuses that
message alone: `RequestRefused { why }` on its id, naming the field
(`rows 70000 is past 65535`), and the connection carries on. A path (a
file's or a folder's, a working folder, a worktree's, a socket's), a
program's arguments, its environment variables, a folder entry's name and
a file edit's text are `bytes`, here, in the holder protocol and in the
daemon's files, since none need be UTF-8; this release refuses a message
holding one that isn't as such a value (`the working folder isn't
UTF-8`). In the daemon's files a holder's socket and a terminal's cgroup
are read and written as their bytes, whatever they are; a field this
release holds as text (a terminal's folder, a pin's path) is marked
`(yori.text)`, and an item holding one that isn't UTF-8 is one this
release doesn't understand: kept whole, written back as read, and never
acted on. New behaviour is
used only where the other side lists its capability: a daemon says a
later release's case (of an enum or a `oneof`) only to a client that
lists the capability it came with, so a message a client can't read (a
role or a fingerprint that isn't one, a case it doesn't know) is a bug
at one end, never routine, in every area. The client never passes one
over in silence: the client crate logs it through the `tracing` facade,
naming what couldn't be read (a case it doesn't know by its field
number), a warning the first time on a connection for each kind (a
frame it couldn't read, a message, by its field number, or an event's
change) and a trace for each after, so a stream of them neither floods
the log nor goes unseen; with no subscriber installed nothing is
printed. One that answers a request on channel 0 leaves that request
not answered instead (the client crate's `Error::NotAnswered`, never the
daemon's refusal), so no request waits for ever, and an unreadable
answer to the subscription is no daemon to work with (`NoDaemon`); so
does the daemon saying it doesn't know a request (`Unsupported`), and a
request the daemon refused by itself (`RequestRefused`) is the daemon's
refusal. `yori`'s own connection (`yori restart`, `yori holders` and
the rest of its own requests), in major 1, tells them apart alike. One
on another channel is logged too: an answer that opened that channel
leaves its request not answered, and the channel is closed again, so the daemon stops what it runs there;
one on a channel the client opened is an error to whatever reads that
channel, which ends a chat's watch with it (never as the connection
ending, which would ask for the watch again), and an exec or a file
read not answered, since its bytes can't be whole. Any other is only
logged.
A message to a client that major 1
doesn't carry yet is logged, by its kind, and not sent. An event whose
change a client can't read (a later release's, sent with its change
unset) is missed: whatever its role, the client moves its listing past
the event's seq and subscribes again at once, taking a fresh snapshot.
The daemon's last message to a key it lets in no more is `LetInNoMore {
why }` on channel 0, as in legacy, and nothing follows it; a client that
closed its side still gets every answer to what it sent before the
connection ends. Status says the daemon's build as `Build { release,
build, commit, released }`, as the welcome does, with no holder
generation, revision or state format, and holders with none either; and each file it left alone (`FileLeftAlone {
kind, why }`: `sessions`, `structure`, `screen`, `trust`,
`chat-relay-hot` and the rest, by the kind its schema names), why as a
structured value: `newer_major`, the file major it is in, or `lacks`, the
required features this release doesn't have; and each file it found
damaged (`FileSetAside { kind, copy? }`), of every kind it reads (its
state files, the structure, the trust store, histories, and chats by
`chat-relay-hot`, a chat being set aside whole), where its copy was
moved (none: it couldn't be, and is left as it is, never written);
a damaged last screen is passed over, never set aside;
`yori holders` says each in a line of its own after its holders (`trust
file left as it is: a later release wrote it (file major 2)`, `trust file
left as it is: it needs features the running daemon lacks: …`, `sessions
file was damaged and set aside: its copy is at …`, `sessions file was
damaged and couldn't be set aside: left as it is`), and `yori restart`
and `yori connect` the same lines after their summary, of the daemon
they restarted onto. What
such a file held is lost to the daemon: a damaged `sessions` file's
sessions ended, but those whose terminals still run. Legacy's status says
the same as before, without the files left alone or set aside, its build with the numbers
0.1.1 reads (holder generation 1, revision 9, state format 15) whatever
the daemon, since Yori's own status keeps none.

Then **chat** (`chat` in the same folder): every chat request, its
answers, and what a chat's watch tells on its channel, as "Chat in a
session" says below. A device is its whole key, 32 bytes, and a chat's
`next` 16 bytes; another length refuses that message alone, naming it
(`a device of 31 bytes, not 32`). A post, a status, an item or a refusal
of a case this release doesn't know (a later release's), or a reason it
doesn't know (why a chat waits, why a watch ended, what may be asked
again, why a device can't follow), refuses that message alone too: a
request so refused is answered `RequestRefused`, and a message to a
client so unread is taken as above. More key packages than a device may
give (8) are refused before they are read, as the chat relay refuses
them: `ChatRefused { too_big }`, naming the most. Why a chat
request was refused is a value, `ChatRefused { why }`, a case for each
reason with the device, epoch or bound it names, never words.

Then **histories** (`history` in the same folder), in their own block of
the envelope's fields (260 to 309): a session's history as "Session
history" says below, `SessionHistory { session, before?, limit }`
answered by a `HistoryPage { entries, more }`,
`SessionsEnded {}` answered `EndedSessionList { sessions }`, and each new
entry told to an Owner's subscription as `HistoryAdded { session, entry
}` on channel 0. An entry is `HistoryEntry { number, at, what }`, `at`
in milliseconds, and `what` a `Happened`, a case for each thing that
happened with the people, roles, invites' endings, control's moves and
conversations it names in the same messages the other areas use. An
entry this release can't read (a case it doesn't know, a person whose
fingerprint isn't 8 bytes, a role it doesn't know) refuses the message it
came in: the whole page, which is its request's error, or the one
`HistoryAdded`, logged and passed over. A `limit` past the most (500)
is not refused: the daemon holds it at the most, as in legacy. A
terminal's history from before attaching is `Attach`'s `history` lines
and `History { bytes, last }` on its channel, carried with the sessions
and terminals.

**The handshake** in legacy is the same in every version, so any build
reads another's version:

1. The client's first frame is `Hello { version, name }`: postcard's
   variant 0, then the two fields, exactly as versions 1 to 3 sent it.
2. The daemon answers with one frame, a **greeting**: `Welcome {
   client_id, role, capabilities }` (byte 0, then postcard), or a
   **refusal** (byte 10, then the text as a postcard string: versions 1 to
   3's `ServerMsg::Error`, so a build that old reads it, and this build
   reads an old daemon's refusal). A daemon of this build lets in a
   legacy hello of version 39 alone, 0.1.1's, and refuses any other
   saying `this machine runs Yori 0.1.2, which speaks to 0.1.1 and later:
   update the Yori connecting to it` (its own release named); one from before 0.1.1
   spoke only its own, and answered any other with `protocol 16 is not
   supported (this daemon speaks 15); run `yori restart` with the new
   build`, then hung up, which a client of this release reads as a Yori
   older than 0.1.1, saying so and naming the side to update (Rules for
   changing the protocol, below). Older CLIs read the version up to the `)`. `role` is the most the
   connection's grant gives, for the client to show; the daemon never
   decides by it.

**After the greeting** every frame is a **channel** and a message (D19):
the channel number as a postcard varint (0 to 256), then a postcard
`ClientMsg` or `ServerMsg`. A channel past 256, a message that doesn't
decode, or bytes left after it make the frame unreadable, and the
connection ends.

## Version 37 (built)

Version 37 is 35 with an agent's conversation kept by the daemon. No message
is added and no variant number moves; a field is appended to four types:

- **`Create::conversation` and `Start::conversation`**, an optional
  `Conversation { program, id }`: the agent's catalog id and the id the
  agent keeps its conversation under, said as a value of its own as well
  as in the command (Sessions, ids and grants, below, says what is
  refused). They are client messages, so the daemon read each client's
  in the version that client said hello in: an older client's `Create`
  was read as it always was, with no conversation. A client wrote them
  in the daemon's version, so an older daemon was sent exactly what it
  always read (no longer shaped: Rules for changing the protocol,
  below); this build's client crate never sends a conversation to a
  daemon that doesn't say `"conversation"` (it refuses the start,
  saying the machine's Yori is older), and the app then starts agents
  without one.
- **`TerminalInfo::conversation`**: the conversation its program runs,
  while it runs; none for any other terminal, and once its program has
  ended or was lost.
- **`Happened::TerminalStarted`'s `conversation` and `folder`**: set
  only for a terminal started with a conversation, `folder` the one its
  holder started the program in, as the holder says it (holder revision
  9, `StartedIn`; Session history, below). A peer older than 37 was sent
  the entry without them; this release speaks to 0.1.1 and later alone,
  all of which read them, so it always says them.

A daemon without `"conversation"` is read as 35, the version it is
built on (`daemon_version`; 36 is no version, `NO_VERSIONS`: it was
kept for relays and the chat, which merged after 37 was released, and is
spoken by no daemon; the proto test
`a_daemon_of_the_conversation_speaks_its_version_and_one_without_it_the_version_built_on`),
and the bytes for both versions are pinned
(`a_create_is_sent_to_an_older_daemon_as_it_always_was_and_read_from_an_older_client_without_one`;
the client crate's
`a_conversation_goes_only_to_a_daemon_that_keeps_one_and_an_older_one_is_sent_starts_without_it`;
the daemon's
`a_client_of_the_version_before_starts_terminals_and_is_told_no_conversation`).
`RESTART_GOLDEN` is unchanged.

## Version 38 (built)

Version 38 is 37 with what relays need between a client and a daemon
(`yori_proto::relay`). Each daemon has one
**home relay**, `network.relay` in its `config.toml`, and is at it only
while someone needs the relay to reach it (Transports, "Through a
relay"). A relay is written `relay.example.org`, with `:port` when it
isn't 443 and `#sha256:<64 hex>` for one known by its pin; a machine at
its relay is written as a **`y1:` address**, `y1:<key>@<relay>` (the
key as `yori key` prints it). The daemon reads and writes both; a client
passes them on as text.

- **`ClientMsg::Relay(RelayAsk)`**, appended after every other client
  message (variant 74), sent only to a daemon that says `"relay"`. Each
  ask is a request on channel 0:
  - `PairOpen { id }`: as `PairOpen`, for a machine outside this one's
    networks. The daemon is at its home relay while the window lasts.
    Refused when it uses no relay (`network.relay = "off"`).
  - `Invite { id, session, role, expires }`: as `Invite`, for someone
    outside this machine's networks. The daemon is at its home relay
    while the invite lives (kept in `trust.json`, so across a restart).
  - `MachineAdd { id, key, name, addresses, gives, relay, let_in_by?,
    joined_at? }`: as `MachineAdd` (this machine's own socket only), for
    a machine whose home relay is `relay`, as the join that reached it was
    told. `joined_at` says where: `Relay` (its `y1:` address; what it is
    read as when left out): `addresses` may be empty, and it is dialed through that relay
    from then on; or `Addresses` (one of `addresses`, which may then not be
    empty): dialed there, its relay kept off for its owner to turn on, all
    in this one ask. Its `let_in_by` is `MachineAdd`'s: the letter a join's answer named, kept the
    same way. Reply `MachineAdded`.
  - `MachineRelay { id, who, change }`: an Owner, on this machine's own
    socket only. `change` is `Home(relay)`, the machine's home relay as
    it told a client of this home (or `None`: it has none, which for a
    machine with no address, which only its relay reaches, keeps the
    relay it had: this home could never reach it again to hear of
    another), which leaves whether it is dialed through it as it was,
    off for a first one; refused for a machine this home isn't an owner
    of, as `Told` is (a machine tells its home relay to its owners alone;
    a member's is kept as its join recorded it); or
    `Dial(on)`, its owner's choice to dial it through its relay or only
    at its addresses: on is refused for a machine that has told of no
    relay (off changes nothing there), and off for one with no address,
    which only its relay reaches; or `Told(addresses)` (appended), the
    addresses the machine told a client of this home inside a
    connection through its relay, kept for an owner's home only (at
    most 8, each an address and port; refused otherwise) and dialed as
    well as its own (`MachineInfo::addresses` lists both: Transports,
    "Going direct").
    One that changes nothing isn't written. Reply `Done`.
  - `ReachMe { id, on }`: an Owner of the machine, from another machine.
    This connection's key is let in through this machine's home relay
    from now on (or no longer): while any key it lets in reaches it so,
    the daemon is at its relay whenever it listens. Refused on the
    machine's own socket (it has no key to turn it on for), when the
    machine uses no relay, and, turning it off, on a connection that
    reaches the machine through its relay: off would cut that
    connection before it is answered and leave its device no way there
    (it is turned off from a network the machine is reached on at its
    addresses). Reply `Done`.
- **`ServerMsg::HomeRelay { relay }`**, appended after every other
  server message (variant 76), on channel 0, to every connection of an
  Owner of the machine, from another machine or on its own socket (the
  app shows its own machine's relay and `y1:` address),
  right after its `Welcome` (and its `Release`): `Ok { relay, address }`, the
  machine's home relay and its `y1:` address there, or `Err(NoRelay)`,
  why it has none: `Off` (`"off"`), or `Unnamed`, left at Yori's hosted
  relay while it has no name (in place). An
  owner's home keeps the reason with the machine and lists it
  (`MachineInfo::relay: Some(Err(why))`; `None` while nothing was told). One whose `network.relay` can't be read is told
  nothing, never `None`: its owners' homes keep where it was reached
  until it is fixed. A daemon reads `config.toml` once, so it is told once for
  each connection: a client of another machine tells its home's daemon
  (`MachineRelay`, `Home`) when it isn't what the home listed, which is
  how a home keeps where a machine is reached current; a client
  of this machine's own daemon keeps it to show and tells nothing.
  Never sent to an older client.
- **`MachineInfo::relay`** (`MachineRelay { relay, on, relay_only }`):
  `relay_only` (in place) says this home has no address
  of the machine's own (it was added by its `y1:` address; what it told
  inside a connection through its relay doesn't count): only its relay
  reaches it, so it stays on, and `MachineRelay`'s `Dial(false)` is
  refused. The same rule the home refuses off by
  (`trust::Machine::reached_only_through_relay`), told as a value so no
  client works it out from the addresses it lists.
- **Fields**: `MachineInfo::relay`
  (`Some { relay, on }`: the machine's home relay and whether this home
  dials it through it; `None` while it has told of none),
  `PairingInfo::anywhere` and `InviteInfo::anywhere` (the `y1:` address
  someone outside pairs with or joins at, for a window or an invite
  opened for anywhere).
- **`PairDial`'s `address`** may be a `y1:` address: the daemon dials
  the key it names through the relay it names, and any other key is
  refused in the handshake (a `key` given with it must be the same).

Behind the capability `"relay"` (`daemon_version` reads a daemon
without it as 37, its one constant, `RELAY_SINCE`). Relays were built
as 36, which is no version now (`NO_VERSIONS`): 37 was released first,
so they took the next free number. The pairing
exchange is version 3 in legacy, and has no version in major 1, whose
name settles it (The pairing exchange, below).

38 is not released yet, so it is still being finished in place:
`MachineRelayChange::Told` was appended to it rather than given a version of
its own, and so was the transport's close code 5, "no such session":
a move on `yori-move` that carries on no session of its key here, or
names none that lasts, is closed with it, whatever its key, where it was
closed with code 1, and so is one whose session ends while it moves. Every
other refusal of a move that a later move may get past (it came straight
from where no ping of its session came, said nothing in time, its stream
isn't open yet, or a later move carries it on) is closed with code 2, turned
away for now, where it was closed with code 1: code 1 is the daemon's
refusal of the key alone. A peer of 38 resuming a connection reads code 5 as
the other end having lost it, and connects again; a move that isn't a resume
ends its connection on code 5 alone, and on any other close goes on where it
was. No released peer speaks `yori-move`. `NetStatus::direct_paths` was
appended too, in the other side's shape. So was the ALPN `yori-movable`: the
client protocol on a connection dialed straight that can move as one through
a relay can, offered first by a dialer that dials the machine through its
relay as well, and first by a listener, so two peers that speak it choose it
and any other pair chooses `yori` as before (What a machine dialed
through a relay, below). Once 38 ships, a change is a new version, as
the rules below say.

## Version 39 (built)

Version 39 is 38 with a session's daemon relaying its chat: a peer of 39 has
everything before it too. It also carries, added in place before it shipped,
**`ServerMsg::DirectPaths { direct_paths }`** (variant 86, after
`ChatAgain`; the proto test
`direct_paths_are_told_after_every_other_message_from_this_version_as_these_bytes`):
on channel 0, to every connection of an Owner of the machine on its own
socket, right after its `Welcome`, and again each time it changes,
whether the daemon goes direct, as `Net`'s `direct_paths` says (`On`, or
`OffNetworksUnreadable`): what the app's quiet note shows. Never to a
connection from another machine (its own machine's networks are its
app's) nor to an older client. `ChatWatch`,
`ChatOpen`, `ChatPost`, `ChatKeyPackages`, `ChatKeyPackage`, `ChatTaken`,
`ChatCannotFollow`, `ChatDrop` and `ChatRead` are appended after every other client
message (variants 75 to 83, after M8a's `Relay`, 74; chat's version,
unreleased, took its number at merge, after M8a's 38), and
`ChatWatching`, `ChatItem`, `ChatNews`, `ChatEnded`, `ChatPosted`,
`ChatKeyPackage` and `ChatRefused` after every other server message
(variants 77 to 83, after M8a's `HomeRelay`, 76; the proto tests
`the_chat_requests_come_after_every_other_as_these_bytes` and
`the_chat_answers_come_after_every_other_as_these_bytes`, literal
bytes), behind the capability `"chat"`. Every daemon a client of this
build lets in says it (0.1.1, version 39, and later), and every server
message here answers one of those requests or comes on the channel one
opened, so a client asks chat of any daemon it reaches, and no peer
before chat is let in to be sent one. `LetInNoMore` (variant 84) and `ChatAgain` (85)
came after them, in place, chat's version being unreleased. No variant
number moves; `RESTART_GOLDEN` is unchanged, and `yori restart` asks a
daemon of 38 in its own words, as any version from 8 up. What the messages
mean is "Chat in a session", below.

## Version 35 (built)

Version 35 is 34 with the worktrees a daemon lists narrowed to what can
be cleaned up, and each one's size on disk. No message
is added and no variant number moves. What changes is what a `WorktreeList`
holds for a peer of 35 or later (A machine's worktrees, below):

- **Only linked worktrees.** The daemon leaves out every main checkout
  and every repository with no linked worktree (a bare repository's
  worktrees are all linked, and are sent). `Worktree::main` stays in the
  shape and is false in everything such a peer is sent.
- **`Worktree::size`**, an optional `u64` appended to `Worktree`: the
  disk everything in the worktree's folder uses, in bytes, or none while
  the daemon hasn't measured it (once shaped for a peer of 34; no longer,
  as a peer of 0.1.1 speaks 39).
- **One ask, perhaps two answers.** A `WorktreeList` in which any
  worktree has no size is followed by exactly one more `WorktreeList`
  with the same `id`, sent by the daemon by itself once it has measured
  them or given up on them (a worktree still without a size in that
  second list couldn't be measured: nothing more comes); a list in
  which every worktree has its size is the only one.
  Both sides go by that one rule: a client keeps waiting on that `id`
  exactly when the first list lacks a size, and asks nothing again.

Behind the capability `"worktree-sizes"` (`daemon_version` reads a
daemon without it as 34, its one constant, `WORKTREE_SIZES_SINCE`).
Version 34 was released (v0.4.20), and a peer of 34 was answered as it
always was; this build lets in no peer before 39, so it neither answers
one of 34 that way nor asks a daemon without `"worktree-sizes"` anything
different. `RESTART_GOLDEN` is unchanged.

## Version 34 (built)

Version 34 is 33 with the daemon listing its machine's git worktrees and
removing one: a peer of 34 has the release told
(33) and everything before it too. `Worktrees` and
`RemoveWorktree` are appended after every other client message (variants
72 and 73), and `WorktreeList` and `WorktreeRemoved` after every other
server message (variants 74 and 75, after 33's `Release`; 0.1.1's
golden bytes hold them), behind the capability `"worktrees"`
(`daemon_version` reads a daemon without it as 33, its one constant,
`WORKTREES_SINCE`). Both server messages only ever answer those
requests, and no peer before 39 is let in, so none is sent one that
doesn't read it. No variant number moves; `RESTART_GOLDEN` is unchanged.

## Version 33 (built)

Version 33 is 31 with the newest signed release told to owners: a
peer of 33 has everything before it too. `Release` is appended after
every other server message (variant 73; the proto test
`the_release_told_comes_after_every_other_message_and_only_for_a_peer_of_its_version_as_these_bytes`
pins its bytes), behind the capability `"release"` (`daemon_version`
reads a daemon without it as 31, never 32). No client message is added,
no other variant number
moves, and `RESTART_GOLDEN` is unchanged.

### Version 32 (never a version)

32 is no version: it was kept for the
worktrees, which merged after 33 was released and so took 34; nothing
ever spoke it (`NO_VERSIONS`). A
peer that said it would be sent, and read as sending, what 31 has and
nothing more: every message and field is kept from a peer by the number
of the version that added it, and none has 32. `yori restart` counts it
among the versions it moves (8 to 34) only because that range has no
gaps.

## Version 31 (built)

Version 31 is 30 with a daemon that restarts saying so as it closes its
connections from other machines: a
peer of 31 has the nearby watch (30) and everything before it too. It
is a close code of the transport's, no message and no variant, behind
the capability `"restarting"` (`daemon_version` reads a daemon without
it as 30, its one constant, `RESTARTING_SINCE`; the proto test
`a_daemon_that_says_restarting_as_it_closes_says_it_can`). No variant
number moves; `RESTART_GOLDEN` is unchanged.

## Version 30 (built)

Version 30 is 29 with the machines nearby told as the daemon finds them: a
peer of 30 has the kind of each reach (29) and everything before it too.
`WatchNearby` is appended after every other client message (variant 71), and
`WatchingNearby`, `NearbyFound`, `NearbyGone` and `NearbyEnded` after every
other server message (variants 69 to 72; the proto test
`the_nearby_watchs_messages_come_after_every_other_and_only_for_a_peer_of_their_version_as_these_bytes`,
literal bytes), behind the capability `"nearby-pushed"` (`daemon_version`
reads a daemon without it as 29, its one constant, `NEARBY_PUSHED_SINCE`).
A client asks only a daemon that says it to watch, and asks an older one
`Nearby` as before (the client crate's test
`the_machines_nearby_are_told_as_the_daemon_finds_them_and_a_daemon_before_that_is_never_asked`);
the four server messages only ever come on a watch's channel, so an
older client is never sent one (`ServerMsg::since`). No variant number
moves; `RESTART_GOLDEN` is unchanged.

## Version 29 (built)

Version 29 is 28 with the kind of each reach a client tells: a peer of 29
has the machines' last reach (28) and everything before it too.
`ReachedMachine` is appended after every other client message (variant 70;
the proto test
`the_reachs_kind_comes_after_every_other_client_message_as_these_bytes`,
literal bytes), behind the capability `"reach-kind"` (`daemon_version` reads
a daemon without it as 28, its one constant, `REACH_KIND_SINCE`), and a
client sends it only to a daemon that says it (the client crate's test
`a_reach_is_told_with_its_kind_to_a_daemon_that_reads_it_and_as_before_to_an_older_one`). No server message is added and no variant number moves;
`RESTART_GOLDEN` is unchanged.

## Version 28 (built)

Version 28 is 27 with when each machine this home dials was last reached: a
peer of 28 has the private move (27) and sharing (26) too.
`MachineInfo::seen_ago` is appended in the other side's shape (left out for,
and not read from, a peer before 28; no longer shaped, as a peer of 0.1.1
speaks 39), behind the capability `"machine-seen"`
(`daemon_version` reads a daemon without it as 27, its one constant,
`MACHINE_SEEN_SINCE`). No message is added and no variant number moves;
`RESTART_GOLDEN` is unchanged.

## Version 27 (built)

Version 27 is 26 with the private move (The
private move, below): a peer of 27 has the shared fact (26) too, and
`daemon_version` reads a daemon without `"private-move"` as 26 (its one
constant, `PRIVATE_MOVE_SINCE`). Appended after every other client
message (25's `Caller`): `MovePrivate`; after every other server message
(25's `Caller`): its answer `MovedPrivate` and `TakenPrivate`, on a
terminal's channel; after the other changes (26's `Shared`):
`Change::TakenPrivate`; after the other history entries
(`TypingDropped`): `Happened::TakenPrivate`; after the other ways control
moves (`Ended`): `ControlHow::TakenPrivate`. No field is appended to a
type an older version reads, so nothing new goes in the other side's
shape, and no variant number moves; `RESTART_GOLDEN` is unchanged. None
of it is ever sent to an older peer (`ServerMsg::since`, `Change::since`,
`ControlHow::since`; the history entry was never sent to a peer older than
27, and this build, speaking to 0.1.1 and later alone, has no such check
for entries): a subscriber of 26 or older is
told the terminal's leaving as `TerminalRemoved`, and its `ControlMoved`
for control ending with the move is left out (its `Presence` says nobody
drives) (proto test
`the_private_moves_messages_come_after_every_other_and_only_for_a_peer_of_their_version_as_these_bytes`,
literal bytes; the daemon test
`a_client_of_25_hears_a_terminal_taken_private_as_removed_and_no_word_of_why`).
**Ceasing to send, with no new version** (the move is silent to everyone but
the person who made it). A daemon from that build on never sends the
channel's `TakenPrivate` (nor, to an older client, the words that stood for
it), tells a subscriber who may not see the private session
`TerminalRemoved` in place of `Change::TakenPrivate`, tells control ending
with the move only to the watchers who stay, and records neither
`Happened::TakenPrivate` nor that control move. Nothing is removed from the
format and no number moves: every message a daemon sends was already one
every peer reads, a client still reads all four from a daemon built before
it (the first release with the move), and histories written then still read
back. So it is a change of what a daemon does, said here, not of the
protocol. A client of 27 against an older daemon asks none of it: the client
crate refuses `move_to_private` at once, "that machine's yori is older: it
can't move a terminal to a private session (update it)".

## Version 26 (built)

Version 26 is 25 with two homes for a layout (Structure,
below): a peer of 26 has orchestration (25) too, and `daemon_version`
reads a daemon without `"shared"` as 25 (its one constant,
`SHARED_SINCE`). Appended to `SessionInfo`, in the other side's shape:
`shared`, whether a person other than the machine's owners has a role in
the session, as the daemon decides it (D27). Appended after the other
changes (`Role`): `Change::Shared { session, shared }`, told when it
changes, before the `Structure` change that drops a structure going solo;
never sent to an older subscriber, which is sent the session whole
(`SessionAdded`, in its own shape) with that seq in its place, so its seqs
have no gap (the daemon unit test
`whether_a_session_is_shared_is_one_event_and_an_older_owner_is_sent_the_session_whole_in_its_place`). No message is added and no variant number moves; `RESTART_GOLDEN`
is unchanged. A client of 25 is sent every listing without `shared` (the
proto test
`whether_a_session_is_shared_goes_only_to_a_peer_of_the_version_that_added_it_as_these_bytes`,
literal bytes both ways), and still reads every structure as before: a
solo session's is empty, and its edits are refused saying why (an older
app shows the refusal). From an older daemon, which keeps every
session's structure, the client crate said nothing of sharing and the
app kept using that structure; no daemon a client reaches now is one, so
`Session::shared` is a plain `bool`.

## Version 25 (built)

Version 25 is 24 with orchestration (Orchestration, below): a peer of 25 has
seen (24) too, and `daemon_version` reads a daemon without `"orchestrate"`
as 24 (its one constant, `ORCHESTRATE_SINCE`). Appended after every other
client message (24's `Seen`): `Run`, `Send`, `Keys`, `Read` and `Caller`;
after every other server message (`HistoryAdded`): their answers `Ran`,
`Text` and `Caller`; appended to `Refusal`: `NotFound`, `NotAllowed`,
`DrivenBy`, `Busy`, `Ended`, `InputStopped`, `NotInTerminal` and
`TooManyHelpers`, sent only in answer to those requests
(`Refusal::since`); appended to `Happened`: `HelperStarted`,
`TypedInto` and `TypingDropped` (session history entries, never sent to
a peer older than 25: a page or a `HistoryAdded` for one leaves them
out). A `HistoryAdded` may carry an entry already told, with its number:
a `TypedInto` whose count grew, which replaces the one held. Appended to types
every version reads, in the other side's shape: `TerminalInfo::parent`
and `AgentInfo::asked_at` and `moved_since_asked` (after 24's `seen`). The capability
`"orchestrate"`. No variant number moves; `RESTART_GOLDEN` is unchanged.
A client of 23 or 24 is sent every terminal in its own shape (the proto test
`a_terminals_agent_and_starter_go_only_to_a_peer_of_the_version_that_added_them_as_these_bytes`,
literal bytes both ways, and
`orchestrations_messages_come_after_every_other_and_only_for_a_peer_of_their_version`);
a client of 25 against an older daemon asks none of it (the client
crate refuses it there, saying that machine's yori is older).

## Version 24 (built)

Version 24 is 23 with each person's seen turn of a terminal's agent: `Seen {
turn }` on a terminal's channel, appended after every other client message
(`SessionsEnded`), no id and no answer; and `seen`, appended to `AgentInfo`
in the other side's shape: the highest of the agent's turns the *receiving*
connection's person has seen, filled for each receiver as `you` is, never
anyone else's (0 before they have seen any); the capability `"seen"`. A
client of 23 is sent every `AgentInfo` without it (the proto test
`a_persons_seen_turn_goes_only_to_a_peer_of_the_version_that_added_it_as_these_bytes`,
literal bytes both ways, and
`seen_goes_on_a_terminals_channel_after_every_other_client_message_as_these_bytes`),
and a client of 24 sends `Seen` only to a daemon that says `"seen"`
(`Feature::Seen`). From an older daemon the client crate counts every
turn as seen, so nothing there shows Finished for ever.

**Who has seen what.** A turn of an agent is seen by a person once one of
their clients has *viewed* the terminal after it ended: the app, its tab
selected in a window that has the system's focus and isn't minimised or
hidden (every pane of that tab); `yori attach`, while
attached and its person's terminal has the focus (it turns focus
reports, mode 1004, on; a terminal that never sends one counts as
focused). The client says `Seen { turn }` with the turns ended then,
once a turn. The daemon takes it only from a connection that watches
the terminal (one on a channel that isn't open, or a transfer's, is
dropped, as input is), keeps per terminal the highest it was told per
person (D26: the machine's owners, its own socket and every device it
trusts, are one person; a member is their key), never lowering it and
never past the turns counted, and tells it only to that person's
subscriptions, never past the turns its listing says (which change at
most ten times a second, so neither does what anyone is told of their
seen turn). A client attached hears a turn end (`AgentStatus`) before
the listing says it, up to a tenth of a second later: what its person
saw then is kept at once, and told with the listing that says the turn.
A change of one person's seen turn alone is a
`Change::Terminal` to them and nobody else (to the machine's owners an
event numbered and kept for resuming, which only they do; to a member,
queued for them, numbered their own way). A client that says it falsely
misreports only its own person. It is kept in the terminal's record in
`terminals.state` (state format 12) with the turns counted then, written
soon after (raises while a write is under way share the next one; none
once the daemon has handed over), so a planned restart and a crash keep
it; after a crash, which keeps no
status records, the agent's turns count on from there. A person no
longer trusted here is forgotten; the terminal removed, it goes with it.

## Version 23 (built)

Version 23 is 22 with each terminal's agent status in the listing: appended
to `TerminalInfo`, in the other side's shape, `started_by` (who started it:
a `Person { name, fingerprint?, you }`, `you` for each receiver) and `agent`
(`AgentInfo { state, needs?, app?, title?, msg?, progress?, turn, since }`,
none while the program has no own record); the capability `"agent-list"`. No
variant number moves, and no message is added. A client of 21 or 22 is sent
every terminal in its own shape, without either field (the proto test
`a_terminals_agent_and_starter_go_only_to_a_peer_of_the_version_that_added_them_as_these_bytes`,
literal bytes both ways); a client of 23 against an older daemon reads
neither and lists no agent status (`Feature::AgentList`).

Version 22 is 21 with each session's history (Session
history, below): appended after every other client message
(`HandBack`): `SessionHistory` and `SessionsEnded`; after every other
server message (`AgentStatus`): their answers `SessionHistory` and
`SessionsEnded` and `HistoryAdded` (unnumbered,
so an owner of 21 or older sees no gap in its events).
Appended to a type every version reads, in the other side's shape:
`Attached::terminal_id`. The
capability `"session-history"`. No variant number moves. A client of 21
or older is sent exactly what 21's daemon sends: no `HistoryAdded` and
no gap in its numbered events (a new entry takes no `seq`),
`Attached` without the id, and the two answers only ever to the
requests a client of 22 makes (the proto tests
`version_22_appends_the_session_history_after_every_other_message`
and `attached_carries_the_terminals_id_from_22_in_the_other_sides_shape`,
both ways). A client of 22 against an older daemon read no history
(this build's client crate, which speaks to 0.1.1 and later alone,
asks every daemon it reaches) and attaches again
as before (by its id when attached by it, else by the id the list gives
a running terminal at the address).

Version 21 is 20 with an agent's status on its terminal's channel
(`AgentStatus`, appended after every other server message), the capability
`"agent-status"`. Nothing else moves.

Version 20 is 19 with the daemon telling what only it knows (D27): facts and
outcomes as structured values, which the client words. Appended after every
other server message (`AskWithdrawn`): `ControlMoved` (with `ControlMove`,
`ControlHow` and `Person`), `Notice`, `Refused` (with `Refusal`),
`InviteOver` (with `InviteEnd`) and `AccessChanged`; after every other
client message (`MemberRole`): `HandBack`; after the other changes
(`Machines`): `Change::Role`. Appended to types every version reads, each in
the other side's shape (Rules for changing the protocol, below): `Present::you` and `ask_order`, `MemberInfo::you`,
`SessionInfo::role`, `InviteInfo::expires_in` and
`AskOutcome::TurnedDown`'s `by`. The capabilities `"control-news"`
(`ControlMoved`, `HandBack` and the keys-go-nowhere notice) and
`"access-news"` (`AccessChanged`). No variant number moves.
A client of 19 or older is sent exactly what 19's daemon sends: the
daemon's words in `Error` and `InviteEnded`, no `ControlMoved`, no
keys-go-nowhere notice, no new change, and every type in its own shape
(the proto tests
`presence_members_and_invites_in_the_shapes_of_19_and_20_are_these_bytes`,
both ways, and
`version_20s_messages_are_never_for_an_older_peer_and_its_changes_come_last`);
the daemon's writer drops any message a peer's version can't read, as a
last guard (`ServerMsg::since`). A client of 20 against a daemon of 19
says less: no control news, handing
back only stops driving (`ReleaseControl`), asks in the order the
presence lists them, the role in a session the one given at joining,
and who has access read again as before.

Version 19 is 18 with `MemberRole`, appended after
every other client message and answered `Done`; the capability
`"roles"`. No type both versions read changes: `Present` and every
answer are 18's, so nothing is shaped by version for it, and a client of
18 is sent exactly what 18's daemon sends (the proto test
`version_19_appends_member_role_and_moves_nothing_version_18_reads`).

Version 18 is 17 with asks to drive that end and say how: `TurnDown`,
`CancelAsk` and `AskControl`, appended after every other client message,
`AskEnded` and `AskWithdrawn` (with `AskOutcome`), appended after every
other server message, and `asking` appended to `Present`; the capability
`"asks"`. Its daemon drives by person, not by window (D26; Control per
terminal, below), and takes `Instance` without reading it. Nothing else
moves.

Version 17 is 16 with updating a machine through its daemon: `Update` and
`LastUpdate`, appended after every other client message, and the answer
`LastUpdate` (with `UpdateReport` and `UpdateEnd`), appended after every
other server message; the capability `"update"`. Nothing else moves.

Version 4 was built for the native app, which shows many terminals over
one connection per machine; versions 1 to 3 served
one terminal per connection, with no request ids. Versions 5 to 8 are
version 4 with what M4 adds (Status, above): 8 is 7 as pairing and
joining with a key code merged it, each one's messages appended after the other's, so no
version 7 build mis-reads it; 9 is 8 with the structure documents
(Structure, below): `SessionInfo` gains `structure`, `Snapshot` gains
`pins`, and `Arrange`, `EditPins`, `Change::Structure` and `Change::Pins`
are appended at the end of their enums, so no other message's number moves;
10 is 9 with `program` appended to `TerminalInfo`, and nothing else moved,
the restart messages least of all, so `yori restart` still moves a daemon of
version 8 or 9 (and 10: versions 11 to 13 kept them as they are too); 11 is
10 with `LeaveForGood` appended after every other message; 12 is 11 with
`AttachWithHistory` and `History` appended; 13 is 12 with `Instance`
appended, then `refused` appended to `MachineInfo` and `MachineReached`
appended after every other message; 14 is 13 with `Change::Machines`
appended after the other changes; 15 is 14 with `ssh`
appended to `MachineInfo` and `MachineSsh` appended after every other
message; 16 is 15 with `Looking` appended after
every other message and `looking` appended to `Present`, and nothing else
moved: the restart messages are as version 8 encoded them (`RESTART_GOLDEN`
unchanged), and so did 17 to 39, 0.1.1's; everything below is version
39.

### Channels

- **Channel 0** carries requests and their answers, and events (below).
- **`Attach` opens a channel** for one terminal: the daemon takes the
  lowest free number from 1 to 256, and the channel's first message is
  `Attached`, with the request's id: a successful `Attach` is answered on
  the **new channel**, not on channel 0 (a refused one is answered on
  channel 0). Everything about that terminal comes
  on its channel (its redraws, output, presence, notices, its end), and
  everything for it goes there (input, sizes, control, credit).
- **At most 256** channels (terminals and transfers) are open on a connection at once;
  attaching a 257th is refused (`at most 256 channels can be open on
  one connection: close one first`). A terminal is attached at most once
  per connection (`pair/1 is already attached on this connection, on
  channel 3`).
- **Closing a channel detaches.** The client sends `Close` on it; the
  daemon detaches it (it stops watching it, and driving it if it did)
  and answers `Closed`, the channel's last message: whatever
  ran on it (a transfer, a chat's watch) has stopped by then, so nothing
  of it comes after, and only then is the number free again, so nothing
  of it reaches a channel opened next with that number. `Leave` closes every channel the connection has
  open in that session the same way, each answered `Closed`. A channel the
  daemon ends (`Exited`, `Lost`) stays open, sending nothing more, until
  the client closes it: only then can its number go to another terminal,
  so nothing the client sent for the old one reaches a new one. `Close` on
  a channel that was never open is answered `Closed` too.
- Input on a channel that isn't open is dropped, as a watcher's is; a
  request on one is refused. A request on a terminal's channel, or a
  terminal's message on channel 0, is refused (`Subscribe goes on channel
  0, not a terminal's channel`).

### Requests and answers

Every message with an `id` is answered **exactly once, on the channel it
came on** (a successful `Attach` on the channel it opens): by its reply (`Done` if it has none of its own), or by `Error {
id: Some(id), message }` (from version 20, `Refused` where the daemon
says why as a value; in major 1 its cases are `NotNow`, the
orchestration requests' (Version 25, above) and `NotThere`, nothing at a
listing's or a read's path, told only to a client that lists
`not-there`: Exec, files and put, below), and a refused request changes
nothing. An
`Error` without an id is a notice: a terminal is unreachable, or a message
couldn't be sent (too big for a frame). Errors never end the connection,
except a failed handshake. A connection's requests on channel 0 are
handled one at a time, in the order they came, so their answers come in
that order, but for a `DeletePath` with `recursive`: it may take minutes, so
it is only begun in its turn, and answered as it ends, what was asked after
it answered meanwhile. A client matches answers by id. They are handled apart
from the terminals' channels, whose messages (input, credit, control,
`Close`) are handled as they come: a slow request (`Create` starting a
holder, `Handover`, `Status`) holds up no channel.

A terminal address is `<session>/<terminal>`, `<session>` for a session with one
terminal, or an id (`#` and 16 hex digits). A fork requires the id.

| Client → daemon, channel 0 | Effect |
|---|---|
| `Subscribe { id, session?, after? }` | Reply `Snapshot { id, epoch, seq, sessions }`: the sessions the connection may see (or only `session`), then an `Event` for every change after it (Events and snapshots, below). With `after` (`Resume { epoch, seq }`): `Resumed { id, seq }` and the events since, if still kept; otherwise `Missed`, then the `Snapshot`. Replaces any subscription the connection had. |
| `Create { id, name?, command?, cwd?, cols, rows, keep?, conversation? }` | Owner of the machine only. Starts a new session, named after its folder (`cwd`, a full path: a relative one is refused with `Error`, never taken for another folder; else the daemon's home; its repository's name, else the folder's; `api`, then `api-2`), with one terminal running the program (the user's shell by default), called `name` or only numbered, and kept if `keep` says so, or, with no `keep`, if the daemon's `keep_by_default` does (sessions.md, Exited and kept terminals, and Settings). With `conversation` (version 37: `Conversation { program, id }`), its program runs that agent's conversation: refused with an `Error` in the daemon's words when the id is longer than 64 characters or isn't printable ASCII without spaces, when `program` isn't a catalog id (lower-case letters, digits and `-`, at most 32), when the id isn't one whole argument of `command`, and while that conversation runs in a terminal on the machine or is being started (`that conversation is running in api/2`), checked and its place taken in one step, so of two starts at once one starts. Reply `Created { id, terminal }`, its address (`api/1`, `api/build`). |
| `Start { id, session, name?, command?, cwd?, cols, rows, keep?, conversation? }` | Owners and Editors of the session (Viewers get `Error`). Start another terminal in it, with the next number and `name` if given (unique in the session, never a number, not starting with `#`, no `/`), kept as `Create`'s `keep` says, in `cwd` (a full path, as for `Create`). A member (a grant of some sessions) may run at most 16 terminals they started in one session (`MEMBER_TERMINALS`), counting those running, those lost and kept (they come back) and their starts in progress, all checked and held in one step: the 17th is refused (`you already run 16 terminals in pair`). Its `conversation` (version 37) is checked as `Create`'s, in the same step. Reply `Created`. |
| `ForkConversation { id, terminal, cols, rows, keep }` | Major 1, `fork-conversation` only. An Owner asks to fork an exact live terminal's saved conversation. The daemon checks current ownership, private source and native chat/folder facts through checked holder spawn, refusing helpers. The original stays running. Reply `ForkCreated { id, session, terminal }` contains exact new IDs; `Error` is a pre-dispatch refusal; `ForkUncertain { id }` means a child may exist. No listing lookup or automatic retry. Neither request nor reply carries the conversation ID. See [the fork design](designs/fork-conversation.md). |
| `Join { id, session }` | Become a member of the session, with the role the grant gives there. Reply `Joined { id, session }`. (Attaching to, starting or creating a terminal joins its session too; a connection stays a member until it leaves or hangs up.) |
| `Leave { id, session }` | Stop being a member of the session: every channel this connection has open on one of its terminals is closed, each answered `Closed` (its last message, its number free again), so it stops watching and driving all of them, and it leaves the session's member list (subscribers are sent `MemberLeft`); then `Done`. Leaving a session it may see but isn't in is `Done` too, and changes nothing. A session that is gone (its last terminal ended, its channels still waiting for `Close`) is named as it was, by name or id: those channels are closed the same way, then `Done`; with none left to close it is refused as any session that doesn't exist. Hanging up leaves every session it is in the same way. |
| `Attach { id, terminal, cols, rows }` | Watch the terminal at that address, joining its session, on a channel of its own (above): `Attached` comes there. Refused on channel 0 if the screen is too big to send in one frame (sessions.md, Screens). |
| `AttachWithHistory { id, terminal, cols, rows, lines }` | `Attach`, with the terminal's history from before (only to a daemon that lists `"history"`): the newest `lines` of its scrollback (rounded up to 100, 1,000 or 10,000), held at 10,000 (`MAX_HISTORY_LINES`) and 4 MiB (`MAX_HISTORY_BYTES`), come as `History` right after `Attached`, before anything else on the channel (History before attaching, below). Allowed and refused exactly as `Attach` is. |
| `Instance { id }` | Retired (version 18; D26). Versions 13 to 17 said which client a connection is, so that driving came back to the client that drove. Since driving is between people, not windows, a daemon of this version takes it and passes over it (no answer, nothing changes), and this build's clients don't send it. It stays in the enum so no later message's number moves, until the reset to 1. On a terminal's channel it is refused (`Instance goes on channel 0`). |
| `Kill { id, terminal }` | Ends the program of the terminal at that address: an Owner any, an Editor one they started (from any connection with the same key: Sessions, ids and grants, below). `<session>` alone with several is refused, listing them, and so is a terminal that has already ended. Reply `Done` once it is asked to end; refused while it is unreachable, or while the daemon is connecting to its holder again (its connection broke, or a restart in place failed), or once the daemon is handing over, since nothing could tell the program (sessions.md, Lifetime and recovery); its watchers get `Exited` once it has (sessions.md, ending a terminal), and it stays listed, exited, until removed, ended by the caller (A checked end, below). |
| `EndChecked { id, terminal, others }` | 0.1.4, `"checked-end"`, major 1 only: ends it as `Kill` does, but only if nobody but the caller's connection and `others` is on it, checked by the daemon at that moment; refusals are values (A checked end, below). |
| `KillAll { id, session }` | End every running terminal in it (those that already ended are left as they are): an Owner, or an Editor who started every one. All or none, decided under one lock: one refused, unreachable, waiting for its holder to be connected to again or being started refuses it whole, and nothing ends. Reply `Done`. |
| `Remove { id, terminal }` | Take an exited terminal, or a `lost (kept)` one, off its session's list (`yori rm`): an Owner any, an Editor one they started. One still running is refused. Subscribers get `TerminalRemoved` (and `SessionRemoved` with the session's last terminal). Reply `Done`. |
| `Keep { id, terminal, keep }` | Mark a running terminal kept, or not (`yori keep`): an Owner any, an Editor one they started; one that has ended is refused, but for a `lost (kept)` one, which `keep: false` takes off the list (it never comes back, as any lost terminal) and `keep: true` leaves as it is. Its listing's `keep` changes (an event). Reply `Done`. |
| `Status { id }` | Owner of the machine only. Reply `Status { id, status, limits }`: the daemon's build and pid; its holders (which one is current, which drain, the holder protocol revision spoken with each (revision 9 for a holder of major 1), which aren't answering and why); its terminals (the holder each runs in, why its screen is approximate if it is, whether it is unreachable); the terminals lost since it started; those whose program ended while no daemon was running, with their exit codes; and the limits (below). |
| `Update { id, version? }` | Owner of the machine only, over the network too (version 17). Update this machine to release `version` (`0.2.0`, a leading `v` allowed; none: the latest). The daemon starts its own `yori update [<version>] --report <home>/update.json`, detached (its own session, without any terminal's token, its output appended to `<home>/update.log`), and answers `Done` once it has: that process fetches the release, checks its signature with the key built into it, and restarts the daemon onto it in place, every terminal kept, as `yori update` at the command line. Refused while an update runs, for a version that isn't `major.minor.patch`, and by a daemon with no binary of its own (in-process ones). What is installed is decided by the release's signature, never by who asked. |
| `SessionHistory { id, session, before?, limit }` | Version 22, `"session-history"`. Owner of the machine only, over the network too, as `Trust`: anyone else is refused exactly as for a session they may not see (`no session called "api"`). The history of `session` (a name or `#id` of a live session, or the `#id` of one removed whose history is kept, `SessionsEnded`): reply `SessionHistory { id, entries, more }`, the newest `limit` entries (at most 500, `MAX_HISTORY_PAGE`) with a number below `before` (or the newest of all), oldest first; `more` says older ones are kept (ask again with `before` the first one's number). Session history, below. |
| `SessionsEnded { id }` | Version 22. Owner of the machine only. The sessions removed whose history is kept (30 days after each ended): reply `SessionsEnded { id, sessions: [EndedSession { id, name, ended, entries }] }`, the one that ended last first, `ended` in milliseconds since 1970. |
| `LastUpdate { id }` | Owner of the machine only (version 17). Reply `LastUpdate { id, update? }`: how this machine's last `Update` went, as the daemon answering read `update.json` (usually the new build's, after the restart): `UpdateReport { asked?, started, ended? }`, `ended` `None` while it runs, else `Updated { version }` (the version it runs now, `0.2.0+a1b2c3d`) or `Failed { why }` (nothing was installed; the old build runs on). One whose updater is gone without saying failed. `None`: never updated so, or the record says it ended in a way only a later release can read. `Status` doesn't carry it, as `Status` never changes (Rules, below). |
| `Handover { id, successor, force, check }` | Major 1 only: in legacy, where `successor` is a `BuildInfo` and only 0.1.1 says one, every hand-over (this and `HandoverInPlace`, with `force` too) is refused, changing nothing, naming the release the daemon runs: `this machine runs Yori 0.1.2, whose files 0.1.1 can't read: install 0.1.2 or later`. Owner of the machine only, and never over the network (it hands over to a binary started on this machine). `successor` is a `Successor` (what that build speaks and reads: Major 1, below). The daemon decides: it refuses a successor that can't take over (the successor check, below). With `check` it only answers. Otherwise it saves every screen (`state/restart.state`), lets go of its holders, removes its socket, replies `HandoverOk { id, terminals }`, and exits once this connection closes. New terminals are refused from then on. |
| `HandoverInPlace { id, successor, force }` | Major 1 only, as `Handover`. Owner of the machine only, never over the network; only to a daemon whose `Welcome` lists `"in-place"`. `Handover` without `check`, the successor checked first. The daemon decides how. One its service manager started (`yori daemon --service`) claims the handover (another request meanwhile is refused), copies **the binary it was started from** (never a path a client names: `successor` only says which build that file must be) to that build's private copy (refused, changing nothing, unless it is `successor`), hands over as `Handover` does but keeps its socket and its lock and stops accepting (connections wait in the backlog), replies `HandingOverInPlace { id, terminals }`, and once this connection closes, or 5 s after the answer if it doesn't, execs that copy in its own process: the next build answers on the same socket with the same pid. If the exec fails it carries on as the build it was, unsealed (architecture.md, Restarting in place). Any other daemon hands over exactly as `Handover` does and replies `HandoverOk`; the asker then starts the successor. |

| Client → daemon, a terminal's channel | Effect |
|---|---|
| `Input(bytes)` | No id, no answer. Delivered if this connection's person drives the terminal (D26: every connection of that person types, and this one leads from then on: the terminal takes its size), or if nobody drives it and this connection may drive (an Owner or an Editor, its key not being taken away just then): then it takes it, and the keys are sent. Otherwise dropped, and a client of version 20 is told so once per streak (`Notice::KeysGoNowhere { driver }`: Control per terminal, below), which the client says; an older one is told nothing. An unreachable terminal's driver gets an `Error` notice. While the daemon is connecting to the terminal's holder again (its connection broke, or a restart in place failed: sessions.md, Lifetime and recovery), its input is held, at most 64 KiB (`MAX_HELD_INPUT`), and sent to the holder in order once it is reached, before any later `Input`; one that would go past that is refused whole and closes the latch as below (`Notice::InputStopped`, then `Notice::InputTakenAgain` once the held input has been sent). If the holder turns out unreachable, or the terminal ends first, the held input is dropped and each connection that sent it (or was refused meanwhile) gets an `Error` notice (`… is unreachable: …; your input wasn't delivered`, as for input to an unreachable terminal, or `pair/1 ended while the daemon was connecting to its holder again; your input wasn't delivered`). A known limit: input already sent toward the holder when its connection broke (queued to that connection, or on its way) can be lost without a word, and isn't sent again, since the holder's `Wrote` counts what it wrote to the PTY, not what of the connection's bytes reached it, so resending could type some twice. No new message. Any size a frame takes (a paste): the daemon passes it to the holder in pieces of at most 64 KiB, in order. At most 16 MiB (`MAX_WAITING_INPUT`) of input may wait for a terminal's program (sent to its holder and not yet written to its PTY: a paste into a program that reads slowly, or not at all), so any one `Input` fits when nothing waits, and at most 64 MiB (`MAX_HOLDER_INPUT`) for all the programs of one holder together, counted only past the first 64 KiB (`INPUT_FLOOR`) a terminal has waiting: one holder serves every session's terminals, so a member flooding their own can't stop typing in another session. One that would go past a bound is refused whole, none of it sent, and the terminal's latch closes: every `Input` to it is refused, whoever drives, until the program has read everything that waited for it, whatever the others have. One refused only by the holder's bound with nothing of its own waiting (more than 64 KiB at once while other terminals fill the holder) is refused just that `Input`, with a notice of its own each time (version 20: `Notice::InputRefusedOnce`; before, an `Error` notice, `yori_proto::input_refused_once`: `pair/1: this input wasn't delivered: too much input is waiting on this machine; smaller input still gets through`, matched whole by clients; either way shown only until keys go again, since no notice of input taken again follows), and no latch closes, so nothing another session does keeps it refusing. At worst 64 MiB and (64 KiB and 6 bytes) for each terminal wait; just after the daemon watches a terminal again (a restart, its holder reached again) the count starts afresh while what was sent before still waits in the holder, so for a moment the memory really used can be up to twice that. Each connection whose `Input` the latch refuses gets one notice, about this terminal only (version 20: `Notice::InputStopped`; before, an `Error` notice, `pair/1 isn't taking more input for now: this input wasn't delivered, and none will be until it does again (you'll be told)`, `yori_proto::input_stopped`), and each of them another when it is let go (version 20: `Notice::InputTakenAgain`; before, an `Error` notice, `pair/1 takes input again: your input is delivered again`, `yori_proto::input_taken_again` of the address `Attached` gave, which clients match whole to tell it from a refusal: it refuses and loses nothing; no other notice ends in `INPUT_TAKEN_AGAIN`). A client of 20 words them itself, naming the terminal as `Attached` did. One whose channel lost that second notice, falling so far behind it was redrawn, is sent it after the redraw; in a narrow race with that redraw it may come twice, which is harmless: it refuses nothing, and a client only clears the refusal it showed. A connection that stops watching the terminal is told nothing more of its latch. So the program always reads what was sent, in order, up to the first refusal, and nothing of it is ever reordered. If what was sent leaves the program inside a bracketed paste (`ESC [200~` with no `ESC [201~` after it, however the pieces split them), the daemon sends `ESC [201~` itself as the latch closes (6 bytes past the bound), so the program never waits in paste mode for an end the latch would refuse; a paste open when the daemon watches the terminal again (a restart, its holder reached again) is forgotten, not ended. The bound needs a holder of revision 6 (below); one of an older build isn't bounded for as long as it runs. |
| `Resize { id, cols, rows }` | Records this member's size; the terminal follows its lead's size only (D26): the driving person's connection that last typed, or that sent a size while it looks at the terminal (`Looking`), which makes it the lead. A size above the ceiling of 1000 × 500 (also in `Create`, `Start` and `Attach`) is held at the ceiling in each direction it exceeds, not refused, and `Attached` and `Presence` say the size the terminal really is, which the client fits. Only a size with 0 columns or rows is refused, and changes nothing. `Done`. |
| `TakeControl { id }` | For this terminal only: granted at once if nobody drives it or the caller is an Owner (take); its own person driving it already, nothing changes; otherwise it is an **ask** of the person who drives it (an Editor asks: Asks, below), and every connection of theirs gets `ControlRequested`. Viewers are refused, and so is anyone once its program has ended (`pair/1 has ended: nobody can drive it`); a refusal changes nothing. `Done`. |
| `ReleaseControl { id }` | Stop driving this terminal: its person's connections all stop, and nobody drives it (every ask ends, `Ended`; `ControlMoved { Released }`). `Done`. |
| `HandBack { id }` | Version 20, `"control-news"`. The driver hands back: the daemon gives this terminal to the person who drove just before its person did (Control per terminal, below), to a connection of theirs that watches it and may start driving now (guarded: never a key whose trust is being changed or taken away), the one that looks at it if any; else nobody drives it and every ask ends. `ControlMoved { HandedBack }` tells every watcher which. From anyone not driving it changes nothing. `Done`. |
| `GiveControl { id, to }` | Its driver or an Owner hands this terminal to `to`, a member who watches it and may drive now (hand over; `ControlMoved { Handed { by } }`); one who doesn't watch it, a Viewer, or one whose key may no longer drive is refused, and so is every hand-over once its program has ended (as `TakeControl`). To another connection of the person who drives, it only makes that one the lead. `Done`. |
| `AskControl { id }` | Version 18, `"asks"` (the app's `drive.ask`): ask the person who drives, never taking, as an Editor's `TakeControl` does: for an Owner who'd rather ask. Nobody driving, it drives at once, as `TakeControl`; its own person driving, nothing changes. Viewers are refused. `Done`. |
| `CancelAsk { id }` | Version 18, `"asks"`: this connection's person takes back their ask: it ends, `AskEnded { Cancelled }` to the asker, `AskWithdrawn { Cancelled }` to the driver. Refused when they aren't asking (`you aren't asking to drive pair/1`). `Done`. |
| `TurnDown { id, by }` | Version 18, `"asks"`: the driver says "Not now" to member `by`'s ask: it ends (`AskEnded { TurnedDown }` to them, `AskWithdrawn { TurnedDown }` to the driver), and their person's next ask of this terminal is refused for 10 s (`NOT_NOW_WAIT`), saying who and when: to a client of version 20 as `Refused { id, refusal: NotNow { by, seconds } }`, which it words (`alice said not now: ask again in 7 s`), to an older one as an `Error` in those words. Refused from anyone but a connection of the driving person (`only the driver can say not now`), and for anyone not asking (`kai isn't asking to drive pair/1`). `Done`. |
| `Credit { bytes }` | No id, no answer. The client has fed this many more of the channel's bytes to its screen (below). |
| `Looking { looking }` | No id, no answer (version 16). Whether this connection's person looks at this terminal now: the app's focused pane of the tab shown in a window that isn't minimised, or a `yori attach` window while attached. A report that decides nothing (Looking at a terminal, below): taken only while the connection watches the terminal, at most 4 a second from one connection, told to its watchers in `Presence`, never an event. On a channel that isn't open, or a transfer's, it is dropped, as input is. |
| `Seen { turn }` | No id, no answer (version 24). This connection's person has seen the terminal's agent up to `turn`: its tab viewed in the app, or a `yori attach` window with the focus, once that many turns had ended (Version 24, above). Taken only while the connection watches the terminal; the daemon keeps the highest per person, never lowered and never past the turns counted, and tells it only to that person's subscriptions (`AgentInfo::seen`), never past the turns its listing says (one seen before the listing says that turn is told once it does). Never sent to a daemon without `"seen"`. On a channel that isn't open, or a transfer's, it is dropped, as input is. |
| `Close` | Detach (above). Answered `Closed`. |

Exec, files and put add these, below in "Exec,
files and put":

| Client → daemon, channel 0 | Effect |
|---|---|
| `Exec { id, argv, cwd?, env, stdin?, timeout? }` | Owner of the machine only. Runs a command on a channel of its own: `ExecStarted`, then `ExecOutput`, then `ExecEnded`. |
| `ReadFile { id, path, max_bytes? }` | Owner of the machine only. A file's bytes on a channel of its own: `Reading`, then `Data`, then `ReadEnded`. `max_bytes` (`"file-ops"`): 0 for the whole file, as big as it was when opened, or the most to send; without it, at most 8 MiB. |
| `WriteFile { id, path, size, unchanged?, create_new? }` | Owner of the machine only. Replaces a file (or makes it) atomically: `Ready` on a channel of its own, the client sends `Data`, then `Written`. `create_new` (`"file-ops"`, never with `unchanged`): only where nothing is, else `AlreadyExists`. |
| `CreateFile { id, path }` | `"file-ops"`. Owner of the machine only. An empty file where nothing is, else `AlreadyExists`. Reply `CreatedFile { id, file }`. |
| `CreateFolder { id, path, parents }` | `"file-ops"`. Owner of the machine only. A folder where nothing is, else `AlreadyExists`; with `parents`, every folder missing above it too, and a folder already there is as good as made. Reply `CreatedFolder { id, path }`. |
| `RenamePath { id, from, to }` | `"file-ops"`. Owner of the machine only. Renames or moves an entry, a symlink itself, to where nothing is, else `AlreadyExists`. Reply `RenamedPath { id, path }`. |
| `DeletePath { id, path, recursive }` | `"file-ops"`. Owner of the machine only. Deletes a file, a symlink itself or an empty folder for good; a folder with things in it only if `recursive`, else `NotEmpty`. Never `/`, a home or a folder one is in. Reply `Done { id }`, for a `recursive` one as it ends. |
| `EditFile { id, path, edits, unchanged? }` | Owner of the machine only. Exact replacements, in order, all or none. Reply `Edited { id, file }`. |
| `ListFolder { id, path }` | Owner of the machine only. Reply `Listing { id, folder, entries, cut }`. |
| `Put { id, terminal, name, size }` | An Owner of the terminal's session, or its driver. A file into the terminal's private folder: `Ready`, `Data`, then `Written`. |

This machine's key and who may connect (This machine's key
and who may connect, below):

| Client → daemon, channel 0 | Effect |
|---|---|
| `Key { id, new }` | This machine's name, fingerprint and key: reply `Key { id, key: KeyInfo { name, fingerprint, key } }` (`key`: the public key's 32 bytes). Refused if its key can't be read, saying why. With `new` (Owner of the machine, on this machine only: never over the network) a new key replaces it first, written to `device.key`. |
| `Net { id }` | Owner of the machine only. Reply `Net { id, net: NetStatus { listening, not_listening?, problems, connections, direct_paths } }`: the addresses it listens on (each `ip:port`; none when it doesn't), why it doesn't (or why not everywhere: `UDP port 4710 on 0.0.0.0 is in use`), what it couldn't use of its settings, key or trust store, each connection the trust store let in (`NetConnection { member, address, rtt_us, name, fingerprint, owner, sessions }`: where it came from, empty for one through a relay, which has no address of its machine; its round trip in microseconds), and whether it goes direct to the machines it reaches through a relay (`DirectPaths`: `On`, or `OffNetworksUnreadable` while the last look its daemon's process took couldn't read this machine's networks, when it goes through its relays alone and notices a move only when a relay stops answering; version 38). |
| `Trust { id }` | Owner of the machine only. Reply `Trust { id, trust: TrustInfo { devices, members } }`: `TrustedDevice { name, fingerprint, key, added, since, last_seen? }` (`added`: `Pair` or `Ssh`) and `TrustedMember { name, fingerprint, key, since, sessions: [MemberSession { session, name?, role }] }`. |
| `Untrust { id, who, session?, check }` | Owner of the machine only. Stop trusting `who` (a name, or a unique prefix of at least 8 hex digits of a fingerprint), entirely or only in `session` (a name or `#id`). Written down first, then applied to every connection with that key, and only then answered `Untrusted { id, untrusted: Untrusted { name, fingerprint, key, entirely, sessions, disconnected, watching, driving } }`: who (its key too, so a removal after a `check` can name exactly that key) and what ended. With `check`, nothing changes: it says what would. |
| `TrustName { id, who, name }` | Owner of the machine only. Call `who` `name` here; a name another key has is refused. `Done`. |
| `MemberRole { id, who, session, role }` | Version 19, `"roles"`. Owner of the machine only, over the network too, as `Untrust`. `who` (a member: a name, or a unique prefix of at least 8 hex digits of a fingerprint) has `role` in `session` (a name or `#id`) from now on, where they have a role already: Viewer or Editor (`Owner` is refused: `a member is a viewer or an editor`; a device is refused: `laptop is an owner of this machine (one of its devices): it has no role to change`; one with no role there: `kai has no role in api`). Written to `trust.json` first (when they were let in, and by which invite, kept), then taken by every connection with that key, as a changed grant is: a driver lowered to Viewer stops driving there and then, and every watcher is sent the new `Presence` (and, version 20, `ControlMoved { Lowered { by, owner: true } }`, naming this Owner only if its device is in the session, else "an owner"); their subscriptions are told `Change::Role`, and the machine's owners `AccessChanged` (version 20); while it is being applied, none of that key's connections starts driving (`can't start driving now`). Answered `Done` only once all of that is done; the same role again changes nothing and is answered `Done`. |
| `MovePrivate { id, terminal }` | Version 27, `"private-move"` (The private move, below). An Owner of `terminal`'s session (an address or `#id`) takes it out of that **shared** session into a new session of this machine of their own, named after the old one with the first free number (`api-2`), the terminal keeping its id, number, name, holder and screen. In one step: control of it ends, every other member's channel on it is closed with no word of why, their subscriptions hear a `TerminalRemoved`, and its pane leaves the shared session's structure; nobody else is told who moved it, and no history records it. An agent's helpers go with it, each the same way. Refused in the daemon's words for anyone else, a solo session, a terminal that has ended, a session's only terminal (or an agent and helpers that are all of them), a terminal that is its tab's only pane, an agent whose going with its helpers would close a tab, a helper on its own, and while handing over; a refusal changes nothing. Reply `MovedPrivate { id, session, terminal }`: the new session's id and the terminal's address there. |
| `TrustAdd { id, key, name }` | Owner of the machine, on this machine only (never a network connection). Trust `key` (32 bytes, an Ed25519 key that isn't weak) as a device called `name`, made unique (`studio-2`); one trusted already is left as it is. Reply `Trusted { id, device: TrustedDevice }`, once the daemon listens for it (at most 2 s). |
| `Machines { id }` | Owner of the machine only. The machines this home dials (asked again whenever a `Machines` event says they changed: Events and snapshots): reply `Machines { id, machines: [MachineInfo { name, fingerprint, key, addresses, gives, since, refused, ssh, seen_ago, let_in }] }` (`let_in`, chat's version: the letters this daemon keeps for that machine, `Letter { device, covers: Every | Session(id), machine_itself }`, who let this home in there, by session; `yori_proto::letter::letter_for` reads a session's own before the one for every session); `gives` is `Owner` (this home's key is one of that machine's devices) or `Sessions([MemberSession])`; `refused` is `MachineRefused { why, since }` once a client of this home was told that machine refused its key (`MachineReached`), until it lets one in again or is recorded again (`MachineAdd`, a pairing): its words, as peer text, and when it first said so; `ssh` is its SSH address, `SshAddress { address, port }` (the port only when one was given), or none (version 15; `MachineSsh`); `seen_ago` is how many seconds ago a client of this home last reached it (said hello there: `MachineReached` with no refusal), by this daemon's clock as it answers, so a client counts on from when it was told and never compares clocks (as `InviteInfo::expires_in`), or none if no client has since it was kept (version 28, `"machine-seen"`). It is kept in `trust.json`, written before the answer, so it outlives a restart and a crash, at most once every 30 s per machine (`MACHINE_SEEN_EVERY`), so it may be up to that much older than the last time a client said so. `MachineAdded` carries it too. |
| `MachineAdd { id, key, name, addresses, gives, let_in_by? }` | Owner of the machine, on this machine only, as `TrustAdd`: dial `key` as a machine called (about) `name`, made unique among the machines, at `addresses` (host names or IP addresses, with a port if it isn't 4710; at most 16 kept), giving this home `gives` there: `Owner` (it trusts this home's key as a device: `yori machines add`) or `Sessions([MemberSession])` (it let this home in with a key code: `yori join`). `gives` is a label of what that machine said; that machine decides. A machine known already keeps its name, gets these addresses first, and gives what it gave and this (Owner stays Owner; roles in sessions add up, the newer replacing the older in one session); this machine's own key is refused. A machine recorded again forgets that it refused this home (`refused`): it may trust it now. `let_in_by` (chat's version): the device a join's answer named as letting this home in, kept as a letter for each session `gives` names (every one, for `Owner`); none erases no letter kept; whether it is that machine's own device the daemon decides from the key. Reply `MachineAdded { id, machine: MachineInfo }`. |
| `MachineRemove { id, who }` | Owner of the machine only. Dial `who` (a name, the key, or a unique prefix of at least 8 hex digits of its fingerprint) no more. `Done`. |
| `MachineName { id, who, name }` | Owner of the machine only. Call machine `who` `name` here (a label: it is dialed by key); a name another machine has is refused. `Done`. |
| `MachineReached { id, key, refused }` | Owner of the machine, on this machine only, as `MachineAdd` (version 13). What a client of this home was told when it dialed the machine whose key is `key`: `refused: Some(why)`, that machine refused this home's key saying `why` (as its close said: Transports); `None`, it let this home in. Kept in that machine's entry (`MachineInfo::refused`; `trust.json`), written only when that changes what is kept, so every client of this home says the machine no longer trusts this one and none dials it again until something changes. Only what a machine said is kept: silence is never taken for a refusal. From version 28 (`"machine-seen"`) `None` is also kept as when the machine was last reached, by this daemon's clock as it is told (`MachineInfo::seen_ago`), unless the time kept is less than 30 s from it, so it is written at most that often per machine however many clients say it, and a refusal never is (it said no). A client says it as it reaches a machine (said hello there: the client crate once it has subscribed, the CLI as a command's dial gets in and for each machine `yori machines` finds online), about once a minute while it answers, and as a connection that answered to its end ends; the meaning is the same as before, so one is sent to a daemon of any version. A time alone changing sends no `Machines` event (as a device's last connection sends no `AccessChanged`): a client that reaches a machine knows it has, and the time is said only of one not reached now, read with the list. A machine this home doesn't dial is refused. From version 29 (`"reach-kind"`) a client tells a daemon that says it every reach by its kind instead (`ReachedMachine`, next), and a refusal still by this; `None` from an older client keeps its meaning above (it forgets a refusal). `Done`. |
| `ReachedMachine { id, key, kind }` | Owner of the machine, on this machine only, as `MachineReached` (version 29, `"reach-kind"`). What kind of reach of the machine whose key is `key` a client of this home tells: `GotIn`, it said hello there and was let in just now (the client crate once it has subscribed, the CLI as a command's dial gets in and for each machine `yori machines` finds online); `Answering`, a connection that got in earlier still answers (about once a minute); `Ended`, such a connection answered to its end. `GotIn` is `MachineReached` with no refusal: it forgets a refusal kept with the machine, and is kept as when it was last reached. `Answering` and `Ended` are kept as when it was last reached only while no refusal is kept, and change nothing while one is: such a connection may have got in before a refusal another client of this home was told, and ending after it must never undo it (S-035's cli kind; the daemon test `a_reach_told_after_a_refusal_forgets_it_only_when_a_client_got_in`). Sent only to a daemon that says `"reach-kind"`. A machine this home doesn't dial is refused. `Done`. |
| `MachineSsh { id, who, ssh }` | Owner of the machine, on this machine only, as `MachineAdd` (never from a network connection; version 15). Give machine `who` (a name, the key, or a unique prefix of at least 8 hex digits of its fingerprint) the SSH address this home opens its folders in an editor over, `ssh: Some(SshAddress { address, port })`, or with `None` take it away. An address is at most 255 bytes of printable ASCII (no whitespace, control characters or invisible Unicode), doesn't start with `-` (so it can never be read as an ssh option) and isn't made only of hex digits, 8 or more in pairs (an editor's remote authority may read that as encoded settings); a port is 1 to 65535 (`yori_proto::ssh_problem`); one that isn't is refused saying why, changing nothing. Kept in that machine's entry (`MachineInfo::ssh`; `trust.json`), written only when it changes what is kept, which sends the `Machines` event (Events and snapshots). `MachineAdd` and a pairing keep it; `MachineRemove` forgets it with the machine. `yori connect` sends it right after its `MachineAdd`, with the destination it was run with. `Done`. |

Pairing (The pairing exchange, below):

| Client → daemon, channel 0 | Effect |
|---|---|
| `PairOpen { id }` | Owner of the machine only. Opens a **pairing window** here, on a channel of its own, answered once the daemon listens for it (refused, saying why, if it can't listen): `Pairing { id, pairing: PairingInfo { name, fingerprint, window_secs: Some(300) } }` first there. The window lasts 5 minutes or one pairing, whichever ends first; one window at a time per machine (a second is refused: `a pairing window is already open on this machine`). Each machine that dials in on `yori-pair` meanwhile is shown as a `PairCode`, to answer with `PairConfirm`; each such attempt's end is a `PairEnded`; three of them refused or failed close it (an attempt that ends before its code is shown doesn't count among those, and is told as a `PairNotice`; ten that reached the exchange close it too, and an address that made three is turned away: everything before the code, from the stream opening to the exchange, has one 10 s budget, so nobody holds the window's one slot longer; and an address's next attempt waits the spacing from when its last one ended). Closing the channel (or the connection) closes the window. |
| `PairDial { id, address, key?, fingerprint?, both, name? }` | Owner of the machine only. Pairs with the machine at `address` (a host name or an IP address, with a port if it isn't 4710), which must have a window open, on a channel of its own (`Pairing` first, `window_secs: None`): this daemon dials it with this machine's key on `yori-pair` (expecting `key`, if given, or a key with `fingerprint`, as a machine announced itself nearby: any other refused in the TLS handshake, before anything of pairing is said; this machine's own key is refused), runs the exchange as the dialer, shows the code (`PairCode`) and takes `PairConfirm`. Before anything of pairing is said it checks this home has room to record it (`MAX_MACHINES`, and with `both` the devices limit), so a full trust store refuses up front. When both people said yes and the other side said `Paired`, it records the machine (giving Owner) at `address` and the addresses that machine reported, called `name` (else what it calls itself, made unique); with `both`, the other machine as a device too (added by pairing). Then `PairEnded`, `PairClosed`. |
| `Nearby { id }` | Owner of the machine only. The machines announcing on the LAN, as the daemon finds them within 3 s (at most 64, this machine's own key left out): reply `Nearby { id, machines: [NearbyMachine { name, fingerprint, addresses, tag? }] }` (`addresses`: `ip:port`; `tag`: a live key code's). A daemon running inside another program looks for none, and says so. One look: a client that shows the machines nearby as they come and go asks a daemon that says `"nearby-pushed"` to watch instead (`WatchNearby`). |
| `WatchNearby { id }` | Owner of the machine only (version 30, `"nearby-pushed"`). Watches the machines announcing on the LAN, on a channel of its own: `WatchingNearby { id }` first, once the daemon looks, then a `NearbyFound` for each machine as it is found (those the daemon knows of already at once) and a `NearbyGone` as each goes (A watch of the machines nearby, below). The daemon looks for as long as some watch lasts and no longer: a watch ends when its channel is closed (`Close`, answered `Closed`) or its connection ends. A connection may watch more than once (one ended and another begun needn't wait for the first one's `Closed`); every watch shares the one looking. At most 64 machines at once, this machine's own key left out. Refused on channel 0, as `Nearby` is: by a daemon whose `lan` is off (`lan = false` in config.toml), and by one running inside another program. Sent only to a daemon that says `"nearby-pushed"`. |
| `Worktrees { id }` | Owner of the machine only (version 34, `"worktrees"`; A machine's worktrees, below). Reply `WorktreeList { id, searched_at, cut, now, generation, repositories }` (`"worktree-sizes"`): the linked worktrees of the repositories the daemon found under its home, each one's facts read with git as it answers and its size on disk where measured, and once more under the same `id` when any size was lacking. |
| `RemoveWorktree { id, path, force, delete_branch }` | Owner of the machine only (version 34, `"worktrees"`). Removes the linked worktree at `path`, one the daemon lists, never a main checkout; `force` is git's `--force`, once; with `delete_branch` its branch is then deleted if git finds it merged. Reply `WorktreeRemoved { id, branch, generation }`, or an `Error` in git's words with nothing changed. |
| `Ports { id }` | Owner of the machine only (0.1.7, `"ports"`, major 1 alone; A terminal's ports, above). Every TCP port this user's processes on the machine listen on, looked up now: reply `PortList { id, ports }`. A member is refused: `only an owner of this machine is told the ports its programs listen on`. |
| `UsageId { id }` | Owner of the machine only (0.1.29, `"usage-id"`, major 1 alone; `GetUsageId` on the wire). The machine's usage ID, made the first time it is asked for, and the system its daemon was built for: reply `UsageId { id, usage_id?, system? }`. A member is refused, and none is made. The app asks only when it is about to report usage. |
| `ChatWatch { id, session }` | Anyone with a role in `session` (version 39, `"chat"`; Chat in a session, below). Watches the session's chat as this connection's device, on a channel of its own: `ChatWatching { id, status, session, held }` there, then `ChatItem`, `ChatNews` and, as its last, `ChatEnded`. One asked for as its session ends is refused `NoSession` or ends `ChatEnded(SessionEnded)`, never left waiting. Refused on channel 0. |
| `ChatOpen { id, session, public_state }` | Anyone with a role (version 39). Opens the session's chat with the public state of a chat this device made, naming this machine's relay identity: `Done`, or `ChatRefused` (`AlreadyOpen`, `Invalid`, `TooBig`, `OwnersOnly`, `NotNext` for an id not beginning with the session's `next`, `NotKept`, `Waits`). |
| `ChatPost { id, session, post }` | A device in the session's chat (version 39): `ChatPost::ToChat(bytes)`, `Add { commit, welcome }` or `History { to, piece }`. `ChatPosted { id, order, at }` once it is held for every device it is for, or `ChatRefused` with nothing passed on: a message while the relay's request to remove a device waits for its commit `CommitFirst { epoch }`, a commit that adds, removes and carries nothing `EmptyCommit`, a message or piece of history the machine has no room for `MachineFull { most }` (Held and kept, below). |
| `ChatKeyPackages { id, session, packages }` | Anyone with a role (version 39): these are this device's key packages for the session's chat, at most 8, in place of any held. `Done`, or `ChatRefused` (`NoChat`, `TooBig`). |
| `ChatKeyPackage { id, session, device }` | A device in the session's chat (version 39): one key package of `device`, given once. `ChatKeyPackage { id, package }`, or `ChatRefused` (`NoKeyPackage`, `NoRole`, `NotInChat`). |
| `ChatTaken { id, session, chat, through }` | Anyone with a role (version 39): this device took, and kept, every item of the chat `chat` (its id) up to order `through`; they are held for it no longer. `Done`. A chat that isn't the session's now (it ended, and one was opened afresh, counting its items from 1 again) changes nothing, and is answered `Done` too: so a client still finishing the one that ended lets go of nothing of the new. |
| `ChatCannotFollow { id, session, chat, epoch, why }` | A device in the chat (version 39): this device can't follow the chat `chat`, as `why` says (`Commit`, `Missed`, `NoState`, `Welcome`), at `epoch`, the epoch it was told. Taken as for a device that fell behind, of the device the connection's transport proved alone (D3): it is asked out of the chat, held back from being let in again, and let in again; acted on for an epoch at or after the device's last let-in and at or before the chat's, once, and changing nothing otherwise. `Done`; `CommitUnknown` for a `Commit` report of an epoch no commit is recorded for among the latest 64; `NotInChat` for a device not in the chat. A chat that isn't the session's now changes nothing, and is answered `Done`. |
| `ChatDrop { id, session }` | A device of an owner of the session's machine (version 39): drops the session's chat stuck there, its status `Waits` for files that can't be read or relay keys that can't be loaded, read again first. `Done`, or `ChatRefused` (`OwnersOnly`, `NotStuck`, `NotKept`). Never asked again but by a person (Chat in a session, below). |
| `ChatRead { id, session, chat, through }` | Anyone with a role (version 39): this device's person has read the chat `chat` (its id) through the item with order `through`. The chat relay raises that person's read mark to it, never lowering it and never past the chat's newest order, counts again what they haven't read, and tells each of their watches (`ChatNews`, `ChatInfo::unread`). `Done`; a chat that isn't the session's now changes nothing and is answered `Done` too. |

The structure documents (Structure, below):

| Client → daemon, channel 0 | Effect |
|---|---|
| `Arrange { id, session, edit }` | Owners and Editors of `session` (a name or `#id`; Viewers are refused: `only owners and editors change pair's layout`; the role is the one the grant gives as the edit is applied, under the sessions' lock). One edit to its structure, applied after every edit before it, or refused saying why, changing nothing. Reply `Done`, sent only once this connection's subscription (if it has one) has been sent the change as a `Structure` event, so the answer never overtakes it. Refused while the daemon hands over (`the daemon is restarting; try again in a moment`), decided under the same lock as the last write of the structure, so no edit is answered and then lost. |
| `EditPins { id, edit }` | Owner of the machine only (`only an owner of this machine can pin its folders`). One edit to its pins and groups, likewise: `Done` after the `Pins` event. |
| `LeaveForGood { id, session }` | A member only: a key with a role in `session` (a name or `#id`) gives that role up (Leave gives up access). Only the asking key's own role goes, written down first, then applied as `Untrust` of that key in that session would be: its other connections are detached from the session (`your access to pair was removed`), or closed saying why when that leaves them nothing; this connection leaves the session, stays open, and is answered `Done`, with the trust store free for every other change and within a bounded wait (one that doesn't read holds up only its own answer), before the daemon decides again whether it listens. Left with nothing here, its key no longer trusted, the daemon decides that only once this connection has ended (its client closes it, answered) or 5 s have passed: with nobody left to let in it stops listening, which closes every network connection at once, and with each what the transport hadn't sent yet, so the answer always arrives first. Joining again needs a new invite. Refused for this machine's own socket and an Owner of the machine (`there's no access to give up`), and for a session the key has no role in. |

| Client → daemon, a pairing's channel | Effect |
|---|---|
| `PairConfirm { attempt, yes }` | No id, no answer. The person's answer to "does the other screen show the same code?" for the attempt `attempt` (its `PairCode`'s): only `yes: true` is a yes. An answer naming another attempt (typed before its code was shown, or late for the one before) is passed over and never counts. Anything else on the channel is refused; `Close` closes it. |

| Daemon → client, a pairing's channel | Meaning |
|---|---|
| `Pairing { id, pairing }` | The first message: this machine's name and fingerprint, and the window's seconds (none when dialing). |
| `PairCode(PairCode { attempt, peer: PairPeer { name, user, fingerprint, key, address }, both, code })` | The code to compare, for the attempt `attempt` (a random id, which the answer names) (`code`: six digits, whose `Debug` prints `[secret]`), and the other machine as it says it is (its key as TLS proved it; where it dialed in from, or was dialed, empty for one that came through a relay). `both`: each machine will be an owner of the other. |
| `PairConfirmed` | The other side's person said yes. |
| `PairEnded(PairEnd)` | One attempt ended: `Paired { name, fingerprint, let_in_by }` (the other machine, as it is called here now, and the device that let this machine in there as the other side named it, kept already; none from a side that named none, a dialer without `both`; `let_in_by` chat's version), or `Refused(why)` (`the codes didn't match: nothing was paired`, `the codes weren't confirmed in time: nothing was paired`, `another pairing is in progress on that machine: …`), nothing recorded: what the other side refused with is written for this side to show as it is, "this machine" being this one and "that machine" the one that refused (#240). |
| `PairNotice { why }` | A window's other news, which ends no attempt it shows: one turned away (`an attempt from 10.0.0.9 was turned away: another pairing is in progress here`), one that ended before its code was shown (`… ended before a code was shown: it didn't reach a code within 10 s`), or, while an invite is live, those turned away before saying what they were for (as on an invite's channel). |
| `PairClosed { why }` | Nothing more comes but `Closed`: a window closed (`paired with laptop: the pairing window is closed`, `nobody paired within 5 minutes: …`, `3 pairing attempts failed: …`), or a dial is done. |

Invites (Joining with a key code, below):

| Client → daemon, channel 0 | Effect |
|---|---|
| `Invite { id, session, role, expires }` | Owner of the machine only (over the network too, so an Owner of another machine invites to its sessions through the client it keeps of it, and confirms the joins there: the app's Share dialog and `yori invite --on`, proven by the client crate's contract test `an_owner_at_another_machine_invites_changes_a_role_and_removes_over_the_network`). An invite to `session` (a name or `#id`, listed now) as `Viewer` or `Editor` (`Owner` is refused), for `expires` seconds (1 to 3600; `yori invite` asks 600), one join. Written to `trust.json` (with its key code's salted verifier, never the code) before it is answered, on a channel of its own: `Inviting { id, invite: InviteInfo, code: Some(code) }`, the only time the code is sent. That channel then **waits** for joins with it (`JoinAsked`, `ConfirmJoin`) until it is closed: without a channel waiting, a join is refused. At most 256 live invites. |
| `InviteWait { id, invite }` | Owner of the machine only. Wait for joins with live invite `invite` on a channel of its own (the connection that invited went away, as in a daemon restart): `Inviting { id, invite, code: None }`. Refused if another connection already waits on it. |
| `Invites { id }` | Owner of the machine only. Reply `Invites { id, invites: [InviteInfo { id, session, session_name?, role, expires, uses, failures, waiting, expires_in? }] }`: the live invites (`failures`: its joins taken, one under way among them; `expires` in seconds since 1970; `expires_in`, version 20, the seconds left by the machine's own clock as it answered, so a client counts down without trusting its own), never their codes. `Inviting`'s `InviteInfo` has them too. |
| `InviteRemove { id, invite }` | Owner of the machine only. Take a live invite away: its code lets nobody in from now on, a join with it in progress is refused, and whoever waits on it is sent `InviteOver { Revoked }`. `Done`. |

| Client → daemon, an invite's channel | Effect |
|---|---|
| `ConfirmJoin { id, join, yes }` | The answer to `JoinAsked` `join`: `yes` only if the joiner's screen shows the same code. `Done` (refused if no such join is asked here now); how it ended comes as `JoinEnded`. |
| `Close` | Stop waiting: joins with the invite are refused until another connection waits on it (`InviteWait`). Answered `Closed`. |

| Daemon → client, an invite's channel | Meaning |
|---|---|
| `Inviting { id, invite, code? }` | The first message, answering `Invite` or `InviteWait`. |
| `JoinAsked { join, name, fingerprint, code, key? }` | Someone proved the key code and ran the exchange: the name they offer (a label), the fingerprint of the key they proved, and the six digits (`482913`) their screen shows if no machine is in the middle. Nobody comes in without a `ConfirmJoin` yes from here (and the joiner's own). From version 39 (`CHAT_SINCE`), `key`: the whole device key they proved, which the inviter's client adds to the session's chat once they are let in, exactly that key. |
| `JoinEnded { join, outcome }` | `LetIn` (they are a member of the session now) or `Refused(why)` (nothing recorded). |
| `PairNotice { why }` | News that ends nothing: `yori-pair` connections turned away before they said what they were for, at most once each 10 s (`attempts from 4 addresses were turned away in the last 10 s before saying what they were for (too many at once, or not saying it in time): joins and pairing may have to try again`), so a port kept busy shows. |
| `InviteOver { how }` | Version 20. The invite lets nobody in any more, and how, as a value the client words (`InviteEnd`): `Used { by }` (`by` joined, as this machine calls them now), `Expired`, `Revoked` (an Owner took it away), `Failed` (3 joins with it failed) or `SessionEnded`. The channel then waits to be closed. An expired invite is taken away in one place, which tells its waiter so, whether its time ran out alone or as another invite was made: making one never takes another away unsaid. |
| `AccessChanged` | Version 20, `"access-news"`. Channel 0, no `seq`: who has access to this machine changed (Events and snapshots, below). Only to a subscription of an Owner of the machine; a client asks `Trust` and `Invites` again, and on every `Snapshot` and `Resumed`. |
| `InviteEnded { why }` | Never sent now: it was told to a client before version 20 in place of `InviteOver`, in the daemon's words, and a client of 0.1.1 speaks 39. Kept in legacy's messages so the variants after it keep their numbers, and not in major 1. |

| Client → daemon, a transfer's channel | Effect |
|---|---|
| `Data(bytes)` | No id, no answer. An upload's bytes, within the channel's credit. Dropped on a channel that takes none (an exec, a read) or no more (it ended). |
| `Credit { bytes }` | As on a terminal's channel: an exec's output or a read's bytes taken. |
| `Close` | Cancels the transfer if it hasn't ended (an exec is ended, an upload's partial file removed). Answered `Closed`. |

| Daemon → client | Meaning |
|---|---|
| `Snapshot`, `Resumed`, `Created`, `Joined`, `Status`, `HandoverOk`, `HandingOverInPlace`, `Key`, `Net`, `Trust`, `Untrusted`, `Trusted`, `Machines`, `MachineAdded`, `Nearby`, `Invites`, `LastUpdate` | Channel 0: the answers above, each with its request's id. `Snapshot { id?, epoch, seq, sessions, pins? }` carries the machine's pins for a subscription of every session by an Owner of the machine (`None` for anyone else). |
| `Event { seq, change }` | Channel 0, no id: one change to what the connection's `Snapshot` holds (below). |
| `WatchingNearby { id }` | Version 30, `"nearby-pushed"`: the answer to `WatchNearby`, the first message on the watch's channel: the daemon looks for machines nearby from now until the channel closes. This watch knows of none yet. |
| `NearbyFound(NearbyMachine)` | Version 30, on a watch's channel: a machine announcing on the LAN was found (`name`, `fingerprint`, `addresses`, `tag?`, as `Nearby` lists one), or what one found earlier announces changed (its name, where to dial it, its key code's tag): it replaces the one with its fingerprint. |
| `NearbyGone { fingerprint }` | Version 30, on a watch's channel: the machine found earlier with this fingerprint announces no longer (it stopped listening, withdrew, or its announcement ran out). |
| `Release { latest? }` | Version 33, channel 0, to every connection of an Owner of the machine, right after its `Welcome` (so before the answer to anything it asks) and again whenever it changes: the newest signed release this daemon knows of, as its version (`0.4.18`), or `None` until a check has succeeded (and for good where the daemon doesn't check). It answers nothing and has no id. Never sent to a member who isn't an owner, or to a client that said hello in a version before 33 (New releases, below). |
| `NearbyEnded { why }` | Version 30, on a watch's channel, its last message but `Closed`: the daemon's looking ended by itself, and why in its words (what looks on the network for it stopped: the mDNS responder went, or stopped telling a looking that fell too far behind). None of the machines it told is known any more. The client closes the channel (`Close`, answered `Closed`), and may watch again: the daemon then looks afresh, with a fresh responder if the old one went. |
| `WorktreeList { id, searched_at, cut, now, generation, repositories }` | Version 34, `"worktrees"`: the answer to `Worktrees` (A machine's worktrees, below). From version 35 (`"worktree-sizes"`) it holds linked worktrees only, each with its `size`, and is sent a second time with the same `id`, unasked, when the first lacked a size. |
| `WorktreeRemoved { id, branch, generation }` | Version 34, `"worktrees"`: the answer to `RemoveWorktree`: the worktree is removed, and `branch` (`BranchOutcome`) says what became of its branch: `NotAsked`, `Deleted { branch }` or `Kept { branch, reason }`. `generation` places it among the daemon's lists (A machine's worktrees, "Lists and removals in order"). |
| `PortList { id, ports }` | 0.1.7, `"ports"`, major 1 alone: the answer to `Ports`, every port as `Port { port, address }`, by port then address, at most 256. |
| `UsageId { id, usage_id?, system? }` | 0.1.29, `"usage-id"`, major 1 alone: the answer to `UsageId` (`UsageIdReport` on the wire). `usage_id`: 16 random bytes, or `None` if this machine can't keep one; one of another length is read as `None`. `system` (0.1.31): the system the daemon was built for, one of the words `macos`, `linux` and `windows` on the wire, told even with no `usage_id`; `None` from an older daemon or one built for another system, and any other word is read as `None`. An older client passes it over. |
| `ChatWatching { id, status, session, held }` | Version 39, `"chat"`: the answer to `ChatWatch`, on the watch's new channel: `ChatStatus { chat }`, `chat` a `ChatNow`: `Open { relay, info }`, `None { relay, next }` or `Waits { why, waited }` (Chat in a session, below), the session's id however the request named it (what a client keeps the chat by), and `held`, the order of the newest item held for this device that it hasn't taken (0 for none). |
| `ChatItem(ChatItem { order, at, what })` | Version 39, on a chat's watch: something held for this device: `ChatPassed::ToChat`, `Welcome` or `History`. It comes again on the device's next watch until said taken (`ChatTaken`). |
| `ChatNews(status)` | Version 39, on a chat's watch: the chat's status for this device changed. |
| `ChatEnded(end)` | Version 39, on a chat's watch, its last message but `Closed`: `ChatEnd::NoRole`, `SessionEnded` or `NewKey`. On a connection the daemon closes, it comes before the closing `Error`, once nothing the connection sends is read, it has left every session (driving nothing) and every other channel is closed: within a few seconds however it reads. |
| `ChatPosted { id, order, at }` | Version 39: the answer to `ChatPost`: where it comes among everything taken for the chat, and when the daemon took it. |
| `ChatKeyPackage { id, package }` | Version 39: the answer to `ChatKeyPackage`. |
| `LetInNoMore { why }` | Version 39, on channel 0, the last message on a connection the daemon cuts off: its key is let in no more here (it lost its last role, or its access was taken away), and why, in the daemon's words. Sent on the stream like any message, and delivered before the connection is closed (sent again until acknowledged, for at most `network.idle_timeout`), so it arrives however the network and the closing packet fare; the client stops dialing this machine at once, and the closing packet's reason (`Ended::Refused`) is only a fallback. A connection through a relay that can move from path to path has its last message acknowledged by its pump: the other end's pump acknowledges everything at once as the stream's end follows it (#245), so the daemon closes it as soon as it is delivered there too, or once the client ends it. A peer before 39 is sent the reason as an `Error` with no id. |
| `ChatRefused { id, refusal }` | Version 39: a chat request refused as a value, nothing changed: `ChatRefusal::NoChat`, `AlreadyOpen`, `NotInChat { device }`, `StaleEpoch { epoch }`, `NoRole { device }`, `WelcomeMissing`, `NothingAdded`, `OutsideLifetime`, `NoKeyPackage`, `TooBig { most }`, `NotThisHome`, `Invalid { why }`, `NotYoursToRemove { device }`, `HoldingTooMuch { most }`, `OwnersOnly`, `ProposalPosted`, `SealedChange`, `TooManyWaiting { most }`, `HeldBack { remaining }` (a key package of a device whose re-add is held back), `CommitUnknown` (a `Commit` report of an epoch no commit is recorded for), `NotNext` (an open whose id doesn't begin with the session's `next`), `NoSession` (no role in a session of that name; a session that lives lists no terminal while its holders haven't answered after a restart, and is still found; never said of a session named by its id that may be there though the daemon doesn't hold it, whose chat waits: Chat in a session, below), `Restarting` (the daemon is handing over: nothing changed), `NotKept` (the change wasn't written and didn't happen: `ChatAgain(Kept)` comes once a write of the chat succeeds), `Waits { why }` (the chat waits on its machine, as its status says), `NotStuck` (a `ChatDrop` of a chat that isn't stuck: nothing healthy is dropped), `CommitFirst { epoch }` (a message sealed in `epoch` while the relay's request to remove a device waits for a commit there: seal it again once past it), `MachineFull { most }` (no room on the machine: the other chats alone hold `most` bytes past their floors; `ChatAgain(Room)` comes once there is) or `EmptyCommit` (a commit that adds, removes and carries nothing). |
| `ChatAgain(again)` | Version 39, on a chat's watch, after every other server message: what this chat's devices were refused as passing may be asked again now: `Again::Kept` (a write of the chat succeeded after a `NotKept`), `Unsealed` (a handover failed and this daemon carries on), `Room` (the machine has room again after a `MachineFull`). The client asks again, paced (Chat in a session, below). |
| `Missed` | Channel 0: events this subscriber was owed are gone (it fell behind, or resumed from a seq no longer kept or another epoch); a fresh `Snapshot` follows (with the request's id if it answers a `Subscribe`, without if the subscriber fell behind). |
| `Done { id }` | The request was done; what it changed arrives as it happens (`Presence`, `Exited`). |
| `Error { id?, message }` | The request `id` was refused, or a notice (no id): a terminal is unreachable, a session was taken from this connection's grant (`your access to pair was removed`), or, as the last thing a connection is sent, why the daemon closed it (`this machine no longer trusts your key 4f2c…a91e`). |
| `Attached { id, terminal, cols, rows, screen, terminal_id? }` | The first message on a new channel: the terminal's address, its size, and its screen as a **redraw**, then live output. From version 22, `terminal_id`, the terminal's id, in the other side's shape: a client attaches again by it after a reconnect, never by what a listing says is at the address (which may lag: a terminal removed and another made there just before). |
| `History { bytes, last }` | Only after `AttachWithHistory`: a piece of the terminal's history (at most 64 KiB, `HISTORY_PIECE`), right after `Attached` and before anything else; `last` ends it, and comes even when there is none (its bytes then empty). The client applies them before `Attached`'s redraw (History before attaching, below). |
| `Output(bytes)` | Program output, in order, without clipboard reads: the daemon drops every OSC that would read the clipboard (OSC 52 `?`, OSC 5522 reads), as libghostty-vt reads them, and holds back the start of a possible one until it can tell (sessions.md, Screens). |
| `Screen(bytes)` | A redraw from scratch, when the channel catches up (credit, below): the screen as it is now, never the output it missed, then a `Presence` (the size and who drives, which may have changed meanwhile), then live output. `Screen` carries no size: a client keeps the redraw until the `Presence` after it comes, and draws it on a fresh screen of that size. If it's too big for a frame, an `Error` notice comes instead, then the `Presence`, and live output carries on. A redraw (here or in `Attached`) is the same bytes for every receiver at that state of the screen, built once (sessions.md, Screens). |
| `Presence { members, driver, cols, rows }` | This terminal's presence: its size, its lead (`driver`: the connection of the person who drives whose size it follows, D26), and every member of its session as `Present { id, name, fingerprint?, role, watching, driving, looking, asking, you, ask_order? }`: whether they watch this terminal (have it attached), whether they drive it (every connection of the person who drives that watches it), whether they look at it now (`Looking`; only a watcher does; version 16), whether they ask its driver for control (version 18; every window of the person who asks, as `driving`), whether they are the receiving connection's own person (version 20; D26: every connection of this machine's owners to an Owner of the machine, else the same key, as the daemon decides it, so a client never guesses), only on the connection that asked, its ask's place among those waiting on this terminal, 0 the first (version 20; the order the daemon keeps, so the driver's card is the first's), and the fingerprint of the key their connection proved (none on this machine's own socket). `you` is filled for each receiver, so two watchers may be sent different `Presence`s of one moment. Sent on every change to any of these: someone attaching or detaching it, joining or leaving the session, control moving, the lead changing, its lead's size, their role, an ask made or ended, and a watcher's `Looking` that changes what it says. |
| `ControlRequested { by }` | To every connection of the person who drives (D26): member `by` asks for control. Again to a new driver an ask is put to (it moved), and to another connection of the driver's that attaches while it waits. |
| `AskEnded { outcome }` | Version 18, `"asks"`: only to the asker's connection. Its ask ended, or moved, and how (`AskOutcome`): `Handed` (their person drives now), `TurnedDown { by }` ("Not now"; `by`, who said it, from version 20 in the other side's shape), `Cancelled`, `Moved { to }` (someone else drives now, `to`: the ask is put to them and stays, its wait starting again; not an end), `Unanswered` (its wait, 2 minutes, `ASK_WAIT`, passed) or `Ended` (the program ended, the asker detached, left or may no longer drive, or nobody drives any more). |
| `AskWithdrawn { by, outcome }` | Version 18, `"asks"`: to every connection of the person who drives, or who drove as it ended (handed to the asker or to someone else, handed back to nobody, the program ended, the asker lowered to a Viewer). Member `by`'s ask of them ended, and how (as `AskEnded`, never `Moved`): its card goes, and an ask that ended unanswered can be said so. |
| `ControlMoved(ControlMove { from?, to?, how })` | Version 20, `"control-news"` (D27): to every watcher of this terminal, after the `Presence` that shows it, and still sent while the channel is behind. Who drove (`from`) and who drives now (`to`), each a `Person { name, fingerprint?, you }` (none: nobody; `you` for each receiver, as `Present`'s), and how (`ControlHow`): `Took` (a take, or an ask with nobody driving), `Handed { by }` (`GiveControl`, by the driver or an Owner), `HandedBack` (`HandBack`, to who drove before or nobody), `FirstKey`, `Attached` (attached while nobody drove, and may drive), `Released` (`ReleaseControl`), `DriverLeft` (their last window stopped watching), `Lowered { by?, owner }` (their role lowered to Viewer; `owner`: an Owner's `MemberRole` did it, and `by` names that Owner only if their device is in the session, as its `Presence` already names it to every watcher, never a device a member wasn't shown) or `Ended` (the program ended). One person's lead moving between their own windows is not a move. The same values the session's history records. |
| `Notice(Notice)` | Version 20: news about this connection on this terminal, to it alone, as a value it words: `KeysGoNowhere { driver? }` (its keys went nowhere: `driver` drives, or nobody does and it may not start driving now; once per streak, Control per terminal, below; `"control-news"`), `InputStopped`, `InputTakenAgain`, `InputRefusedOnce` (`Input`, above). |
| `Refused { id, refusal }` | Version 20: request `id` was refused, as a value, where the daemon has one: `Refusal::NotNow { by, seconds }` ("Not now" said by `by` still holds: ask again in `seconds`; `TurnDown`, above). It changes nothing, as any refusal. Every other refusal is an `Error`, in the daemon's words. |
| `AgentStatus { state?, needs?, app?, turn, live }` | Version 21, `"agent-status"` (agents.md): the terminal's program's own status record as the daemon keeps it: `state` (`Idle`, `Working`, `Done`, `Blocked`, `Error`; none once it has no record), what it `needs` when blocked (`Permission`, `Question`, `Auth`), its `app` name, and its **turns**. Never its sub-tasks' records, nor any text it sent. With `live: false` once after `Attached` (after `ScreenApproximate` and an unreachable notice, if any), and after the `Presence` that follows a catching-up `Screen`, only when it has a record; with `live: true` each time its own record or its turns change, after the `Output` that carried the report, even while the channel is behind. |
| `InputMode(mode)` | `"input-mode"`: the terminal's PTY line discipline (`Raw`, `LineEcho`, or `NoEcho`), read from the PTY's termios flags (`ICANON` and `ECHO`) in the holder. Sent only to clients listing `"input-mode"` in `Hello.capabilities`: once on attach (after any `History` frames) when known, after the `Presence` following a catching-up `Screen`, and live whenever the mode changes, even while the channel is behind. Lets the client suppress local-echo prediction on `NoEcho` (passwords, passphrases). |
| `ScreenApproximate` | Right after `Attached` or `Screen`, or during live output: this terminal's screen was rebuilt from the output its holder kept (after a daemon crash), or output was missed (more than the holder keeps). Older lines may be missing or drawn at another size. `yori attach` shows it in its title. |
| `Exited { code }` | The program ended. Its listing said so first (an event), and it stays listed, exited, until removed (`Remove`). Attaching an exited terminal sends its last screen (`Attached`), `Presence` (nobody drives it), then `Exited`. The channel then waits to be closed. |
| `Lost` | The terminal was lost: its holder stopped without saying how the program ended. As `Exited`. |
| `Closed` | The answer to `Close`: the channel's last message. Also sent unasked when the daemon closes the channel: its session taken from this connection (after an `Error` saying why), or the terminal taken private (with nothing before it). |
| `TakenPrivate { by }` | Version 27: `by`, an Owner of the terminal's session, took it into a private session this connection may not see. Nothing more of it comes; `Closed` follows. **No longer sent** (the others are told nothing, their channel only closes); it stays in legacy's format, and no client reads it. |

**Unreachable.** An unreachable terminal's members get an `Error` notice
saying so (`… is unreachable: its holder isn't answering …`) on its
channel, as does anyone who attaches to it, right after `Attached`; their
`Input` and a `Kill` of it are refused. A `Presence` follows when it is
reachable again.

**The successor check**. A daemon hands over to `successor` only if it
speaks the protocol major of every holder running terminals and reads
every file the running daemon reads: each file of a kind this release knows
(its clients' chat folder among them), at the places that kind's files
are, in a file major this release reads and needing no feature it lacks,
must be in a file major the successor reads of its kind and require no
feature the successor lacks. `restart.state` counts as the hand-over
writes it, new, in this release's file major, whatever was there. The
hand-over is claimed before the check (a second meanwhile is refused, and
no terminal starts), and no holder is adopted while it runs; a terminal
still starting counts as one running in a holder of this build's. A
holder that isn't answering counts by the major its major file says; one
whose major can't be told keeps a successor out, named by its socket, if
it runs terminals. Otherwise it refuses, changing nothing, naming
everything that blocks it, in one error: `0.1.3 (build …) can't take
over: a holder of protocol major 2, which it doesn't speak, runs api/1,
api/2: end them first; ~/.yori/state/sessions.state (sessions file) is in
file major 16, which it doesn't read; ~/.yori/chat/chats/0a1b/state
(chat-state file) needs features it lacks: inks`. A holder running no terminals
blocks nothing. A file the running daemon leaves alone (in a later
major, or needing a feature it lacks) blocks nothing and stays as it is
for the release that wrote it, and so does a file that doesn't read as
its kind (cut short, damaged). Release order decides nothing: an earlier
release that reads everything takes over. `force` is accepted, as older
updaters say it, but yields to no refusal: each guards terminals or
files. `check` runs the same check and changes nothing. A `Successor` is
bounded where it is read: at most 256 (`MAX_SUCCESSOR_LIST`) protocol
majors, holder majors, kinds of file, and file majors and features of
each kind, its release, build, kinds and features at most 64 bytes
(`MAX_SUCCESSOR_TEXT`) each; past a bound, the request is refused.

**Limits**, in `Status` (sessions.md, Limits). `memory`: `Slice { slice,
max, ram }` (everything in `slice` may use at most `max` bytes of this
machine's `ram`) or `None { why }`. `holders`: per holder (`build`,
`pid`), the `ProcessCap` its new terminals get, or `None` when it doesn't
say (a holder before revision 3, or one that isn't answering).
`terminals`: per terminal (`name`, its address), its `ProcessCap` (or
`None`, likewise) and `hit`: a fork in it failed at its cap. `ProcessCap`
is `Cgroup { max }` (its own cgroup), `Rlimit { max, why }`
(`RLIMIT_NPROC`, which counts all of the user's processes, and why there
is no cgroup) or `None { why }` (no cap, and why: for one, the user
already runs nearly as many processes as a per-user cap would allow).

### Credit

Each terminal channel has its own **credit**, so one slow
channel never holds up another, on any transport, and a client that falls
behind is redrawn rather than sent a backlog.

- A channel starts with **1 MiB** of credit (`CHANNEL_CREDIT`), and never
  has more. Only a terminal's redraws, history and output count against
  it, each `Attached`, `Screen`, `History` and `Output` its bytes **plus 64** (`MESSAGE_CREDIT`,
  `credit_for`), so a stalled channel can't have a client hold a million
  one-byte messages; nothing else counts. A client grants back what
  `ServerMsg::credited` says for each.
- The client sends `Credit { bytes }` as it **feeds** what it was sent to
  its screen. It grants back everything it fed, at the latest when it has
  nothing more to read: a channel catches up only once its credit is whole.
- `Output` is sent only if its bytes fit in the credit left. One that
  doesn't puts the channel **behind**: from then on its output and
  presences are dropped. When the client has granted back everything it
  was sent (its credit is whole again: it has caught up), the daemon sends
  the **latest redraw** (the one shared by everyone at that state of the
  screen, sent whole even if it is bigger than the window, which takes the
  credit below zero), `ScreenApproximate` if the screen is, a `Presence`,
  then live output again. Never what it missed.
- A channel whose connection is too slow to take its terminal's events
  (the 1024 the daemon queues for each member overflow) is behind the same
  way.
- While behind for credit, `ControlRequested`, `AskEnded`, `AskWithdrawn`, `ControlMoved`, the keys-go-nowhere notice and the unreachable notice still come. A channel behind because its terminal's events overflowed (above) loses them with the rest: its keys-go-nowhere streak ends then, so its next key that goes nowhere is told again, and control news missed then isn't told again (its `Presence` says who drives). `ControlMoved` may come before or after the `Presence` that catches the channel up: a client words its notes from `ControlMoved` alone, never from the order.
  A program that ends while its channel is behind is drawn as it ended
  first, once the credit is back (`Screen`, `Presence`), then `Exited` or
  `Lost`.
- **A program never waits for a client**: the daemon applies
  every byte of output to the terminal's screen whatever its channels do,
  and only waits for itself (the holder's own flow control, below).
- The channels of one connection share its writer: a queue of 256
  messages, of which each channel's output is bounded by its credit.
- **Shared bytes.** `Attached`, `Screen` and `Output` carry
  `bytes::Bytes`: one copy of a redraw or of output in memory, however
  many channels it is queued for, until each is written.
- **Channel 0 isn't credited.** Its answers are one per request the client
  sent; its events are bounded at 1024 waiting per subscriber, and one that
  falls further behind is sent `Missed` and a fresh snapshot (Events and
  snapshots, below).

### Control per terminal

Built (D4, refined by D26). Members
belong to the session; control belongs to each terminal, and is between
**people**, not windows.

- A connection is a **member** of a session from `Join`, or attaching to,
  starting or creating a terminal in it, until `Leave` or hanging up,
  either of which closes all its channels there. One with no grant for a
  session can't join it (D18).
- **A person** is how the daemon counts drivers (D26): every connection
  of this machine's owners (its own socket and every key it trusts as a
  device, the grant *Owner of this machine*) is one person, the owner;
  every other connection is the person of the key it proved (a member;
  another device of a member is another person until accounts, M8), or,
  proving none, a person of its own (in-process members only). Nothing a
  client says changes it (D3).
- A member **watches** each terminal they have attached on a channel, and
  doesn't watch the others. At most one person **drives** a terminal:
  every connection of theirs that watches it drives it (`Present`'s
  `driving`), and their `Input` reaches it. The terminal has the size of
  their **lead** (`Presence`'s `driver`): the connection of theirs that
  last sent a key, or a `Resize` while it looks at the terminal
  (`Looking`: a focused pane, a `yori attach` window); the first to attach
  leads until then (sessions.md, Size).
- The first member who may drive (an Owner or an Editor) to attach a
  terminal nobody drives drives it, and so does the first key typed into
  it by anyone watching who may drive: it takes it, and is sent. Nothing
  is held for anyone: when the last connection of the person who drives
  stops watching (closes its channel, leaves, drops, or the daemon closes
  it), nobody drives it, and nothing comes back by itself. A key whose
  trust is being changed just then never starts driving by itself, even
  for a moment: neither by a first key nor by another window of its
  person becoming the lead (its keys go nowhere meanwhile; the lead's
  still reach the program). Every key is checked against the grant its
  connection has that moment, and one the daemon is closing types
  nothing. So is every take, ask and hand-over that would start someone
  driving: refused with the reason (`kai may no longer drive pair/1`, or
  `what kai's key is trusted with is changing: they can't start driving
  pair/1 now`), changing nothing. One person may drive several terminals at once.
- **Keys going nowhere** (version 20, `"control-news"`):
  a watcher whose keys the daemon drops (someone else drives, or nobody
  does and it may not start driving now) is told so once per streak,
  `Notice::KeysGoNowhere { driver }`, to that connection alone. The
  streak ends when control moves or that connection's keys reach the
  program; then the next dropped key is told again. A first key that
  lost the race to take a terminal nobody drove is told the same way, so
  no client guesses it from who drives after.
- Asking, handing over, taking and handing back (`TakeControl`,
  `AskControl`, `GiveControl`, `HandBack`, `ReleaseControl`, `CancelAsk`,
  `TurnDown`, on a terminal's channel) act on that terminal only: Owners
  take, Editors ask (its driver's connections get `ControlRequested`),
  the driver hands over or back, Viewers never drive. A refusal is an
  `Error` with the request's id (or `Refused`, for "Not now", to a client
  of version 20) and changes nothing.
- **Handing back** (version 20,
  `"control-news"`) is the daemon's to decide. Each terminal keeps one
  person, who drove before: set whenever someone starts driving (the
  person who drove just before, none when nobody did), gone once nobody
  drives. `HandBack` from the driver gives control to a connection of
  that person that watches the terminal and may start driving now (the
  one that looks at it, if any), else nobody drives and every ask ends.
  Before version 20 clients kept who drove before themselves, lost it on
  a reconnect, and handed back with `GiveControl`, which the daemon
  couldn't tell from a hand-over; a client of 20 sends `ReleaseControl`
  to a daemon without `"control-news"`.
- **Control news** (version 20, `"control-news"`; D27):
  every move of control is told to every watcher of the terminal as
  `ControlMoved`, after the `Presence` that shows it: who drove, who
  drives now, and how (taken, handed over by whom, handed back, a first
  key, an attach, released, the driver left, lowered by whom, the program
  ended), each person marked `you` for the receiver. One person's lead
  moving between their own windows is not a move, and nothing is told.
  A client words it, and says nothing of what its own person did.
- **Asks** (version 18, `"asks"`): one per person at a
  time (asking again changes nothing), at most 16 waiting on a terminal
  (`MAX_ASKS`: the 17th is refused, `16 people already ask to drive
  pair/1: ask again later`), never within 10 s of that person's last
  "Not now" there. An ask is told to every watcher (`Present`'s
  `asking`), never to another session; the daemon keeps the asks in the
  order made, and from version 20 tells it on the window that asked
  (`Present`'s `ask_order`, 0 the first), so the driver's
  card is the first's however the presence lists them. It ends one way, told to the
  asker (`AskEnded`) and to the driver's connections (`AskWithdrawn`):
  handed (their person drives now), turned down ("Not now", `TurnDown`),
  cancelled (`CancelAsk`), unanswered (after 2 minutes, `ASK_WAIT`; the
  scenario harness shortens it), or ended (the program ended, the asker
  detached, left or may no longer drive, or nobody drives any more: the
  driver handed back to nobody or left).
  When someone else drives instead (an Owner takes, or the driver hands
  over to another), every other ask is put to them, its wait starting
  again, and the asker is told it moved (`AskEnded { Moved { to } }`). One
  timer per terminal ends asks unanswered, running only while one waits.
- Control is decided by the role the member's grant gives them in the
  session now, not the one they attached with: when it changes
  (`MemberRole`, or the trust store changing), each terminal they watch
  takes it at once, a driver who becomes a Viewer stops driving (a
  `Presence` says so), and an asker who may no longer drive asks no more.
- Who watches and drives what is in each terminal's `Presence` and in the
  session's member list (`MemberInfo`'s `watching` and `driving`: every
  connection of the person who drives lists it, Events and snapshots,
  below). Every change to it is an event to subscribers: a `Member`
  change when someone attaches or closes a terminal, takes control, is
  handed it or hands it on, or stops driving because their role changed
  (sent after the change that stopped them, so no event shows a Viewer
  driving), and `MemberLeft` when they leave or hang up. Asks, the lead
  and who looks are never events. A snapshot plus the events after it
  always equals a fresh snapshot.
- **Before D26** (versions 13 to 17): driving came back to a newer
  connection of the client that drove (the same key and `Instance`) once the
  old one had gone silent, and a terminal whose driver dropped was owed to
  that client. Together those rules left one person's own windows locked
  against each other, and are gone, with `Instance`'s meaning.

### Looking at a terminal

Built (version 16). Attaching is not
looking: the app attaches every pane of every open tab. So each client
says, on a terminal's channel, whether its person looks at that
terminal now (`Looking { looking }`), and the daemon passes it on:

- **Only a watcher looks.** A report for a terminal the connection
  doesn't watch (a channel that isn't open, a transfer's) is dropped.
  Closing the channel, `Leave` and hanging up forget it: attached again,
  a connection starts out not looking until it says so again.
- **Told only to that terminal's watchers**, as `looking` on each
  `Present` of its `Presence`, sent when it changes. It is never an event
  and never in `MemberInfo`: the event log is never churned by people
  moving between panes, a subscriber hears nothing of it, and nobody who
  doesn't watch a terminal learns who looks at it, nor anything of
  another session.
- **Bounded:** at most 4 reports a second are taken from one connection
  (`yori_proto::LOOKING_PER_SECOND`). One past them waits, the latest for
  each channel winning, and is taken once the second has passed; a
  waiting report goes with its channel. A client sends a change only once
  its focus has stayed 150 ms (the client crate's `Attachment::look`).
- **It decides nothing.** It is a report, as a name is a label: a client
  that lies only misreports itself. No permission, control or role reads
  it, and there is no setting that hides it (product.md, principle 3).
  Each connection reports for itself; a client shows one person's
  several connections as one person, looking where any of them looks.

### A watch of the machines nearby

Version 30, `"nearby-pushed"` (D27). The
machines announcing on the LAN are a fact only the daemon knows, and one
that changes by itself: a machine begins to listen, or stops. So a client
that shows them (Add a machine's card) is told each change as the daemon
learns it, and never asks again or waits on a timer to find out:

1. The client sends `WatchNearby { id }` on channel 0. The daemon begins
   to look (or goes on: every watch and `Nearby` under way shares one
   looking) and answers `WatchingNearby { id }` on a new channel, the
   watch's. Refused instead, on channel 0, as `Nearby` is.
2. On that channel, `NearbyFound(machine)` for each machine as it is
   found: those the daemon knew of when the watch began at once, each
   other as its announcement arrives. One whose announcement changes
   (another name, address or key code's tag) is told again, and replaces
   the one with its fingerprint. `NearbyGone { fingerprint }` once it
   announces no longer. This machine's own key is never told; at most 64
   machines are kept at once.
3. The watch lasts until the client closes its channel (`Close`,
   answered `Closed`) or the connection ends, and the daemon stops
   looking when its last watch has: nothing browses the LAN with nobody
   watching. A watch isn't kept across a connection: a client that
   reconnects asks again, and takes every machine it was told as gone
   meanwhile.
4. A looking that ends by itself (the mDNS responder went, or stopped
   telling it) is never left silent: every watch of it is sent
   `NearbyEnded { why }`, its last message, and the client closes the
   channel. Nothing is looked for then until a client watches (or asks
   `Nearby`) again, which starts a fresh looking, on a fresh responder
   if the old one went (what this daemon announced is announced again
   on it).

The channel takes nothing but `Close`. An older daemon has no watch: its
client asks `Nearby` each time it wants to know (the app's card every
3 s, as before 30).

### New releases

Every daemon notices a new release and tells its owners, so no client
asks the releases' host or guesses (D27).

- **The check.** When `yori daemon` starts, and then five minutes after
  each check ends (`release_check` in the timer table), it runs its own
  `yori` as `yori update --check`, as `Update` runs `yori update`. That
  fetches the latest release's `SHA256SUMS` and `SHA256SUMS.minisig`
  (two files of a few hundred bytes) from where `yori update` would,
  checks the signature with the key built into that `yori`, and prints
  the version the signature says. So where releases are, how they are
  fetched and the key are in one place (`crates/yori/src/release.rs`),
  and only a version the release key signed is ever told. One check
  runs at a time. The daemon takes only `major.minor.patch` for a
  version.
- **A check that fails** (no network, the host down, a list the key
  didn't sign, nothing published) changes nothing: what was told stays
  told, and the next check is the retry. The daemon's log says the
  first failure, and no more until a check has succeeded again.
- **Which daemons.** Every `yori daemon`, unless `check_for_updates =
  false` in its `config.toml` (sessions.md, Settings): then it never
  contacts the releases' host by itself, says so in its log, and tells
  `None`. A daemon with no `yori` of its own (one run in-process by a
  test) never checks. Only a release build a person started asks the
  real host: a debug build, and a daemon a test started
  (`YORI_TEST_STARTED`, testing.md, "Settings for tests"), check only a
  stand-in they are given (`YORI_RELEASES`).
- **What is told.** `Release { latest }` on channel 0 to every
  connection of an Owner of the machine that said hello in version 33
  or later: once right after its `Welcome`, queued before the daemon
  reads anything the connection asks, and again each time `latest`
  changes. `latest` is the newest signed release's version, whatever
  the machine runs: it may be older than, or the same as, the daemon's
  own, and the client compares them as versions
  (`yori_proto::release::is_newer`; `yori --version`, the app's Update
  pill). It is `None` until a check has succeeded since this daemon
  started (a restarted daemon tells `None` until its first check, which
  it makes at once). Nothing is kept on disk.
- **Who isn't told.** A member who isn't an owner (only an owner can
  update), and a client older than 33. A daemon older than 33 tells
  nothing, and a client shows nothing of a new release for it.

### The files a daemon didn't read

A daemon tells its owners the files it left alone and set aside, the
lists `Status` says (`left_alone`, `set_aside`), so no client asks for
them on a timer (D27).

- **What is told.** `FilesNotRead { left_alone, set_aside }` on channel 0,
  with no id, in major 1 only, to every connection of an Owner of the
  machine whose hello listed `files-not-read-news`: once right after its
  `Welcome`, before the latest release (`Release`) and before any answer
  (the daemon reads nothing the connection asks until it is queued),
  then each time the lists it would answer in
  `Status` differ from the ones it last told that connection. An
  unchanged list tells nothing.
- **What changes them.** Only the chat relay's lists change while a
  daemon runs: a chat found at a later read to be a later release's
  (left alone) or damaged (set aside), and one left alone dropped when
  its session ends. Every other kind's is fixed before the first
  connection.
- **Who isn't told.** A member, whatever its client listed (and `Status`
  is refused to it), and a connection whose hello didn't list the
  capability, legacy's among them.
- **A daemon that doesn't tell them.** The client crate asks a daemon of
  major 1 without the capability (0.1.2) for `Status` once on each
  connection, an owner's alone, and keeps its lists; a change while it
  runs is seen at the next connect. A daemon of 0.1.1, whose status
  carries no lists, leaves them not told: a client says it doesn't know,
  never that there are none.
- **A lost connection.** What it said goes with it: not told until the
  next connection's daemon says them again.

### A checked end, and who ended or removed a terminal

A client that ends a terminal only if nobody else is on it asks the
daemon to check at the moment it ends it (D27), never guessing from its
list.

- **The request.** `EndChecked { id, terminal, others: [PersonId] }`, in
  major 1 only (heard in legacy it is refused in words, nothing ended),
  with at most 256 people (more refuse that request alone, as a value out
  of range does). `PersonId` is one of `Owners`, `Member(fingerprint)` or
  `Connection(member id)`.
- **Who is counted.** Everyone who watches or drives the terminal at that
  moment but the asking connection: this machine's owners as one person
  (`Owners`, named by this machine's name), a member by their key
  (`Member`, named as the listing names them), each of the asker's own
  other connections by itself (`Connection`, named by its device: this
  machine's name for its own socket), and a connection that is nobody else
  by itself. Naming someone who isn't on it changes nothing.
- **How a client names them.** Every `MemberInfo` sent carries, for the
  connection it is sent to, `counted_as: Watcher { id: PersonId, name }`
  (whom an end from that connection counts the member as) and
  `this_connection` (the member is that very connection). A client takes
  `others` from those, each once, in the listing's order, never by a rule
  of its own.
- **The answer.** `Done`: its program was asked to end, as `Kill` asks
  (it is listed exited once it has). Else `Refused` with a value, nothing
  sent to its program: `Watched { people: [Watcher] }` (someone on it
  wasn't named: everyone counted, each once, in the listing's order;
  sent only after the asker's subscription was sent the listing it was
  decided on), `Ended` (its program has already ended), `NotFound` (no
  single terminal there it may see), `NotAllowed` (an Editor's end of a
  terminal they didn't start, a Viewer's of any) or `Unreachable` (its
  holder isn't answering or is being reached again, or the daemon is
  handing over). Checked, noted and sent in one step, under the
  terminal's lock: an attach meanwhile waits, and is after the end.
- **Who ended it.** A terminal whose program ended after a person's end
  (`EndChecked`, `Kill`, `KillAll`) is listed `Exited { code?, ended_by }`,
  and its history's `TerminalEnded` carries `by`: the first person whose
  end was sent. A helper ended with its parent names whoever ended the
  parent, unless someone ended it first. An end sent on a holder
  connection that broke while the program still runs, the holder reached
  again, names nobody: the end may never have reached it. A program that
  ended by itself names nobody. Kept in the terminal's record before the
  end is sent, and with its exit in the sessions file, so a restart
  names them too (sessions.md).
- **Who removed it.** `TerminalRemoved`'s `by` names the person whose
  `Remove` took it off the list (its exited helpers with it); none when
  the daemon removed it. A session that goes with its last terminal is
  told `TerminalRemoved`, then `SessionRemoved`.
- **How each viewer is told them.** `ended_by` and `by` are a `Person
  { name, fingerprint?, you, this_device }`, filled for each receiver:
  `this_device` marks the receiver's own device (this machine's socket,
  or the same key), said only here. To a member, this machine's owners
  are named by this machine's name, with no fingerprint, never by their
  device (sharing-and-security.md).
- **Older peers.** A daemon without `checked-end` is never sent
  `EndChecked` by the client crate, which says so as a value, never
  falling back to `Kill`; a 0.1.3 daemon sends none of the new fields, read
  as not said. A 0.1.3 client skips them; between a session's last
  `TerminalRemoved` and its `SessionRemoved` (sent together) its list has
  the session with no terminals. Legacy carries none of it: its bytes are
  unchanged.

### Forwards

A **forward** opens a port of one of this home's machines on this
device: this device's daemon listens on its own loopback and carries each
TCP connection to the machine's (The forward connection, below). A
forward is the daemon's, so it outlives the client that asked for it.

- **Asked on this machine's socket, by an Owner**: in major 1 only,
  `Forward { machine, port, local }`, `StopForward { machine, port }` and
  `Forwards {}` (`yori.client.m1`, numbers 360 to 362). A connection
  from the network is refused (`forwards are opened by an owner of this
  machine, on it, never over the network`), as is a member. While the
  daemon hands over, `Forward` and `StopForward` are refused (`the daemon
  is restarting; try again in a moment`), as every request that changes
  what it holds is.
- **`Forward`**: `machine` is a name or fingerprint as `yori machines`
  takes it; `port` 1 to 65535. The daemon binds `127.0.0.1` and `::1`
  here (each it can; never another address): at `local` when given
  (taken there is refused: `port 8080 is taken here: <what the system
  said>`), else at `port` when free here, else at a port the system
  picks. A port another program listens at on any address of this
  device, the wildcard address too, is taken. It then tries the machine's port once over the forward
  connection, and serves what arrives only once that answered. The try
  is a TCP connection as any the forward carries, ended as a client with
  nothing to say ends one: this end's stream finished as soon as the
  machine answered, so its server sees a half-close, and whatever it
  sends (a greeting) read and let go until it closes too, within 10 s
  and 16 KiB, or the try is reset then: a port that streams as soon as
  it is connected (a camera's, a log's) costs the link 16 KiB, not 10 s
  of its bytes. Its server sees an ordinary close, never a
  reset (one some servers log, or die of writing to). Answered
  `Forwarded { forward, elsewhere }`, `elsewhere` saying why it listens
  at another port than the machine's when no `local` was asked for. A
  forward held already, or opened by another request meanwhile, is given
  as it is, with no `elsewhere` (`build:3000 is forwarded at port 3001
  here already` if `local` names another).
- **Refusals**, each in the daemon's words: `no machine is called
  "build"`, `nothing listens on build:3000`, `build:3000 can't be
  reached: …`, `build refused the forward: only an owner of this machine
  can open its ports`, `build isn't answering: …`, and the local port's.
- **`StopForward`**: `machine` as the forward's list names it, or as
  `Forward` takes it. It stops listening and resets its TCP connections
  at both ends, so a transfer it cuts short never looks finished;
  answered `Done`, or refused `build:3000 isn't forwarded here`.
- **A machine this home dials no more** (`MachineRemove`): its forwards
  are stopped, as `StopForward` stops them, before the removal is
  answered.
- **`Forwards`**: answered `ForwardList { forwards }`, each a
  `ForwardInfo { machine, key, port, local, listening }`: the machine's
  name in this home (its short fingerprint when it has none), its key,
  the port there and here, and whether the port listened when the
  machine last answered a TCP connection to it: found as each answer
  comes (the machine took it, or refused it with nothing listening
  there), in the order they come, however long each connection lasts
  after, so one that lasts (a websocket, a keep-alive) taken after a
  server restarted says it listens at once, and a connection to a server
  that has gone ending later changes nothing. A forward whose port doesn't listen stays,
  and each TCP connection to it is reset at once, so a server that
  restarts is reached at the same address.
- **Told**: `forwards_changed` (a `ForwardList`, no id) to every
  connection of an Owner on this socket whose hello listed `forward`,
  once after its `Welcome`, then each time the list differs from the
  last one told: a forward opened or stopped, or its port found
  listening or not.
- **Restart in place**: the forwards are saved in the restart state
  (`restart.state`'s `forwards`), and the next daemon listens at the
  same ports again (one taken by then at a port the system picks, said
  in its log). A daemon that stops ends them.
- **Capability**: `forward` (release 0.1.7), registered for the client
  protocol.

### A terminal's ports

The daemon tells an Owner of the machine the TCP ports each terminal's
programs listen on, so a client offers them without asking on a timer
(D27). Nothing of them is told to a member, nor looked up for one.

- **What is told.** Each listed terminal's `ports`: every TCP port a
  process of the terminal listens on, IPv4 or IPv6, with the address it
  listens at (`Port { port, address }`, the address 4 or 16 bytes, all
  zeros for every address), by port then address, at most 256. A
  terminal's processes are those in its cgroup (at most 4096, its cap),
  else its program and every process descended from it, its program as
  the daemon started it or its holder says it; else, while neither says
  it, those carrying its terminal token (sessions.md, Lifetime); none
  once its program has ended. A lookup that finds more than 4096 fails
  rather than tell part. Never told: a server run under `sudo` (another
  user's process), a port Docker publishes (its daemon's), a process
  that leaves the program's tree without a cgroup (its parent ended, as
  `(server &)` and `setsid` leave it), and one moved out of the
  terminal's cgroup (`systemd-run --scope`). In each snapshot and
  listing to an Owner of the machine;
  when they change, as `TerminalPorts` to an Owner's subscription whose
  hello listed `"ports"` (another Owner's client is sent the terminal's
  listing in its place, below).
- **When it looks.** A quarter of a second after its program starts or
  writes output (a server says it is ready as it starts listening); at
  once as the daemon takes a running one over (adopted across a restart,
  or its holder reached again); and at once when a process holding
  one of its ports ends; at most once a quarter second for each terminal (`timers`'
  `ports_look_after`). Never on a timer: an idle machine looks nothing
  up. On Linux it reads the listening sockets through the kernel's socket
  diagnostics (netlink `sock_diag`) and matches their inodes to the
  terminal's processes' open descriptors (`/proc/<pid>/fd`); on macOS it
  reads each process's sockets through libproc. Every descriptor of the
  terminal's processes is read. A lookup that fails tells nothing: the
  ports told stand, the processes holding them stay watched, and the
  next look tries again. Failures are said in the daemon's log, a
  different one at once, the same one again at most once a minute.
- **`Ports { id }`.** An Owner of the machine only (a member is refused:
  `only an owner of this machine is told the ports its programs listen
  on`): every TCP port this user's processes on the machine listen on,
  in a terminal or not, looked up as it is asked: `PortList { id, ports }`.
- **A peer that doesn't know them.** A client that doesn't list `"ports"`
  is never sent `TerminalPorts`. An Owner's is sent, under its `seq`, the
  terminal's `Terminal` change in its place (its listing as it is then),
  so its numbering has no gap: a client of 0.1.6 or earlier skips the listing's
  `ports`, and legacy carries none.

### Capabilities

`Welcome` lists **capabilities**, feature strings a client checks for
instead of comparing version numbers. A daemon lists only
what it has built: today `"sessions"`, `"events"`, `"keep"`
(`Keep`, `Remove`, and `keep` on `Create` and `Start`), `"exec"`,
`"files"` and `"put"`, and `"trust"` (`Key`, `Net`, `Trust`,
`Untrust`, `TrustName`, `TrustAdd`, and members' fingerprints), `"machines"`
(`Machines`, `MachineAdd`, `MachineRemove`, `MachineName`) and `"invites"`
(`Invite`, `InviteWait`, `Invites`, `InviteRemove`, and joining on
`yori-pair`), `"pairing"` (`PairOpen`, `PairDial`, `PairConfirm` and a
pairing's channel, and `Nearby`) and `"in-place"`
(`HandoverInPlace` and its answer `HandingOverInPlace`, appended after
every other message in version 8), `"structure"` (each session's
`structure`, a machine's `pins`, `Arrange`, `EditPins`, and their events)
and `"program"` (each terminal's foreground program in the listing,
`TerminalInfo`'s `program`) and `"leave-for-good"` (`LeaveForGood`) and
`"history"` (`AttachWithHistory` and `History`) and `"update"` (`Update`,
`LastUpdate`) and `"asks"` (`AskControl`, `CancelAsk`, `TurnDown`,
`AskEnded`, `AskWithdrawn` and `Present::asking`) and `"roles"`
(`MemberRole`) and `"control-news"` (`ControlMoved`, `HandBack` and the
keys-go-nowhere notice) and `"access-news"` (`AccessChanged`)
and `"session-history"` (`SessionHistory`, `SessionsEnded` and
`HistoryAdded`). A daemon that lets a newer hello in without saying its own
version is taken to speak the version its capabilities show
(`proto::daemon_version`): 38 without `"chat"`, 37 without `"relay"`, 35
without `"conversation"`, 34 without `"worktree-sizes"`, 33 without
`"worktrees"`, 31 without
`"release"`, 30 without
`"restarting"`, 29 without
`"nearby-pushed"`, 28 without
`"reach-kind"`, 27 without `"machine-seen"`, 26 without `"private-move"`, 25 without `"shared"`, 24 without
`"orchestrate"`, 23 without
`"seen"`, 22 without
`"agent-list"`, 21 without `"session-history"`, 20 without `"agent-status"`, 19 without
`"control-news"`, 18 without `"roles"`, 17 without `"asks"`) and
`"agent-status"` (`AgentStatus` on terminals' channels)
and `"agent-list"` (each terminal's `started_by` and `agent` in the
listing; version 23) and `"seen"` (`Seen` and
`AgentInfo::seen`; version 24) and `"orchestrate"`
(`Run`, `Send`, `Keys`, `Read`, `Caller`, `TerminalInfo::parent`,
`AgentInfo::asked_at` and `moved_since_asked`; version
25), `"shared"` (`SessionInfo::shared`, `Change::Shared`, and a
structure only for a shared session; version 26: a
daemon without it is taken to speak 25), `"private-move"`
(`MovePrivate`, `MovedPrivate`, `TakenPrivate`, `Change::TakenPrivate`,
`Happened::TakenPrivate` and `ControlHow::TakenPrivate`; version 27: a
daemon without it is taken to speak 26), `"machine-seen"`
(`MachineInfo::seen_ago`; version 28: a daemon without it is taken to speak
27) and `"reach-kind"` (`ReachedMachine`; version 29: a daemon
without it is taken to speak 28, and is told every reach as
`MachineReached` with no refusal) and `"nearby-pushed"` (`WatchNearby`,
`WatchingNearby`, `NearbyFound`, `NearbyGone`, `NearbyEnded`; version 30: a
daemon without it is taken to speak 29, and is asked `Nearby` each time a
client wants to know)) and `"restarting"` (the close code a restarting
daemon gives its connections from other machines; version 31: a daemon
without it is taken to speak 30) and `"release"` (`Release`; version
33: a daemon without it tells nothing of releases, and is taken to
speak 31) and `"worktrees"` (`Worktrees`, `RemoveWorktree`,
`WorktreeList`, `WorktreeRemoved`; version 34: a daemon
without it is taken to speak 33, and is never asked either) and
`"worktree-sizes"` (a `WorktreeList` of linked worktrees only, each with
its `Worktree::size`, sent again once measured; version
35: a daemon without it is taken to speak 34, which no client of this
build reaches) and `"conversation"` (`Create`'s and `Start`'s
`conversation`, `TerminalInfo::conversation`, and `TerminalStarted`'s
`conversation` and `folder`; version 37: a daemon
without it is taken to speak 35, and this build's client
starts nothing with a conversation there) and `"relay"` (what relays
need, `ClientMsg::Relay` and `ServerMsg::HomeRelay`; version 38: a daemon
without it is taken to speak 37) and `"chat"` (the chat requests, their
answers and a chat's watch; version 39: a daemon without it is taken to
speak 38, and is never asked for chat). From major 1 on a capability is
registered with the release that added it, and a client lists those it
reads in its hello: `"files-not-read-news"` (0.1.3: `FilesNotRead`, The
files a daemon didn't read, above), told only to a client that lists it,
`"checked-end"` (0.1.4: `EndChecked` and what it answers, A checked
end, above; a daemon lists it, and what it adds to the listing, the
removal and the history is sent to every client of major 1, which an
older one skips), `"not-there"` (0.1.4: `Refusal { not_there }`,
nothing at a listing's or a read's path, Exec, files and put, below),
sent only to a client that lists it (any other is told the same in words),
`"file-ops"` (0.1.50: `CreateFile`, `CreateFolder`, `RenamePath`,
`DeletePath`, `ReadFile`'s `max_bytes`, `WriteFile`'s `create_new` and size
past 8 MiB, and the refusals they are told as values; Exec, files and put,
below), sent only to a daemon that lists it,
`"forward"` (0.1.7: the forward requests and their news, Forwards,
above), `"ports"` (0.1.7: `TerminalInfo::ports`, the change
`TerminalPorts`, and `Ports`; A terminal's ports, above), whose change is
told only to a client that lists it, `"usage-id"` (0.1.29: `UsageId`
and its answer, Requests and answers, below), and `"fork-conversation"`
(0.1.34: `ForkConversation`, `ForkCreated`, `ForkUncertain`). Without
`"fork-conversation"` in a major 1 welcome, a client prompts for an update
without sending a fork, and never retries a fork after losing the answer.
**Display facts**
(a client's colours and cell size, so the daemon answers programs' colour
and size queries the same whoever is attached) wait for a later gate
(Q-DISP-1); until then those queries reach the driver's
terminal.

### Session history

Built (`yori_daemon::history`; sessions.md,
The session history). Each session's machine records what happened in
it as values, never sentences or content, and tells them as they are
recorded (`HistoryAdded`) and when asked (`SessionHistory`):

- **`HistoryEntry { number, at, what }`**: `number` 1 for the session's
  first entry, one more for each after, never reused (dropping older ones
  keeps those left); `at` the time by the machine's clock, milliseconds
  since 1970 (UTC); `what` a `Happened`.
- **People** in an entry are `Person { name, fingerprint?, you }`, as in
  control news: named as the machine called them then, their key's
  fingerprint (none on the machine's own socket, one person), and `you`
  true for the machine's owners (D26), since whoever reads a history is
  one of them.
- **`Happened`**: `Joined { who, role, invite? }` (their first connection
  in the session; `invite` the invite whose key code they came with, the
  two one event), `Left { who }` (their last out, not back within a minute: a
  reconnect is recorded as neither), `Role { who, was?, now?, by? }` (a
  role changed, `now` none when taken away; `by` the owner who did it:
  `MemberRole`, `Untrust`, or the member themselves leaving for good),
  `InviteMade { invite, by, role, seconds }`, `InviteUsed { invite, by,
  role }` (let in with an invite, and not come into the session within a
  minute: when they do, it is their `Joined`), `InviteEnded { invite, how, by? }`
  (unused: `InviteEnd::Revoked` with who took it away, `Expired`,
  `Failed`), `Control { terminal, address, moved }` (the same
  `ControlMove` the terminal's watchers were told, as an Owner of the
  machine is told it: `Lowered`'s `by` named only if that owner's device
  is in the session, as ever; "nobody drives because the driver left" is
  held a minute, and their driving it again within it records neither),
  `TerminalStarted { terminal, address, by?, command, conversation?,
  folder? }` (`by` none: the daemon brought a kept one back; the command
  as listings show it, at most 1 KiB; from version 37, for a terminal
  started with a conversation and only then, that `conversation` and the
  `folder` its holder started the program in, as the holder says it
  with the start (`StartedIn`, holder revision 9): the `cwd` asked for if
  it is a folder, else the holder's home, else `/`, so the folder the
  agent ran in and keeps its conversation under, which a resume asks for;
  none from a holder of an older revision, nor longer than 4096 bytes),
  `TerminalEnded { terminal, address, code?, by? }` (`by`: who ended it,
  A checked end, above; none when its program ended by itself),
  `TerminalLost { terminal, address }`, `TerminalRemoved { terminal,
  address, by? }` (`by` none: the oldest of too many exited ones),
  `TerminalKept { terminal, address, keep, by }`, `Dropped { entries }`
  (older entries went to keep the bounds: always the first entry left)
  and `SessionEnded`.
- **Reading** is an Owner of the machine's only: a member's
  `SessionHistory` is refused as a session it may not see would be, and
  a member's subscription is never told `HistoryAdded`. It is sent by the
  subscription's sender, like `AccessChanged`: no `seq`, never kept for
  resuming, at most 1024 waiting for one subscriber (past them it is sent
  `Missed` and a fresh snapshot, and a `Subscribe` that replaces the
  subscription takes with it those it hadn't been sent, its answer a
  `Snapshot`); a client reads what it shows again on every `Snapshot` and
  `Resumed`.
- **Bounds and keeping**: 10,000 entries or 2 MiB a session, 64 MiB the
  machine (typing entries first, then the history that ended longest ago
  loses its oldest first), 30 days after its session ends (sessions.md).
  Typing entries (version 25) are bounded apart: the newest 500 a
  session, the first left of them saying how many went
  (`TypingDropped { entries }`), never counted toward the 10,000 or the
  2 MiB, never making another entry go.
- **The private move** (version 27): **not recorded**, neither the move nor
  control ending with it. `TakenPrivate { terminal, address, to, by }` and
  `Control { .. how: TakenPrivate { by } }` stay readable: a history written
  by the first build of the move holds them.

### The private move

Built (`yori_daemon::private`; sessions.md,
Sessions). `MovePrivate { id, terminal }` on channel 0 takes a terminal
of a **shared** session out of it into a new session of the same machine
of the asker's own: the one case where a terminal changes session.

- **Who:** an Owner of the terminal's session, by the role the
  connection's grant gives there (D3, D18; this machine's owners always
  are). Refused, changing nothing, each as an `Error` in the daemon's
  words: anyone else (`only an owner of api can move api/2 to a private
  session`); a solo session's terminal (`api isn't shared: api/2 is
  private already`: shared is the session's `SessionInfo::shared`, the
  daemon's one fact of it: a person other
  than this machine's owners has a role there, connected or not); one that
  has ended (`api/3 has ended: only a running terminal moves to a private
  session`); a session's only terminal (`api/1 is the only terminal of
  api: it can't leave it`; `api/3 and its helpers are all of api's
  terminals: they can't leave it`); a terminal that is its tab's only pane,
  whatever else the session has (`api/2 is its tab's only pane: it can't
  leave api`; one in no tab of the structure has no pane to close); a
  helper
  on its own (`api/t is a helper of api/3: it moves only with it`: its
  parent decides); and while the daemon hands over (`the daemon is
  restarting; try again in a moment`).
- **Helpers go with their parent**: moving an
  agent takes its helpers, and theirs, from its session, in the same
  step and by the same rules, those that have ended too, still listed with
  their last screens: each keeps its id, number, name and parent;
  for each, control ends and the others' channels close, as silently
  But a private move never closes a tab of the shared layout: where
  a helper is its tab's only pane the whole move is refused, nothing moved (`api/t, a helper of
  api/3, is its tab's only pane: api/3 can't leave api`), and so where
  the agent and its helpers are all of a tab's panes (`api/3 and its
  helpers are all of a tab's panes: they can't leave api`). Helpers in no
  tab go.
  The answer names the agent's address there.
- **The new session** is named after the old one with the first free
  number, as every session's name is made unique (`api-2`), and only
  the asker's person is in it: this machine's owners see every session,
  so nothing is written to the trust store. The terminal keeps its id,
  number and name (`api/2` is `api-2/2`), its holder, PTY, screen and
  scrollback; nothing of its program is touched. One move at a time.
- **In one step,** under the sessions' lock and each terminal's in turn: control
  every watcher who may not see the new session stops watching it (this
  machine's owners stay, and a grant of some sessions that let an Owner
  move it is given the new one too), and nothing more of it reaches their
  channels, not even control ending; then control of it ends, whoever
  drove (`ControlMoved { how: TakenPrivate { by } }` to the watchers who
  stay, recorded nowhere), every asker's ask with it; its pane leaves the old session's
  structure (an edit naming it is refused: `that pane was closed: its
  terminal api/2 was moved to a private session`); and the event log
  hears of it once all of them are there: to a subscriber who may see the
  new session, its `SessionAdded` (with the terminals) first, then the old session's
  changes, the terminal's leaving as `Change::TakenPrivate { session,
  terminal, by, to }` (`to` the new session's id, `by.you` true to this
  machine's owners when one of them moved it), in place of a
  `TerminalRemoved`; to anyone else, only that `TerminalRemoved`, nobody
  named, and nothing of the new session.
- **The others' channels** on it are then closed: `Closed` and nothing
  before it, neither why nor who moved it (2026-11-13: "The
  pane should disappear and there deamon shared layout would update
  naturally, no one else will see this session").
  Their app's pane has gone with the `Structure` change already. The asker's channel, and every channel of this machine's
  owners, carries on: the same terminal, nobody driving, the first key of
  someone who may drive taking it.
- **Written down first:** the terminal's record (its new session, in
  `terminals.state`), then the sessions file with the change made in
  memory under its write lock, so a crash at any point brings it back in
  one session or the other, never in both, and once the record is
  written, in the private one; no state format changes. Answered
  `MovedPrivate { id, session, terminal }` (the new session's id and the
  terminal's address there) once all of that is done.

### App actions

Client major 1 reserves 460–509 for `agent-tools` (0.1.43). Channel 0
request `WatchAppActions` (461) opts a machine Owner connection in until
disconnect and returns `Done`. A normal subscription does not opt in.
Only a local machine Owner may send `OpenInApp` (460). The daemon checks
the live terminal and current grants. A network sender or member gets
`NotAllowed`, an ended caller `Ended`, an exhausted bucket `Busy`.

The target is one of `OpenFile` (existing regular file path and optional
one-based line, end_line at or after that line, column) or `OpenChanges`
(existing folder and optional file selection). Absolute UTF-8 paths are
limited to 4096 bytes with no NUL. Unknown placements read as unspecified.
Split, tab and focus are hints. Invalid targets fail the request alone. The daemon
sends `OpenAsked` (461, id 0) with that target and optional originating
terminal id. `OpenedInApp` (460) counts successful queue deliveries in
`delivered_to`. Each listener queues eight requests and drops excess
without `Missed`. No seq, history, replay or handover state. The SDK
accepts offline subscriptions and opts in on each supported connection.
Older apps receive nothing. For older daemons the SDK skips the watch
and names the release needed to open.

### Orchestration

Built (agents.md, Orchestration). Version 25,
`"orchestrate"`. Every request below is decided by the connection's
grant, as any is. **From inside a terminal** the grant is that
terminal's starter's: on this machine's socket the daemon reads the
connecting process's pid from the socket's peer credentials and the
`YORI_TERMINAL_TOKEN` in that process's environment, and a token that is
one of its terminals' makes the connection act as that terminal's
starter (their person, and what the trust store gives their key now:
Owner of the machine for this machine's own socket or one of its
devices, a member's roles otherwise; a starter no longer trusted is
refused at the greeting). A token the daemon signed (its home's token
key) that names none of its terminals, running or ended, is refused at
the greeting too: the terminal has ended, or can't be reached yet.
Nothing a client says names the caller. A
connection over the network, or from outside every terminal here, is
what its transport makes it, as ever.

- `Run { id, name?, command, cwd?, outlive }` (channel 0): starts a
  **helper** of the caller's terminal, in its session, started by its
  starter, its `parent` that terminal, in no tab, never kept; answered
  `Ran { id, helper, parent }` (each a `Placed { id, address }`) once it
  is listed. Refused `NotInTerminal` outside every terminal, `NotAllowed`
  for a Viewer, `Ended` when the caller's terminal has ended,
  `TooManyHelpers { most }` past `MAX_HELPERS` (32) running helpers of
  the parent or `MAX_SESSION_HELPERS` (256) in the session. When a
  parent's program ends (exits, is ended or lost), its running helpers
  not started to outlive it are ended as `Kill` ends one (theirs follow
  as they end); removing a parent removes its exited helpers.
- `Send { id, terminal, text, enter }` and `Keys { id, terminal, keys }`
  (channel 0): type into `terminal` as the connection's person, never
  taking control (D26): delivered while that person drives it, or nobody
  does and they may drive. The daemon holds the request until no
  person's keys have reached the terminal for `QUIET` (1 s), at most
  `quiet_most` (30 s; every timer here is in `yori_proto::timers`, shorter
  for tests: testing.md, "Timers in tests"); a timer runs only while one
  waits. The text
  (at most `MAX_SEND`, 1 MiB) is pasted as the program asked (bracketed
  while it turned bracketed paste on), then Enter if `enter`; each
  `KeyPress { key: NamedKey, ctrl, alt, shift }` (at most `MAX_KEYS`)
  is encoded by the terminal's own screen in its keyboard modes now
  (`yori_vt::KeyEncoder::set_modes_from`). All of it goes to the
  program at once. Answered `Done` once delivered, else `Refused` with
  `NotFound`, `NotAllowed` (a Viewer), `DrivenBy { by }`, `Busy`,
  `Ended` (exited, lost or unreachable, or the daemon is connecting to
  its holder again: never held, unlike a person's `Input`) or
  `InputStopped` (its input latch is closed); nothing is typed then. Delivered, the terminal's
  agent record notes the turn it is at (`AgentInfo::asked_at`, its state
  not moved since: `moved_since_asked: false`), listed at once.
- `Read { id, terminal, history }` (channel 0): answered `Text { id,
  text: ScreenText }`: the visible lines and the newest `history` lines
  of scrollback before them (at most 10,000) as plain text (no escape
  sequence or control character, soft wraps joined), the cursor, size,
  title, folder, whether the alternate screen is shown, and the listing's
  agent status. Anyone who may watch the terminal may read it, without
  attaching: presence doesn't change. `Refused { NotFound }` for one
  the connection can't see.
- `Caller { id }` (channel 0): answered `Caller { id, caller? }`: the
  terminal the connection was made from, if still running.

`yori wait` asks nothing: the client crate decides from the listing's
events whether a turn owed since `asked_at` has ended
(`yori_client::orchestrate::settled`). The session history records a
helper started (`Happened::HelperStarted`, in place of its
`TerminalStarted`) and each `Send` and `Keys` (`Happened::TypedInto {
terminal, address, by, from?, from_address?, times, last }`: who, from
which terminal, into which, how many times), never what was typed. One
entry per caller (terminal and person), terminal and minute from its
first: more within it raise `times` and `last`,
and the entry is told again (`HistoryAdded`, the same number), which a
client shows in place of the one it has. Nothing waits for the minute to
end; the next send after it makes a new entry.

### History before attaching

Built (capability `"history"`). A redraw carries only
the visible screen (sessions.md, What a redraw carries), so a pane that
shows a terminal for the first time asks for its **history** too: the
newest rows of its screen's scrollback, of the primary screen also while
a program is on the alternate one.

- **Asked with `AttachWithHistory`**, decided as `Attach` is: the
  terminal must be one the connection's grant shows, so history goes only
  where the screen goes (D3). `lines` is rounded up to 100, 1,000 or
  10,000 (above 10,000 it is held at 10,000), so a screen state's history
  is written out at most three times however many lines each attach asks
  for; 0 asks for none (an empty last piece still comes).
- **What is sent:** the rows as text with their colours and attributes
  (the formatter's VT output: SGR and characters, nothing else), soft
  wraps kept so they reflow on the receiver, at most 4 MiB: past that the
  oldest rows are left out. Of the screen state the redraw `Attached`
  carries is of, taken under the terminal's lock with the redraw and the
  subscription to the output after them, so the three agree: only a
  snapshot of the screen is taken under the lock, and the rows are
  written out from it on a blocking thread before the channel sends
  anything. Built once per screen state and rounded number of lines, and
  shared by everyone who asks at that state, as the redraw is.
- **In order on the channel:** `Attached` (the redraw), then `History`
  pieces of at most 64 KiB, the last saying so, then everything else
  (presences, notices, live output). The redraw's credit is taken only
  after the last piece; each piece waits until it fits in the credit
  left, so a slow link takes it at its own pace. Output meanwhile waits
  for the forwarder; one that overflows the 1024 waiting is caught up
  after the history as any channel that fell behind is (the latest
  redraw, never what it missed). A history not all sent within 10 s (a
  link too slow, or a client that grants nothing back) is sent no more:
  an empty last piece ends it, sent whatever the credit, as a redraw is.
- **The client** feeds the pieces, in order, to a screen made fresh at
  `Attached`'s size, then pushes what they left on its visible screen into
  its scrollback (`yori_vt::Screen::end_history`: the pen reset, line feeds
  at the bottom row, the cursor home), and only then applies `Attached`'s
  redraw to that same screen. A line wrapped across the history's last
  row and the screen's first is broken there.
- **Not on a reconnect**: attaching again keeps the
  screen's own scrollback, and asks with `Attach`.

### Exec, files and put

Built. What an Owner of the machine (or, for put, a terminal's
driver) does on it without a terminal. Every one is decided by the
connection's grant (D18): `Exec` and the file requests need Owner of the
machine (`only an owner of this machine can run commands`, `… read
files`), which names nothing; a `Put` names its terminal as `Attach`
does, so one outside the grant is refused as one that doesn't exist. A
refusal is an `Error` with the request's id on channel 0, with nothing
opened and nothing changed.

**Nothing there, as a value.** A `ListFolder` or `ReadFile` that finds
nothing at its path is refused `Refusal { not_there { path } }` (major
1's case 11) on channel 0, to a client whose hello listed `not-there`:
the system said there is no such file or folder (`ENOENT`) as the daemon
resolved the path, symlinks followed, or opened, read or listed what it
resolved to. So a path that never was, one removed, one under a removed
folder and a symlink that leads nowhere. `path` is where the daemon found
nothing: absolute, a relative path joined to home (or, when it went
between being resolved and being read, the path it had resolved to). The
owner check comes first, so a member is refused as a member whatever the
path and never learns whether something is there. Anything else that
stops a listing or a read (a file listed or a folder read, a file on the
way, a symlink loop, no permission, a path refused before it is looked
for, a daemon handing over) is the `Error` in words, and so is every
other request that finds nothing at its path (`EditFile`, `Exec`'s `cwd`,
`Put`, `EditPins`; and `WriteFile`, to a client that doesn't list
`file-ops`, below). A client that doesn't list
`not-there` (one of 0.1.3 or before, legacy, `yori`'s own connection,
the harness's) is told the same in words, `there is nothing at <path>`;
a daemon without the capability (0.1.3 and before) says only that, and
the client crate gives it as the daemon's words, never reading them as
nothing there.

**What stops a file operation, as a value.** To a client whose hello
listed `file-ops`, a refused `CreateFile`, `CreateFolder`, `RenamePath`,
`DeletePath`, `ReadFile` or `WriteFile` says why as a value where it is one
of these: `not_allowed` (not an Owner of the machine, decided first),
`not_there { path }`, `already_exists { path }` (major 1's case 13) and
`not_empty { path }` (case 14), `path` being where the daemon found it, as
resolved. Anything else is the `Error` in words, as is all of it to a client
that doesn't list `file-ops`: one that lists `not-there` alone reads a value
only as the answer to a listing or a read. An upload that is refused as it
ends (a `create_new` one that finds something at its path by then) says so
in its last message, `Failed { message, refusal? }`: the words for every
client, and the value beside them, only for a client that lists `file-ops`.
A value a later release adds is read as none, leaving the words.

**Transfers.** `Exec`, `ReadFile`, `WriteFile` and `Put` each open a
channel of their own (the lowest free number, as `Attach`; at most 256
channels of either kind on a connection), whose first message answers the
request: `ExecStarted { id }`, `Reading { id, file }` or `Ready { id }`.
Its bytes flow under the channel's credit (D19), and one last message
ends it: `ExecEnded`, `ReadEnded`, `Written` or `Failed { message }`
(`ServerMsg::ends_transfer`). Then it waits for the client's `Close`, as a
terminal's channel after `Exited`. A client that closes it before then
cancels it.

- **Daemon to client** (`ExecOutput`, `Data`): each costs its bytes plus
  64 of the channel's 1 MiB credit, as `Output` does, and the client
  grants it back as it takes it. One that doesn't fit waits for credit:
  nothing is dropped and nothing is redrawn, and the daemon holds at most
  what the bounds below allow (an exec's output is read on, and what is
  past its bound dropped, so the command never waits on a full pipe).
- **Client to daemon** (`Data`): an upload starts with 1 MiB of credit and
  each `Data` costs its bytes plus 64; the daemon grants it back with
  `Credit { bytes }` as it writes each to disk. One that sends past its
  credit, or past the `size` it said, ends with `Failed`, and nothing is
  written.

**Exec.** `Exec { id, argv, cwd?, env, stdin?, timeout? }` runs `argv`
through the user's login shell (`$SHELL -l -c 'exec "$@"'`, which first
puts Yori's own programs back at the front of `PATH`: sessions.md), in the
current holder, capped and ended as a terminal's program is (its own
cgroup or `RLIMIT_NPROC`, and its own token: sessions.md, Other machines).
`cwd` is absolute or relative to home, resolved and checked in the daemon
(home if not given); `env` is added over the daemon's environment;
`stdin` (at most 1 MiB, `MAX_EXEC_INPUT`) is its input, else it has none;
`argv` and `env` take at most 256 KiB together (`MAX_EXEC_ARGS`);
`timeout` is 1 to 3600 s, 60 s if not given. Its output comes as
`ExecOutput { stream, bytes }` (`Stdout` or `Stderr`), as it is written,
at most 1 MiB of each (`MAX_EXEC_OUTPUT`); then `ExecEnded(ExecEnd { code?,
signal?, timed_out, stdout_cut, stderr_cut })`, once it and everything it
started have ended. It is ended (hangup, terminate, kill, then everything
it started) at its timeout, when its channel is closed, when its
connection goes, and when the daemon goes (a planned restart too: the
holder ends the execs of the connection that ends, and `Failed` says `the
daemon restarted; the command was ended`; a daemon handing over refuses
new execs, file requests and puts with `the daemon is restarting; try
again in a moment`). If its holder stops first, the
daemon ends what it started and sends `Failed`. The login shell is the
one `SHELL` names when it takes `"$@"` (`sh`, `bash`, `zsh`, `dash`, the
`ksh`s, `ash`, `yash`, `posh`); fish runs `fish -l -c 'exec $argv'`; any
other (nushell, the `csh`s) gives way to `/bin/sh -l -c 'exec "$@"'`.
With no `cwd`, the daemon's home is passed explicitly.

**Files.** Paths are absolute or relative to home, at most 4096 bytes
(`MAX_PATH`), no NUL, and resolved in the daemon with symlinks followed;
every answer carries a `FileInfo { path, size, modified, mode, inode,
changed }` with the path as resolved. `Stamp { size, modified, inode,
changed }` (written `<size>@<mtime>@<inode>@<ctime>`, each time
`<secs>.<nanos>`) is a file as it was seen: another file put in its place
is a change even with the same size and mtime. Files are opened
`O_NONBLOCK` and must be regular files: a FIFO, a device or a socket is
refused at once (`isn't a regular file`), never waited on.

- `ReadFile`: `Reading { id, file }`, then `Data` (in pieces of at most
  64 KiB, `DATA_CHUNK`), then `ReadEnded { cut }` (`cut`: the file had
  more). Without `max_bytes`, at most 8 MiB (`MAX_READ`), past which an
  older client takes the read as broken. With `max_bytes` 0, the whole
  file, as big as it was when opened (`Reading`'s `size`): one still being
  written to ends there, not `cut`; one that says no size (`/proc` has some)
  is read to its end, at most `MAX_READ`. With any other `max_bytes`, at
  most that. A folder is refused (`list it instead`); nothing there is
  `not_there` (above).
- `WriteFile`: any size for a client that lists `"file-ops"`, else at most
  8 MiB (`MAX_WRITE`). The bytes go to a temporary
  file in the same folder, flushed to disk, given the mode (an existing
  file's, or 0644) and renamed over the file, then the folder is flushed:
  `Written { file }`. With `unchanged`, it is refused (at the start, or
  `Failed` just before the rename) if the file isn't as that stamp says.
  Through a symlink it replaces the file the link leads to. Since the
  file is replaced, not written in place, its other hard links keep the
  old bytes and its extended attributes and ACLs aren't kept; so a file
  of another user's (the rename would make it this user's) and a
  read-only file are refused, each saying so. An upload that gets no byte
  for 60 s (`UPLOAD_IDLE`) is cancelled, its temporary file removed.
  With `create_new`, it is refused `already_exists` if anything is at the
  path, a symlink that leads nowhere included, at the start or as it ends
  (`Failed`): the temporary file is linked to its name (`linkat`, which
  never replaces) and its temporary name removed, or, on a file system
  with no links, renamed as `RenamePath` does. `create_new` and `unchanged`
  together refuse the message.
- `CreateFile`, `CreateFolder`, `RenamePath` and `DeletePath` act on the
  name at the end of the path, in its folder as opened once: symlinks on the
  way there are followed, the entry itself never is, and a folder swapped
  for a symlink meanwhile leads the act nowhere else. A path whose last part
  is `.` or `..`, and `/`, name no entry and are refused; so is one whose
  answer couldn't be said (not UTF-8, or longer than `MAX_PATH`, once
  resolved), before anything is changed.
  - `CreateFile`: `CreatedFile { id, file }`, mode 0644 less the daemon's
    umask.
  - `CreateFolder`: `CreatedFolder { id, path }`, mode 0755 less the umask,
    for each folder made with `parents` too.
  - `RenamePath`: `RenamedPath { id, path }`, `path` being `to` as resolved.
    Nothing is replaced: `renameat2(RENAME_NOREPLACE)`, on the Mac
    `RENAME_EXCL`; a file system with neither is checked just before. A move
    to another file system is refused in words.
  - `DeletePath`: `Done { id }`. For good: nothing goes to a trash, so a
    client asks its person first. With `recursive`, the folder is walked down
    by handle, never through a symlink, holding the same few descriptors
    however deep it is; what goes meanwhile is as good as deleted and what is
    added is deleted too, until a folder has been emptied 100 times. One that
    fails part way leaves the rest. At most 4 run at once in a daemon; the
    others wait. It goes on if its connection ends once begun. **Never
    deleted**, whoever asks: `/`, the user's home, the daemon's own
    (`YORI_HOME`) and every folder either is in, as named or with symlinks
    followed, known by path and by which folder it is (device and inode), so
    another spelling of its name is refused too; and such a folder met inside
    what is being deleted ends it there.
- `EditFile`: `edits: [Replace { old, new }]`, in order, each `old`
  occurring exactly once in the text the edits before it left; one that
  doesn't refuses them all (`edit 2: its old text isn't in …`). The result
  is written atomically as above, only if the file hasn't changed since
  it was read (and, with `unchanged`, since that stamp).
- `ListFolder`: `Listing { id, folder, entries, cut }`, every entry, hidden
  ones too, by name: `Entry { name, kind, size, link }` (`kind` of what a
  symlink leads to: `File`, `Folder`, or `Other`), at most 10 000
  (`MAX_LISTED`), `cut` if there were more. A file is refused (`isn't a
  folder`); nothing there is `not_there` (above).

**Put.** `Put { id, terminal, name, size }` (at most 64 MiB, `MAX_PUT`)
writes into `<base>/yori-<uid>/put/<terminal id>/` (`base`:
`YORI_PUT_BASE` if set, else the daemon's `XDG_RUNTIME_DIR` when it is set
and a private folder of the user's, else its `TMPDIR`, else `/tmp`; a base
others may write to is refused unless it is sticky; each folder below it
0700, opened as itself (never through a symlink) and checked to be the
user's own, and the file 0600 made and linked in the folder as opened, so
nothing swapped in along the path meanwhile leads it elsewhere: sessions.md,
Other machines) under `name`, a plain file name of at most
255 bytes (`MAX_NAME`) with no control character, or the first free name
after it (`shot-2.png`): it never overwrites. `Written { file }` gives its
absolute path. It is decided when the put begins (an Owner of the session,
or the connection driving the terminal) and again as it ends: refused
then if the terminal has ended or the sender no longer may (it stopped
driving). A terminal that has ended is refused from the start (`pair/1 has
ended: files are put only to a running terminal`), though it stays listed
until removed. An upload idle for 60 s is cancelled. The folder is removed
when the terminal leaves the list (`Remove`, the first of more than 32
exited terminals in its session to go, or lost), walking down to it
without following a symlink or making anything; an exited terminal still
listed keeps it.

### A machine's worktrees

Built (version 34, `"worktrees"`, and version 35,
`"worktree-sizes"`). The daemon finds the git repositories under
its machine's home and tells each worktree's facts as structured values; a
client runs no git to list them, and guesses none of these (D27). Both
requests are an Owner of the machine's only, decided by the connection's
grant as `Exec` is (`only an owner of this machine can list worktrees`, `…
remove worktrees`), each answered on channel 0; a refusal is an `Error` with
the request's id and changes nothing. A daemon handing over refuses both as
it refuses an exec (`the daemon is restarting; try again in a moment`).

**The search**. From the home down, a walk of folders only,
nearest first: a folder holding `.git` is a repository, and nothing
inside it is looked at (linked worktrees are found by asking git,
wherever they are); hidden folders, symbolic links and folders named
`node_modules` or `target` are passed over, and so is a folder on
another file system than the home's (a mount, an external drive: one
that no longer answers would hold the search for ever). No depth limit: at
most 100,000 folders looked at (`MAX_FOLDERS`) and 500 repositories found
(`MAX_REPOSITORIES`), past which the search stops and the answer's `cut` is
true. It runs on a thread of its own.

**What is kept**. The repositories the last search found are kept
in memory and in the daemon's state folder (`state/worktrees.json`), so
the first ask after a restart is answered from them. A `Worktrees` is
answered at once from them, each repository's worktrees read fresh, so
a worktree made a moment ago in a repository the daemon knows shows at
once. An ask that finds the last search over 5 minutes old (or kept by
a clock ahead of this one) starts another behind its answer (never a
timer): a repository it finds shows in the next answer. Only a daemon
with no search to answer from (its first ask ever, or its kept file
unreadable) waits for one. A folder found that
is seen to hold no `.git` any more is dropped, from the file too; one
that can't be looked at for now is kept.

**`WorktreeList { id, searched_at, cut, now, generation, repositories }`.** `searched_at`:
when the search that found these ended, in milliseconds since 1970.
`now`: the daemon's clock as it answered, in milliseconds since 1970: a
client works every age out against it (how long ago a worktree was made or
committed to, how old the search is), never against its own clock, which may
differ from that machine's. `generation`: where this list comes among the
daemon's lists and removals ("Lists and removals in order", below).
`repositories`, by path, each a `Repository { path, bare, default_branch?,
worktrees }`: its main checkout's folder; whether it is a **bare
repository**, whose `path` is then the bare
repository's own folder, which has no checkout: none of its worktrees
is `main`, and all are linked worktrees (it is found through any of
them under the home); the branch its worktrees are compared with, as the
changes view's "Branch vs main" picks it (the one `origin/HEAD` names,
`origin/main`; else `main`; else `master`; else none); and its worktrees
as `git worktree list` gives them. **Only what can be cleaned up**: a
repository's linked worktrees, never its main checkout, and no
repository that has no linked worktree; a bare repository's worktrees
are sent as any other's. Two folders
found that are checkouts of one repository are one repository. Each
`Worktree`:

| Field | What |
|---|---|
| `path` | Its folder, as git names it (absolute, symbolic links resolved). |
| `main` | It is the repository's main checkout: kept in the shape, false in everything sent. |
| `head` | `Branch(name)` (the short name, `feat/links`) or `Detached(commit)` (the full id). |
| `locked` | Git has it locked. |
| `gone` | Its folder is gone (git's `prunable`); git still keeps its record. |
| `made_at?` | When git made it, in milliseconds since 1970: the birth time of its record's folder in the repository's `worktrees/`. None for a main checkout, and where the file system keeps no birth time. |
| `state` | `Read(WorktreeFacts)`: what git read there (below). Or `Unreadable { reason }`: git couldn't read it, and why: git's first line that isn't a hint, without its `fatal:` (`index file corrupt`), or `git took over 30 s`. The worktree is still listed with everything above, and so are its repository's others: one worktree's failure hides nothing else. |
| `terminals` | The ids of the running terminals whose folder, as their listing says it, is in this worktree and in no worktree inside it. |
| `size?` | From version 35, in the other side's shape. The disk everything in its folder uses, in bytes; none while the daemon hasn't measured it (Sizes on disk, below). |

`WorktreeFacts`:

| Field | What |
|---|---|
| `last_commit_at?` | When its checked-out commit was made (its commit time), in milliseconds since 1970; none on a branch with no commit. |
| `compared_with` | What the daemon compared it with, which is what a client's diff of it starts from to show the same lines; a client never works a base out. `MergeBase { branch, commit, counts }`: the merge base (`commit`, its full id, from `git merge-base`) of its commit and the repository's default branch (`branch`, as `default_branch` names it), with `counts`, an `AgainstDefault { ahead, behind, files_changed, insertions, deletions }`: the commits it has that the default branch lacks and the other way round (`git rev-list --left-right --count`), and `git diff --shortstat` from that same `commit` to its working tree (to its own commit, when its folder is gone). `Head`: its own commit, when the repository has no default branch or the two share no history: only what is uncommitted differs. `Nothing`: it is on a branch with no commit, so everything in it is new. Counts travel only with a merge base: never zeros for what couldn't be compared. |
| `uncommitted` | The entries of `git status --porcelain=v1 -z --untracked-files=normal` there (a rename is one; new files count whatever the repository's config says of showing them); 0 when its folder is gone. |

**Sizes on disk** (version 35). A worktree's
size is everything in its folder, build output (`target`,
`node_modules`) included, as the disk blocks it uses (`st_blocks` × 512,
so a sparse file counts what it holds and a small one its whole block):
symbolic links are counted as themselves and never followed, nothing on
another file system than the folder's is counted or looked in, and a
file with several names (hard links) is counted once. A folder that is
gone uses nothing, and a folder in it that can't be read is passed over.
The daemon measures behind its answers, never in
one: an ask is answered at once with the sizes it knows, and starts the
measuring of each linked worktree it knows no size for, or whose size is
as old as a search may be (5 minutes, `worktree_search_age`: the same
age that starts the next search), one worktree at a time on a thread of
its own. An old size is still sent while it is measured again; a
worktree never measured is sent with no `size`.

**One walk is given at most 60 s.** Past that the daemon gives up on
that worktree (a folder on a mount gone stale would never end), keeps it
as one it couldn't measure for as long as it would keep a size, so it is
tried again only after 5 minutes and never while that walk still goes
on, and carries on with the next on a fresh thread. Where no thread can
be started at all, nothing is measured for now, and the list is answered
without sizes rather than refused.

**A size is one worktree's, never a path's.** The sizes are kept in
memory and in the state folder (`state/worktree-sizes.json`, beside the
repositories found), each by its worktree's folder with when git made
that worktree (`made_at`) and its repository, so a daemon that restarts
answers with them at once, and a worktree made later at a path where
another was has no size until it is measured itself. A size is
forgotten, in the file too, when its worktree is removed
(`RemoveWorktree`, before that is answered) and when git lists its
repository without that worktree; never because a repository was left
out of one answer (its listing failed, or its folder couldn't be
entered, that once), so a card doesn't go back to no size. What a walk
measured of a worktree forgotten, removed or made again while it was
walked is thrown away.

**When any worktree in an answer has no size, the daemon
sends that ask one more `WorktreeList`**, with the same `id`,
`searched_at`, `cut` and `generation` and the same worktrees and facts
(nothing is read with git again), `now` its clock as it sends, and each
worktree that lacked a size given the one measured since: once, when
none of them waits to be measured any more, and never when its
connection has gone meanwhile. It always comes: each of them is by then
measured, given up on, or no worktree any more. **A worktree still
without a `size` in that second list has none for good as far as this
ask goes**: the daemon couldn't measure it, or it was removed in
between; a client says so ("size unknown"), and nothing more comes.
Nothing is asked for it, and no client waits a set time or
looks again (D27). Measured on the dev machine: a worktree of 24 GB in
40,000 files (most of it one `target/`) takes 0.37 s the first time and
0.07 s once the file system has it cached.

The daemon reads every repository and worktree side by side, with at
most four git processes at once. Every read is run
with `GIT_OPTIONAL_LOCKS=0` (and the working tree's diff with
`diff.autoRefreshIndex` off, which optional locks don't cover), so it
never rewrites an index under a program working there; and with
`core.fsmonitor` off, and `--no-ext-diff --no-textconv` on the diff, so
it runs no monitor, diff program or text converter a repository's own
config names. Clean filters do run where a
changed file has one, as a `git status` there would run them, so a
filtered repository counts right. Each read may take 30 s, and is ended
if its connection goes. The daemon's git must be 2.36 or newer: an
older one, or none, refuses the request, saying so (`can't run git on
this machine: it is too old to list worktrees (git 2.36 or newer is
needed)`), never an empty list.

**`RemoveWorktree { id, path, force, delete_branch }`**. The daemon reads
git's list again for every repository it knows and takes `path` only as a
linked worktree's path in it, exactly as `WorktreeList` gave it: a main
checkout is refused (`<path> is a repository's main checkout: only a linked
worktree can be removed`), so is a bare repository (`<path> is a bare
repository: …`), and so is anything else (`<path> isn't a linked worktree
this machine lists`). It then runs `git worktree remove [--force] <path>` in
the repository's main checkout (in the bare repository, for one of its
worktrees). What git refuses (uncommitted or new files, a submodule checked
out, a lock) is an `Error` whose message is git's own first line, without
its `fatal:` (`'<path>' contains modified or untracked files, use --force to
delete it`), and nothing is changed. `force` passes `--force` once,
which removes all but a locked worktree. A worktree whose folder is
gone is removed the same way: git drops its record. One that is
`Unreadable` is asked of git like any other: a damaged index is git's
refusal, and `force` removes it. Terminals working there aren't ended.

A removal runs to its end: it has no time limit, and it isn't ended
when the connection that asked for it goes (nor is its branch's
deletion), since one stopped halfway would leave a worktree half
removed. So an `Error` is either git's refusal, with nothing changed,
or git's failure partway through deleting the folder (a file it
couldn't delete), in its words, with what it had deleted by then gone:
the next `WorktreeList` says what is left.

With `delete_branch`, and the worktree on a branch, `git branch -d`
follows (never `-D`), and `WorktreeRemoved`'s `branch` says how it went:
`Deleted { branch }`, or `Kept { branch, reason }` with git's first line
(`the branch 'feat/links' is not fully merged`; or why git couldn't be
run for it); `NotAsked` when it wasn't asked for, or the worktree was
on no branch. A branch kept is never an error:
the worktree is removed by then.

**Lists and removals in order**. Every
`WorktreeList` and every `WorktreeRemoved` carries a `generation`, a
number the daemon only ever counts up. A list takes its before it reads
anything; a removal takes its once the worktree is removed. The rule: **a
list was read after a removal exactly when the list's generation is
greater than the removal's.** Such a list can't show the removed
worktree, and what it says of the others is from after it went; a list
with a smaller generation was begun before the removal ended and may
still show it, whenever it arrives. Generations compare across every
connection to a machine and across its daemon's restarts: a daemon
counts on from its clock at its start (microseconds since 1970), or
from one past the **floor** the daemon before it kept, whichever is
greater. The floor is the last generation given when a removal last
took one, written to the daemon's state folder
(`state/worktree-generation`) before that removal is answered; lists
write nothing. So every list of a daemon started later is after every
earlier removal, even when the machine's clock was set back between
them. With no floor kept (no removal yet) the clock alone is counted
from; a floor that can't be read is the same, said in the daemon's log,
and never keeps a daemon from starting. A generation says
nothing else: it is no time and no count, and a client only compares
two of them (`Worktrees::is_after` in the client crate).

### Chat in a session

Built (version 39, `"chat"`; `yori_daemon::chat_relay`,
`yori_proto::chat`). A session's machine is its chat's **chat relay**
(product.md; never the network relay): it orders the chat's
changes, passes what devices post to every device in the chat, and holds
it for those away. Everything in these messages is bytes the devices made
with MLS (`crates/chat`), which the daemon checks against the chat's
public state and never opens: no message here carries a key that reads
one, and the daemon holds none. The cryptography is the clients'; this is
the carrying.

**Who may.** Each request names a `session` (by name or `#id`) and is for
anyone with a role in it, Viewers too, decided by the connection's
grant as every request is; one without is refused `ChatRefused {
NoSession }` (a watch among them), one value whether the session ended,
the role went or there never was one. A client asks every watch after
its first answer by the session's id (`#<id>`), never by its caller's
spelling, so `NoSession` refusing it means that session: its role there
is over. So it is never said of a session named by its id that the
daemon doesn't hold but may be there still, and of which this machine
keeps a chat: one the sessions file keeps for a later release's
terminals, or any while that file is a later release's, left alone as
the daemon started. That session's chat waits instead, as a watch's
status and as every request's refusal (`Waits { why: NewerBuild }`), and
nothing of it is let go. Only a chat kept is waited for, so what the
daemon keeps for such watches is bounded by the chats on its disk. A
damaged sessions file is no such case: its sessions ended as the daemon
started, and so did their chats.
While the daemon hands over (sealed), every request that would
change anything is refused `Restarting`, nothing changed (a look still
answers); the connection ends with the handover, or, the handover
failed, every chat watch is told `ChatAgain(Unsealed)`. A session that
ends while the daemon is sealed still ends its watches
(`ChatEnded(SessionEnded)`); nothing is written then, and the next
daemon deletes the session's chat, its session not live. The **device** a connection is in a chat is the
key its transport proved, or this machine's own device key on its socket:
never anything a message says (D3). A call from inside a terminal acts as
its starter, and may use chat only when this machine's own
user started it: from any other terminal every chat request is
answered `ChatRefused { NotThisHome }`, since that starter's keys aren't
on this machine and what is held for their device is theirs to take.
That holds for a process left over from a terminal since removed, too:
where a call came from is the connection's own fact.

**A session's chat.** A session has at most one chat, the first opened:

1. A client watches (`ChatWatch { id, session }`): the answer,
   `ChatWatching { id, status, session, held }`, comes on a new
   channel, the watch's, with the session's id, however the request
   named it (a client keeps a session's chat by its id, never by the
   caller's spelling), and `held`: the order of the newest item held for
   this device that it hasn't taken, 0 for none, so a client knows once it
   has taken everything that waited for it (`yori chat` prints the chat
   then, and ends). `ChatStatus { chat }`: `chat` is a `ChatNow`, one of
   three, never two at once: `Open { relay, info: ChatInfo { id, epoch,
   devices, waiting, held_back, you, roles, unread } }` (`roles` and
   `unread` below, "Who each device is, and what a person read"); `None {
   relay, next }` while the session has no chat, `next` the 16 random bytes
   the id of the chat to open begins with (below); or `Waits { why, waited
   }` while a chat is kept that the machine can't have back now, or the
   machine relays no chat now, or its session may be there though the
   daemon doesn't hold it, `why` a `WhyWaits`: `Unreadable` (its files
   can't be read now; read again at each ask and tending), `NewerBuild` (a
   later release kept it, or keeps its session in the sessions file, or
   wrote that file: update that machine), `Roles` (who has a role can't
   be read now: the trust store is a later release's, or needs a feature this
   one lacks, or holds an entry that may give a role in the session that
   this one can't read), `RelayKeys` (the
   machine's relay keys can't be loaded: its device key or relay key can't
   be read; every session's chat waits so, kept or not), and `waited` the
   milliseconds since this daemon first found it so for that `why` (a
   restart counts again), so a chat is offered to be dropped only once it
   has waited long enough. `relay` is the machine's
   **relay identity** (its device key, its relay key and the device
   key's signature binding them, 128 bytes as
   `yori_chat::RelayIdentity` reads them), the same for every session
   and across restarts; a chat that waits names none, as nothing is
   asked of it, so the type has no relay to give for missing relay
   keys. A client asks nothing of a chat that waits until its status
   changes, which every watch is told (`ChatNews`); any change asked
   meanwhile is refused `Waits { why }`.
2. With none, the client creates a chat whose id is the status's `next`
   (16 random bytes the daemon chose in memory for the session, never
   kept, and chosen anew after every end) followed by 16 random bytes of
   its own, naming that relay identity, with its own device alone in it,
   and sends its public state: `ChatOpen { id, session, public_state }`,
   answered `Done`. The daemon follows the chat from then on. One that
   names another relay, holds another device or more than one, or isn't
   a chat's public state is refused (`Invalid`); one whose id isn't 32
   bytes beginning with `next` is refused `NotNext`, nothing changed
   (the next status names the `next` to open with; a `next` from before
   a restart never matches); when the session has a chat already,
   `AlreadyOpen`: nothing is deleted, as the open held may be the
   client's own whose `Done` was lost, and the next status decides
   (naming its chat, the client marks it opened; naming another, the
   client's chat was never opened, is **stillborn**, and the client gives
   key packages and waits to be let in, as everyone after the first
   does). **Only a device of an owner of the session's machine opens
   it** (a chat starts with someone who can let
   others in): any other is refused `OwnersOnly`, and waits for an
   owner's device to open it. The daemon checks only the prefix: it can
   name any `next`, but never the half an honest device draws, so no
   machine can make an honest device open a chat under an id used
   before (`yori_proto::chat_id`). Files in the chat's place that no
   chat in memory stands for (one an end, a key change or a session's
   end couldn't rename out) are moved aside first (`.corrupt-<seconds>`),
   and if that can't be done the open is `NotKept`. **A chat's end is
   recorded first**, by one rename of its folder out of place
   (`.ended-<16 random hex>`) and a sync of `state/chat-relay/`: only
   then does it leave memory, its session given a new `next`, and its
   watches told `None { next }`. A disk that can't record it leaves the
   chat live, in memory and in place, nothing refused for it, the end
   tried again at the chat's next tending (said once in the log while it
   fails the same way). A chat read back that names a relay identity
   other than this machine's is moved aside, never had back
   (docs/architecture.md, `state/chat-relay/`). **An owner drops a stuck
   chat**: `ChatDrop { id, session }`, at a device of an owner of the
   machine (`OwnersOnly` from any other), drops a chat whose status is
   `Waits` for files that can't be read or relay keys that can't be
   loaded. The daemon reads it again first, as a look does, so one that
   would have recovered is refused `NotStuck`, as is a healthy chat, one
   a later release kept or one whose roles can't be read (each of which
   an update ends); a dropped chat's folder is renamed out of place
   (`.dropped-<16 random hex>`), kept as it was and never read again,
   and goes with its session. `Done`, or `NotKept` when the rename
   isn't done. The next owner's device to open chat starts a new one.
   A drop refused is asked again only by a person, never by a client or
   the daemon by itself.
3. A device outside the chat gives **key packages** (`ChatKeyPackages {
   id, session, packages }`, at most 8 of at most 4 KiB, in place of any
   the daemon held for it; `Done`). From then on it is listed in
   `ChatInfo::waiting` to every watch. At most **64 devices** wait at
   once: one more is refused `TooManyWaiting {
   most }` until one of them is let in or goes (one already waiting gives
   key packages again, uncounted; a device in the chat that keeps some
   for later counts among the 64, as it waits once it is out, so its
   removal never takes a chat past them). A device in the chat takes one
   (`ChatKeyPackage { id, session, device }`, answered `ChatKeyPackage {
   id, package }`, each given to one device; `NoKeyPackage` when none is left,
   `NoRole` for a device with no role in the session), and adds exactly
   the device it let in: the daemon never says who to add. **Only a
   device of an owner of the session's machine** takes a key package or
   commits an add (only owners invite and pair,
   and the daemon can't tell an add an invite asked for from one by
   hand), any other `OwnersOnly`. **Each
   device in the chat takes one** key package of a waiting device, so
   none takes them all: a second ask is answered with the same key
   package again (it adds with that one, again if its commit wasn't the
   one ordered), so an answer lost on its way loses no key package,
   until that device gives key packages again or is let in. Whether
   a key package is that device's is checked by the adder and by every
   device, never taken on the daemon's word.

**Posting.** `ChatPost { id, session, post }`, from a device in the chat
(`NotInChat` otherwise), answered `ChatPosted { id, order, at }` once it
is written down and held for every device it is for, or `ChatRefused`
with nothing passed on and the chat as it was:

- `ChatPost::ToChat(bytes)`: a sealed message (at most 8 KiB) or a
  commit that adds no device (at most 256 KiB). Held for every device in
  the chat, its poster too, so one order holds for all. A message is
  taken only in the epoch it was sealed in, `StaleEpoch { epoch }`
  otherwise, naming the chat's epoch now (its author seals it again once
  it has taken the commits up to that epoch: the client crate waits for
  exactly it, never guessing): every device takes it in the chat relay's
  epoch, and one a commit let in holds no key of the epochs before. **A message posted again** (the same bytes: a
  client that didn't hear back, or the next client of its home, posts it
  again) is answered with the `order` and `at` it was given and held
  once: the chat relay remembers the last 256 messages each chat took
  (`yori_chat::MessageId`, kept with the chat), whichever device posted
  them, and answers one of them so before it checks anything else (its
  poster may be out of the chat since, or the chat past its epoch: only
  the chat relay knows it took it). One taken before those is answered
  as any post, refused when its epoch is past or its poster out of the
  chat though it was taken, so a client takes a refusal of a message it
  posts again as no answer; a refusal of a message's first post means it
  was never taken. That is for clients that didn't hear back, not a defence against
  replays: an older message posted again is held anew in its own epoch
  alone, and every device refuses a message it opened before (MLS opens
  each once), so nobody reads anything twice. **A device posts
  no proposal** (`ProposalPosted`): a chat is changed by a commit, and
  the only proposals passed on are the chat relay's own requests to
  remove a device. (A proposal passed on stops every device sending
  until a commit carries it; one nobody may commit would stop the chat
  for good.) A change that comes sealed is refused `SealedChange`:
  changes go unsealed, so the chat relay can check and order them. Each is a
  value of its own, so a client branches on it, never on words (D27).
- **A commit that removes a device** is taken only when each removal is
  one the chat relay asked for, or of a device that has no role in the
  session any more, or when the commit is by a device of an owner of the
  session's machine (a removal from the chat alone: that device keeps
  its role, is held nothing more, and may give key packages and be let
  in again). Any other is refused `NotYoursToRemove { device }`.
- `ChatPost::Add { commit, welcome }`: a commit that adds exactly one
  device, with the welcome it joins with. The commit is held for every
  device and the welcome for the device added alone, right after it. A
  commit that adds a device without its welcome (or more than one) is
  refused (`WelcomeMissing`), an add by a device not an owner's of the
  session's machine (`OwnersOnly`), a welcome with something that adds nobody
  (`NothingAdded`), and a commit that adds a device with no role in the
  session (`NoRole { device }`): no device is in a chat that has no role
  in its session.
- `ChatPost::History { to, piece }`: a sealed piece of the chat's history
  (at most 96 KiB) for the device `to`, which must be in the chat and
  have a role; held for it alone.

**Order.** `order` counts everything the daemon took for the chat, from
1, and `at` is when it took it (milliseconds since 1970 by its clock):
everyone shows a message by them. Of the commits made for one epoch
the first is ordered; any other is refused `StaleEpoch { epoch }`, naming
the chat's epoch now: its author takes what is held for it (the ordered
commit among it) and builds its change again. A message sealed for an
epoch past is refused the same, naming the chat's epoch now too. A key package outside its
lifetime (a year, with an hour's allowance) by the daemon's clock is
refused before the commit is ordered (`OutsideLifetime`). Anything else the
chat's public state doesn't allow is `Invalid { why }`, in the chat crate's
words; over a bound, `TooBig { most }`.

**What a watch is passed.** On the watch's channel, after `ChatWatching`:

- `ChatItem(ChatItem { order, at, what })` for each item held for this
  device that it hasn't taken, oldest first, then each as it is posted:
  `ChatPassed::ToChat(bytes)` (for `Chat::receive`), `Welcome(bytes)`
  (this device was added) or `History(bytes)`. A device is held nothing
  from before its welcome, and a device a commit removed is passed that
  commit and nothing after.
- `ChatNews(status)` whenever the chat's status for this device changes:
  a chat was opened, a commit was ordered, a device waits or no longer
  does, where this device stands.
- `ChatEnded(end)`, its last message: `NoRole` (the connection's role in
  the session was taken away: nothing more is passed, at once),
  `SessionEnded`, or `NewKey` (the machine was given a new device key
  under a watch on its own socket, which watched as the old key's
  device: the chats that named the old key are gone, and the client
  watches again). The client closes the channel.
- `ChatAgain(again)`: what this chat's devices were refused as passing
  may be asked again now; the client asks again what it was refused,
  paced (at most once a second after it, doubling to once a minute while
  each try of one kind of request is refused again, reset only when
  that kind is answered without such a refusal). `Kept`: a write of the
  chat succeeded after one was refused `NotKept` (below). `Unsealed`: a
  handover failed and this daemon carries on, so what was refused
  `Restarting` may be asked again. `Room`: the machine counts at least
  the most a message or a piece of history may be (96 KiB) below its
  bound again, after one of this chat's devices was refused
  `MachineFull`.

A device says what it took with `ChatTaken { id, session, chat, through }`
(`Done`; `chat` is the chat's id, and one that isn't the session's chat
now changes nothing), once it has kept it: the daemon holds those items for it no
longer. What it didn't say taken comes again on its next watch, so
nothing is lost with a connection or a client that stopped. At most 64
items or 1 MiB wait untaken on one watch; more comes as the device takes
them. A watch isn't kept across a connection: a client asks again (the
client crate does). The channel takes nothing but `Close`.

**Who each device is, and what a person read**. `ChatInfo::roles` names the
role in the session of every device in `devices`, `waiting` and `held_back`,
as the trust store and the connections this process let in say: `Owner` for
every device of an owner of the machine (its own key among them; one person,
D26), a member's own key their role there. `ChatInfo::unread` is what the
asking device's **person** (D26: the machine's owners and its own socket are
one; a member is their key) hasn't read: the sealed messages ordered
after that person's **read mark** that devices not theirs sent. The
mark is set at the commit that first let one of their devices in (what
came before isn't theirs to read; the opening owner's at 0), raised by
`ChatRead` from any of their devices, never lowered and never past the
chat's newest order. A message by someone else raises each other
person's count as it is ordered; a read counts again what came after
the new mark from the latest 256 messages remembered (with who sent
each), and one further back than those counts only what they show,
never more than there were. Kept in the chat's `hot` file, so a restart
keeps them; a member without a role is forgotten as the chat is tended,
and every mark goes with the chat. A change of a person's count is told
to their watches alone (each watch's status is its own device's), as
`ChatNews`.

**Where a device stands** (`ChatInfo::you`): `Outside { key_packages }`
(not in the chat; how many of its key packages the daemon holds: with one
or more it waits), `Inside`, `Joining { epoch }` (a commit in `epoch`
added it and it hasn't taken its welcome, held after that commit: a
client takes a welcome only while told this, never guessing from its own
files), or `Behind` (in the chat, but something held
for it went before it took it, below: it can't follow the chat from where
it is, and nothing more is held for it, not the commit that removes it
either). The chat relay asks the chat to remove a device that is behind,
as for a lost role: once it reads `Outside`, its
client starts afresh, gives key packages and is let in again.

**A device that can't follow the chat**. A home in the chat by
the machine's word that can't follow it says so,
`ChatCannotFollow { id, session, chat, epoch, why }`, naming the epoch
it was told and why (`CannotFollow`): `Commit` (the commit made in
`epoch` doesn't open for it: the relay checks a commit's public part
alone, never what it seals to each device), `Missed` (it was passed
something of a later epoch than its state is in), `NoState` (it holds
nothing of the chat) or `Welcome` (its welcome can't be joined). It names
no device: the device it speaks for is the one its connection's
transport proved (D3), so nobody gets another device asked out. It is
acted on only for an epoch at or after the one the device was last let
in at and at or before the chat's, and once (a device already behind, or
a report from before a re-add, is answered `Done` and changes nothing).
A `Commit` report naming an epoch for which the relay records no commit
among its latest 64 is refused `CommitUnknown`, nothing changed: its
home reports the same epoch again as `Missed`. The chat relay takes the
device as behind, asks the chat to remove it, and **holds back its re-add**:
its key packages are given to no asker (`HeldBack { remaining }`, in
place of `NoKeyPackage`) and it isn't listed as waiting but under
`ChatInfo::held_back` (`HeldBack { device, remaining }`, the milliseconds
of its hold left when the status was made, so no two machines' clocks
are compared) until its hold ends; it still counts against the 64 that
may wait, its own key packages counted for it. The first hold is a
minute, each next twice the last, at most an hour; the wait goes back to
a minute once the device takes something past the welcome that let it
in. Every report lengthens the hold. Once two or more devices report one
commit, the daemon notes in its log, naming the session, the
fingerprint of the device whose chat key signed it and how many
reported it (counts, never content, only as good as the reports), and
each reporter's lengthening for that commit is undone: its next wait
back to its value before that report, its current hold cut to a minute
from its start; what undoes it is kept until the wait resets, so a late
second report still undoes it. Reports of the other kinds are counted in
the log by kind, never naming a signer. A hold is kept in the cold file
as its wall-clock end and its own length: read back, the time left is
the end less now, at most its own length. The chat is woken as a hold
ends, so its status lists the device as waiting again; a hold goes with
its device's role.

**Removing.** When a key's role in the session is taken away (`Untrust`,
a leave for good, the trust store's change of any kind), its watch ends
at once (`ChatEnded(NoRole)`), nothing more is held for it, its key
packages go, and the daemon asks the chat to remove its device: an MLS
external proposal signed with the machine's relay key, held for every
device in the chat as a `ToChat` item. The first client that takes it
commits it. A request dies with its epoch, so after every commit
ordered the daemon asks again for each device in the chat that has no
role or is behind, until none is left; it asks when it starts, too. It
never asks for a device to be added. A device a commit removed is still
passed that commit; one let in again before it took it is passed the
removal first, then its welcome and what came after, never what was sent
while it was out.

**A chat nobody can follow** (no device of an owner of the session's
machine in it has its role and isn't behind, so nobody in it may let
anyone in; every device lost its role or is
behind among the ways) is deleted with what it holds, and its watches
told (`ChatNews`, with no chat), the daemon's log saying what it saw of
each cause (how many owners' devices said they couldn't take an item,
naming the last, and its signer only if two or more devices reported
it; how many fell behind):
the next `ChatOpen`, by an owner's device, starts one afresh, and the
others are let in as usual; every home keeps what it has of the old.
Its items count from 1 again: a watch that runs on sends the new chat's
from its first.

**While roles can't be read** (the trust store is a later release's, or
needs a feature this release lacks, or holds an entry that may give a role
in the session that this release can't read: a device added in a way it
can't read, or a member's role there it can't read) the
chat waits (`Waits { why: Roles }`), every change asked of it is refused
`Waits { why: Roles }`, and the daemon asks nobody out: it doesn't know
who has a role, to have or to have lost.

**Held and kept.** What is held is kept on the session's machine
(`state/chat-relay/`, architecture.md, Persistence), each change written
before it is answered or passed on, so a restart or a crash loses nothing
it said it took. A change is made on a copy of the chat and is in memory
only once written: done means done for the rest of the daemon's boot,
and a change its disk didn't write didn't happen, refused `NotKept`
(any change: an open, a post, key packages given or taken, a report,
`ChatTaken`). The machine then tells the chat's watches `ChatAgain(Kept)`
once a write of that session succeeds: at the next request or tending
that writes it, or at the relay's own try, a second after the refusal,
doubling to a minute while it fails, made through every operation a
write makes (for a session with no chat, a whole file written, synced,
renamed and removed). An item is held until every device it is for has taken
it, at most **30 days**; a chat holds at most 8 MiB or 10,000 items
(its oldest go first). **No session's post ends another's chat**: each chat
counts against the machine's 64 MiB only what it holds past its first 256
KiB, so a post that leaves its chat within that floor always fits, and the
machine holds at most 64 MiB and 256 KiB a chat. A message past the bound
lets go of its own chat's oldest items until it fits (each device that
hadn't taken one `Behind`), never another chat's, and is refused
`MachineFull { most }` only when the other chats alone hold more (`most`)
than the bound, which commits can make so: a commit is never refused for
room, so a full machine never stops a chat removing someone. A piece of
history lets nothing go: it is refused `MachineFull` when it doesn't fit.
Either refusal has the chat's watches told `ChatAgain(Room)` once there is
room. While the relay's request to remove a device waits for its commit, no
message is taken (`CommitFirst { epoch }`): the device asked out could open
it, so its client seals it again in the next epoch. A commit that adds,
removes and carries nothing is refused `EmptyCommit`, from any device.
Of a chat's 8 MiB
at most 2 MiB are what one device posted: past it that device's posts
are refused `HoldingTooMuch { most }` until the others have taken them
(or 30 days passed), so no one device fills a chat and puts the devices
that are away behind. A device whose item went untaken is `Behind`. When the session ends its
chat is deleted, with everything held, before its watches are told
(`SessionEnded`), before the session's members lose their roles there.
A member's connection closed because its key lost its last role (the
session ended, or an Owner took the role away) reads nothing more from
that moment, and each of its chat watches still says why it ended
(`SessionEnded`, `NoRole`) before the connection closes, for a moment at
most: so a member's client hears why its chat ended, never only its
connection ending, and nothing it sends after is acted on. The daemon
goes on listening until each such connection is closed saying why, its
last session's end included, though nobody may be left to let in
(#231): a close with nothing said would leave its client dialing again
where nothing listens. So every connection from another machine keeps
it listening from the moment it is let in by its key until it is
closed, one removed before its hello (refused there, saying why)
among them. Its last message says why on the stream itself
(`LetInNoMore`): nothing else of it follows, a
member's chat watches each saying `ChatEnded` first and an owner's
device's chat watches (it has a role in every session, which none of
them sees go) stopped before it, saying nothing. It is delivered as any
message is: the
daemon finishes the stream and closes the connection only once the other
end has acknowledged all of it (or closed it), never saying meanwhile
that it stopped reading (what the client writes is left unread, so a
write never fails and ends the connection early), sent again meanwhile
however much the network loses, for at most `network.idle_timeout` (as
long as the transport goes on sending what was lost to a peer it hears
nothing from); so its client knows however the network fares, the closing
packet only saying it again. Meanwhile it listens as it was at its relay
too, though nobody may be left who needs the relay (#245): the message
may be on its way through it. One whose last message never went out (its
`Welcome` never did, or it took nothing it was sent in time) is closed at
once: nothing is on its way to wait for. The session history records nothing of chat.
While a daemon hands over to the next, chat requests are refused in
words (`the daemon is restarting; try again in a moment`).

### Sessions, ids and grants

**Ids and names**. Every
session and terminal has an opaque id: 64 random bits, unique on its
machine, never changing, the same across restarts. Names are set once (a
session's from its folder, a terminal's its number or the name it started
with) and never change: there is no renaming. An address may name by id:
`#9e3779b97f4a7c15` (a terminal's id alone, or a session's in place of its
name: `#5f0e2a9c41d3b7e6/2`); names never start with `#`. A client that
must find the same terminal again (`yori attach` after a restart) asks by
its id.

**Grants** (D18). The transport hands the daemon a grant: Owner of this
machine (the local socket, or a paired device's key) or a role in some
sessions (a member's key). Every request is decided by it. A session the
grant gives no role in is refused exactly as one that doesn't exist (`no
session called "x"`, or by id `no terminal or session "#…"`), in every
request that names it, and never listed. `Status` and `Handover` need
Owner of the machine (`Status` lists every terminal), as do `Create` and
`ForkConversation` to start sessions. Messages never carry a role.

**Who a connection is** comes from the transport
too: this machine's own socket, or a device key the transport proved
(`Daemon::serve_admitted` takes both; `Daemon::serve` is the local
socket's). For a network connection the trust store decides
(`Daemon::admit`, before anything is served): a key in `devices` is Owner
of this machine, one in `members` has the roles its entries give, and any
other is refused (`this machine doesn't trust your key 4f2c…a91e`), as is
every key while networking is off (its own key can't be read, or the
trust store is a later release's, or needs a feature this release lacks). A
network connection's name is its trust
entry's, never `Hello`'s (a label only, on the local socket); members and
presences carry each member's fingerprint. A network Owner of the machine
may do everything the local socket may, but restart the daemon
(`Handover`), add trust (`TrustAdd`) and give the machine a new key
(`Key { new: true }`). A network connection says hello within 10 s or is
hung up on; what its key is given is read again at its hello, under the
lock every trust change takes, and it is registered for changes before
that lock goes, so a change made between the transport's admission and
the hello (the key removed: refused at hello; a session taken: not given)
is never missed. Its hangup is watched from then on: a removal while its
`Welcome` is still being written (a peer that doesn't read) ends it there,
and one that came before the read loop starts is never served.

- **Who started a terminal** is a key (or this machine's own socket), so
  an Editor ends, removes or keeps the terminals they started from any
  connection with that key, after a restart too: the sessions file keeps
  it (state format 9; terminals from earlier builds have none).
- **A grant changes live**: a change to the trust store is
  written down, then applied to every connection with that key before the
  change's request is answered. A session taken away has its channels
  closed as `Leave` closes them (each answered `Closed`), the connection
  is told `your access to pair was removed` (an `Error` notice), its
  subscription is told `SessionRemoved` and nothing more about it, and
  other members are told `MemberLeft`. A role lowered is taken by every
  terminal the member watches at once (a driver who may no longer drive
  stops, a `Presence` says so, and from version 20 `ControlMoved {
  Lowered { by, owner } }`: an Owner did it, named only if their device
  is in the session); a role
  that changes is told to that connection's own subscription as
  `Change::Role` (version 20), and to the machine's owners as
  `AccessChanged`. A key left with nothing (and a device
  that is a device no more) has every connection closed, its last message
  the reason (`LetInNoMore`); one removed as its `Welcome` is written is
  welcomed and then closed so, unless it takes no `Welcome` within 2 s of
  its removal (#231). One that doesn't take what it was sent within 2 s
  is closed without it, so nothing about what was taken reaches it after
  `Done`: a key let in still (a session taken, others kept) is told
  nothing of being let in no more, the chat watch of the session taken
  says so (`ChatEnded(NoRole)`) while those of the sessions it kept are
  closed (`Closed`), never ended, and its client dials again and
  is let in to what it kept (#231).
- **Member ids are random** 64-bit values (`Welcome`'s `client_id`), like
  session and terminal ids, so they count nothing.

`Snapshot`, events and `Joined` carry `SessionInfo` (Events and snapshots,
below); only sessions with terminals are listed. `Status`'s and its
limits' terminal names, and its lost and ended terminals, are addresses
(`pair/1`).

### Events and snapshots

Built. A client that wants to know what is
on a machine (the app's sidebar, `yori ls`, `yori kill` waiting for a
terminal to go) subscribes on channel 0 and is told every change from then
on, in order, instead of asking again and again.

- **`Subscribe { id, session?, after? }`** answers with a **snapshot**:
  `Snapshot { id, epoch, seq, sessions }`, the sessions the connection may
  see (all of them for an Owner of the machine, only those its grant gives
  a role in otherwise, D18; only `session` if it names one, refused as one
  that doesn't exist if it may not see it), as they are at `seq`. Then an
  **`Event { seq, change }`** for every change after it, in order, each
  with no id. A second `Subscribe` replaces the first: the old one sends
  nothing more after the new one's answer. A subscription lasts until the
  connection closes.
- **The listing** is `SessionInfo { id, name, members, terminals, structure, role?, shared }` per
  session that has terminals, in the order sessions started, with
  `members: [MemberInfo { id, name, fingerprint?, role, watching: [terminal
  id], driving: [terminal id], you, counted_as?, this_connection }]` (by
  member id, which is random: a client orders them as it shows them;
  `you`, version 20, marks the subscriber's own person, D26, as the daemon
  decides it; `counted_as` and `this_connection`, A checked end, above), `role` (version 20) the role
  the subscriber's grant gives it in that session now, kept current by
  `Change::Role` (both filled for each subscriber, in snapshots,
  `SessionAdded`, `Member` and `Joined`, so two subscribers may be told one
  session differently), `shared` (version 26) whether it is shared
  (Structure, below), kept current by `Change::Shared`, and `terminals:
  [TerminalInfo]` in start order: `{ id, number, name?, command, folder?,
  title?, cols, rows, state, approximate, cap_hit, keep, program?,
  started_by?, agent?, parent?, conversation?, ports }`. `folder` is the one
  the program last reported (OSC 7), else the one its foreground process
  is in as the system says (`/proc/<pid>/cwd` on Linux, `proc_pidinfo`'s
  `PROC_PIDVNODEPATHINFO` on macOS; read by its holder with its
  foreground program, below, and told as `Folder`, holder revision 8), else
  the one it was started in, if the daemon knows it (a change to it is told
  as a title change is, at most once per `TITLE_EVERY`; a kept terminal
  comes back in it); `title` is the one it set (OSC 0 or 2); `state` is
  `Running`, `Exited { code?, ended_by? }` (`ended_by`: A checked end,
  above), `Unreachable`, `Lost` or `LostKept` (lost
  while kept: listed until it comes back as a shell at the next start, or is
  removed or no longer kept); `approximate` says the screen was rebuilt
  (`ScreenApproximate`); `cap_hit` that a process in it failed at its
  process cap; `keep` that it is kept (it comes back as a fresh shell if its
  program is gone without ending by itself); `program` is its **foreground
  program** (version 10): `Program { name, script? }`, the leader of the
  process group in its PTY's foreground, by name only (below), while its
  program runs, and none once it has ended or while it isn't known.
  `started_by` (version 23) is who started it: `Person { name, fingerprint?,
  you }`, by the name the starting connection was known by here then (kept
  in `sessions.state`; for a terminal of a build that didn't keep it, the
  trust store's name for the key, or this machine's user for its own
  socket), the key's fingerprint (none on the socket), and `you` for each
  subscriber whose person (D26) started it; none for a terminal of a build
  before M4, or one nothing says who started (its records lost with
  its sessions entry: sessions.md, Across restarts), which is never
  `you` for anyone. `parent` (version 25) is the terminal it is a helper of
  (Orchestration, below). `conversation` (version 37) is the agent's
  conversation its program runs, as it was started with one (`Create`'s or
  `Start`'s), while that program runs: none for any other terminal, and none
  once it has ended or was lost. The daemon keeps it with the terminal's
  record across a planned restart; a kept terminal that comes back as a
  shell comes back without it. A client tells from it, never by itself,
  whether a conversation runs on the machine. `ports` (0.1.7, major 1
  alone) are the TCP ports its processes listen on, to an Owner of the
  machine only, and empty to anyone else (A terminal's ports, above).
  `agent` (version 23) is its
  program's own status record, as `AgentStatus` has it and more, for
  everyone who may see the terminal, attached or not: `AgentInfo { state,
  needs?, app?, title?, msg?, progress?, turn, since, seen, asked_at?,
  moved_since_asked }` (`seen` from version 24: the highest turn the
  receiving connection's person has seen, theirs alone; Version 24, above;
  `asked_at` and `moved_since_asked` from version 25: the turns when it was
  last sent something, and whether its state has moved since; Orchestration,
  below); `title` (at most 120 characters) and `msg` (at most 300) as the
  report gave them, decoded, every control and format character dropped, cut
  on a character and ended with `…` when longer (`yori_proto::agent_text`);
  `progress` 0 to 100; `since` how many seconds its state has held, by this
  machine's clock as the listing is sent (as `InviteInfo::expires_in`): the
  log keeps when it began, and each snapshot and event is told how long at
  sending, so a client counts on from when it was told. None while the
  program has no own record: it never reported, cleared it, ended, or
  the program that wrote it left the foreground for good (agents.md,
  Status reporting). It changes the listing as a title does, at most
  once per `TITLE_EVERY` (`AGENT_LIST_EVERY`), the latest always going, a
  timer running only while a change waits, so a program flipping states
  in a loop costs every subscriber at most ten events a second per
  terminal. Its words changing (a new `title`, `msg` or `progress` with
  the same state) change only the listing, never `AgentStatus`. A
  subscriber of 21 or 22 is sent such a `Terminal` change too, in its
  shape the same as the last it was sent: at most that same ten a second
  per terminal, until versions are reset (M9). A member's `watching` and
  `driving` are the ids of the session's terminals they have attached and
  those they drive, in start order (each one they drive they also watch;
  one member may drive several), so a client can show who is looking at
  what: control is per terminal (Members and control,
  below), and the listing reads it from each terminal's own watchers and
  driver in one place (`events::member_info`).
- **A change** says how one thing is now, whole, and a client replaces
  what it had (`Change::apply`; applying one twice changes nothing more):
  `SessionAdded(SessionInfo)` (its first terminal started, or the
  connection was let see it: a grant that grows sends a session whole, as
  it is, with the first change in it after that; it goes after the
  sessions the client has, so a client's order can differ from a fresh
  snapshot's for a session listed again or granted later), `SessionRemoved {
  session }` (its last terminal left), `Member { session, member }` (joined,
  its role changed, or what it watches or drives changed: it attached or
  closed a terminal, took control, was handed it or handed it on or
  back, or stopped driving because its role no longer lets it), `MemberLeft {
  session, member }` (it left with `Leave`, or hung up; members of a
  session that is removed go with its `SessionRemoved`),
  `Terminal { session, terminal }` (started, or one of its fields changed;
  terminals are listed by number), `TerminalRemoved { session, terminal,
  by? }` (removed with `Remove`, `by` naming who removed it, A checked end,
  above; the oldest of more than 32 exited terminals in its session, or
  lost, `by` none; a session that goes with it is told `SessionRemoved`
  after it), `Structure { session, structure }` (its tabs
  and splits now, whole: an edit was applied, or a pane went with its
  terminal; after the terminal changes of the same moment, so a pane never
  names a terminal not listed yet), `Pins(Pins)` (the machine's pins
  now, whole: only to a subscription its snapshot sent them to) and
  `Machines` (version 14): the machines this home dials
  changed, as `Machines` would answer them (one added, removed, renamed,
  its addresses or its SSH address changed, or what it said when it
  refused this home kept or cleared, by any connection's request:
  `MachineAdd`, `MachineRemove`, `MachineName`, `MachineReached`,
  `MachineSsh`, a pairing, a join), with nothing of
  them in it. A client that shows them asks `Machines` again, and does
  after every fresh snapshot too, which says nothing of them. It goes to
  every subscription whose grant may ask `Machines` (an Owner of the
  machine; a subscription of one session too), never to a member's, and
  only when what `Machines` answers changed (a store written with the
  same machines sends none; nor does one in which only when a machine
  was last reached moved, `seen_ago`, version 28). It takes a `seq` and is kept for resuming
  like any other change. `TerminalPorts { session, terminal, ports }`
  (0.1.7, `"ports"`, major 1 alone): a listed terminal's ports changed,
  whole; only to a subscription of an Owner of the machine whose hello
  listed `"ports"`, taking a `seq` like `Machines` (A terminal's ports,
  above). That who has access to this machine changed
  is no change and takes no `seq` (version 20, `"access-news"`):
  `AccessChanged`, sent on channel 0 by the subscription's sender, as
  `Trust` and `Invites` would answer it (a device or member added, removed
  or renamed, a member's role changed; an invite made, taken away, used or
  expired, or a failed join counted), by any connection or by time, with
  nothing of it in it, several changes before it is sent told once. A client
  that shows them asks `Trust` and `Invites` again, and does after every
  `Snapshot` and `Resumed` too, since it isn't kept for resuming and one may
  have been missed while it wasn't connected. It goes only to subscriptions
  of an Owner of the machine that said hello in 20 or later, and only when
  what those answer changed (when a device was last seen doesn't count);
  taking no `seq`, it leaves no gap for any subscriber not sent it (an owner
  of 19, a member). `Role { session, role }` (version
  20): the role this subscriber's grant gives it in
  `session` is `role` now (its listing's `role`). Only to the one
  subscriber whose grant changed there, of 20 or later, after what it
  was owed before, and never kept for resuming: it is one subscriber's
  own. A session history's new entry is no change and takes no `seq`
  (version 22: `HistoryAdded`, Session history, below). No change is sent to a subscriber whose version can't read it. A terminal whose program ends says `Exited` in
  its state and stays listed (nobody drives it from then on) until it is
  removed; a lost one says `Lost`, then leaves. Its watchers' `Exited` (or `Lost`) comes after its
  listing changed: on a connection that subscribed, a
  terminal's channel holds `Exited` until the connection's events have
  been sent as far as the one saying it ended, so it never overtakes it on
  the wire, however far behind the events are. Terminal bytes are never
  events. The daemon may send a terminal's small output (4 KiB or less)
  ahead of the bulk other channels have waiting (large output, history,
  redraws, files, what an exec prints), so an echo isn't held up, and
  channels with bulk waiting take turns. Each channel's own messages stay
  in order, and every other message keeps its place among all of them, but
  for the answer to a request the daemon doesn't know, which may come
  sooner.
- **`seq`** grows by one with each change on the daemon, for its whole
  life and across planned restarts: the daemon that hands over saves its
  epoch and `seq` in `state/restart.state`, and the next carries on from
  one past it. Once it has taken that seq (S) the handing-over daemon's
  log is sealed: until it exits, a change there gets no seq, is kept
  nowhere and reaches no subscriber (it would be one the next daemon
  numbers again). The listing itself does change meanwhile, so a
  `Subscribe` or `Join` during the seal is answered with a listing that
  already has those changes, labelled S; a resume then is answered
  `Missed` and that snapshot. That is harmless: no client resumes from S
  against the next daemon (it starts at S + 1 and refuses seqs before
  it), and a terminal that ended during the seal holds its watchers'
  `Exited` until the seal ends or the connection closes. If the handover
  fails, each change since the seal takes its seq but none is sent:
  every subscriber is sent `Missed` and a fresh snapshot, and nobody
  resumes from before. If it fails while saving (`restart.state` could be
  in place even so, say when the folder's sync fails after the rename),
  that snapshot is of a new epoch, so a daemon that later starts from the
  file never numbers the same seqs again in one epoch. That is an Owner of
  the machine's numbering. **A connection granted some sessions is told a
  numbering of its own**: its snapshot is at 0 (or where
  its subscription had got to, after `Missed`), and each event it is told
  is one more, with no gaps for the changes it isn't told, so it can't
  count what happens in sessions it can't see. It never resumes (below),
  so nothing else needs the daemon's seq.
- **Titles and folders** change a terminal's listing at most once per 100
  ms (`TITLE_EVERY`): a program that sets its title in a loop sends one
  event per terminal per 100 ms, and the latest is always told.
- **Foreground programs** (the holder's `Program`, below)
  are read by the terminal's holder when output comes, at most once a
  second per terminal (`PROGRAM_EVERY`), and once more a second after the
  last read output asked for, so a program that starts or ends without
  printing just after its last output is still seen; never on a timer
  while a terminal is quiet, so a change more than that after the last
  output (a quiet script that starts another program) is seen only at the
  next output. A terminal's listing changes, and an event is sent, only
  when what it runs changes. `name` is the file name the leader was
  started as. On macOS, whose command name is the file a link led to (a
  `claude` linked to `versions/2.1.319` is `2.1.319`; `/bin/sh` runs as
  `bash`), it is the file name of `argv[0]`'s first word, without a login
  shell's `-` (macOS's framework Python,
  which runs itself again as `Python`, is `python` and the version in its
  path, `python3.14`), unless `argv[0]` can't be read; otherwise, and
  always on Linux, it is the kernel's command name (from the path it was executed
  by: `vim`, not the `vim.basic` a link resolves to) up to its first space
  (a program may set it to a title with its arguments, as npm does); when
  the kernel cut it at 15 bytes, made whole but never past the
  executable's own file name (`argv[0]` is the program's to set): from
  `argv[0]` (its first word, then that word's file name) when that starts
  with it and the executable's name starts with that, else from the
  executable's name when it starts with it, else left cut. `script`, only when its executable is `node`,
  `python3`, `bun`, `deno` or `ruby` (a versioned one too: `python3.12`;
  and macOS's framework `Python.app/Contents/MacOS/Python`), is the file
  name of the script it runs: the first argument that isn't an option, a
  known option's value (`--env-file .env`, `-r`, `--require`, `-C`,
  `--title`, `-W`, `-I`, `--cwd`, `--cert`…; a value after `=` or joined to
  a short option is part of it), or `run` for `bun` and `deno`, and that
  names a file from the process's folder. The scan fails safe: after any
  other long option without `=`, unless it is one of a few known flags
  without a value (`--no-warnings`, `--inspect`, `--watch`, `--hot`,
  deno's `--allow-*`…), there is no script (its value may be next). There is none after code or a module,
  separate, joined, clustered or after `=` (`-c`, `-cCODE`, `-Ic`, `-e`,
  `-ne`, `--eval`, `--eval=…`, `-p`, `--print`, `-m`, `-mMOD`), nor after
  `-`. Nothing else of a command line is ever read into the listing or
  sent: arguments can hold secrets. The reads that may wait on a file
  system the program names (its command line, its script's stat) run on a
  thread of their own, 200 ms each at most; while one is overdue no such
  read is made, so a hung mount stalls no other read, and a process the
  last read saw unchanged (its start time, command name and executable)
  keeps the script and name it had then (a new one has no script until
  reads work again). A leader that
  executes something else while it is read is read again later, so two
  programs' names are never paired. Both names are at most 255 bytes
  (`MAX_PROGRAM_NAME`), with control characters and every format
  character (Unicode's category Cf: bidirectional overrides, isolates and
  marks, tag characters, zero-width ones) as `?` (`program_text`), made so
  by the holder and again by the daemon. Only a
  leader in the terminal's own session (its program leads one) is read; a
  group whose leader has exited (the rest of a pipeline running on) keeps
  what it was, and is listed with none if that is how it was first seen.
  Like everything in the listing, it reaches only connections that may
  see the terminal's session (D18).
- **Resuming.** The daemon keeps its last 1024 events (`KEPT_EVENTS`). A
  client that connects again sends `Subscribe { after: Resume { epoch,
  seq } }`, the epoch and the seq of the last event it applied: if every
  event since is kept, it is answered `Resumed { id, seq }` (where the
  daemon is now) and sent them, then live ones. Otherwise (they are gone, it
  names another epoch, or a seq this daemon never had, or one from before
  this daemon started, which a planned restart makes of every seq before
  it) it is sent **`Missed`**, then a fresh `Snapshot` with the request's
  id. Only an Owner of the machine resumes: a connection granted some
  sessions is always sent `Missed` and a snapshot, since its grant may
  have given it a session since that it was never sent.
- **Epochs.** Each daemon that didn't carry on from a planned restart
  (one that started after a crash, or with no saved state) picks a random
  epoch, carried in every snapshot. A client that sees another epoch than
  the one it had takes the snapshot in place of everything it had, and
  never mixes the two. A subscription of one session (`session` given) is
  told an epoch of its own, derived from the daemon's and that session's
  id (`events::epoch_for`): its seqs say nothing of the other sessions,
  so on any connection they resume only a subscription of that same
  session, and a resume of another kind is answered `Missed` and a
  snapshot.
- **Channel 0 isn't credited**. At most 1024 events wait for one
  subscriber: one whose queue overflows (its client stopped reading) has
  them dropped and is sent `Missed`, then a fresh `Snapshot` (no id) of
  how things are when it reads again, never a backlog. Answers to
  requests aren't dropped: there is one per request the client sent.

### Structure

Built (D23; `yori_proto::structure`,
`yori_daemon::structure`; sessions.md, Structure). Capability
`"structure"`.

**Only a shared session has a structure** (version
26, capability `"shared"`). A session is **shared** while a person other
than this machine's owners has a role in it: a member's key the trust
store gives one (a key that is also one of this machine's devices is its
owners', and doesn't count), or a key a transport in this process gave a
grant of it (the scenario harness's people, tests). An invite made and
not used yet gives nobody a role, so it shares nothing; a member who
disconnects keeps their role, so it stays shared; one who leaves for good
(`LeaveForGood`) or is removed (`Untrust`) takes
theirs away. The daemon decides it again whenever the trust store changes
and as such a connection comes, and says it in the listing
(`SessionInfo::shared`, `Change::Shared`). A **solo** session's tabs and
splits are each device's own, kept by its app (`layout.json`) and never
sent: its structure has no tabs, and every `Arrange` to it is refused
(`api isn't shared: its tabs are each device's own`). On **becoming
shared** its structure has no tabs, and only an Owner's `Begin` gives it
its first: the first of the owner's devices the daemon hears from sends
its own layout, a second's `Begin` is
refused as ever (`api has its tabs already: it keeps those`), and any
other edit, or a `Begin` from an Editor, waits for that (`api's tabs come
from its owner's device first`); until then members show its terminals
side by side. On **going solo** the daemon drops its structure:
`Change::Shared` comes first, then a `Change::Structure` with no tabs,
so a device keeps the structure it had as its own, and the
structure file no longer has it. When this build first starts, the tabs
the structure file kept for solo sessions are dropped, nothing copied, and
the file is written again without them. Version 27 adds an Owner's request
moving a terminal of a shared session to a new private session (The
private move, below).

- **A session's structure** is in its `SessionInfo`: `structure:
  Structure { tabs: [Tab { id, parts }], read_only?, kept_unseen }`, its
  tabs in order; no tabs for a session no app has opened. `kept_unseen`
  counts the tabs the daemon keeps without showing them (a later
  release's, written back as they were), so a client says so; major 1
  alone says it, legacy having no place for it. A tab's layout travels **flat,
  in preorder**: `parts` is `[Part]`, each `Pane { id, terminal }` (a
  terminal of the session, by id; each terminal in one pane at most) or
  `Split { id, axis, ratio }` (`axis` `Right`: the second part right of
  the first, `Down`: below it; `ratio`: the first part's share in
  ten-thousandths, 1 to 9999), a split followed by its first part, then
  its second. So decoding never recurses, whatever a peer sends;
  `structure::tree` builds the tree, refusing more than 8 splits deep
  before going deeper, and `Node::parts` flattens it. `read_only` says why
  the structure can't be changed now, if it can't (the machine's
  structure file is a later release's, or needs a feature this release lacks;
  it names no path, since members are
  sent it too): every `Arrange` is then refused with
  `the layout can't be changed: <why>`. A session whose own entry in the
  file is a later release's, kept as it is, says so the same way (`api's
  tabs are a later release's: they are kept as they are`), every edit of it
  refused in those words, and counts one tab kept unseen at least.
- **A machine's pins** are `Pins { pinned: [Pinned], read_only?,
  kept_unseen }`, each `Pin(Pin { id, path })` or `Group { id, name, pins
  }` (two pins or more), in order; `path` absolute, as resolved.
  `kept_unseen` counts the pinned items the daemon keeps without showing
  them, as a person would see each: an item at the top (a group with its
  pins is one), or a pin in no item shown there; major 1 alone says it. They are in the `Snapshot` of an
  Owner of the machine subscribed to every session (`pins: Some`), never
  in a member's or in one of a single session, and each change is a
  `Pins` event to those.
- **Ids** of tabs, panes, splits, pins and groups are chosen by the
  client that makes them, 64 random bits, never 0
  (`structure::fresh_id`), so a client draws its edit at once and knows
  it again in the daemon's change. Every id is unique in its document (a
  session's tabs, panes and splits; a machine's pins and groups); one
  already used is refused (`the id #… is taken: choose another`).
- **`Arrange`'s edits**, each naming ids, never positions:
  `Begin { tabs }` (a session with no tabs gets these: its first, its
  terminals side by side, or a device's earlier layout; refused if it has
  any: `api has its tabs already: it keeps those`), `AddTab { tab, pane,
  terminal, before? }`, `CloseTab { tab }`, `MoveTab { tab, before? }`
  (`None`: to the end), `Split { pane, axis, split, new, terminal }` (the
  pane's place becomes the split, half each, of it and the new pane, right
  of it or below it), `ClosePane { pane }` (its sibling takes the split's
  place; a tab with no pane left closes), `SetRatio { split, ratio }` and
  `Show { pane, terminal }`. Closing a pane or a tab ends no terminal.
- **`EditPins`' edits**: `Pin { pin, path, before? }` (absolute, or under
  the daemon's home; the daemon resolves it, symlinks followed, and
  refuses what isn't a folder, or one pinned already), `Unpin { item }` (a
  pin, or a group with its pins), `Group { pin, onto, group }` (dragging a
  pin onto a lone pin makes group `group`, called `Group`, of the two in
  `onto`'s place; onto a group or one of its pins, it joins that group),
  `Ungroup { pin, before? }`, `Rename { group, name }` (at most 64
  characters, no control characters) and `Move { item, before? }` (within
  the top, or within its own group). A group left with one pin is undone.
- **Ordered by the daemon.** Edits are applied one at a time as they
  reach it, under the sessions' lock and the grant. One that names
  something gone is refused with what took it (the last 256 ids each
  document lost): `that pane was closed on desktop` (where: the device's
  trust name for a network connection, this machine's name for its own
  socket), `that split was undone when a pane in it was closed on
  desktop`, `that tab was closed with its last pane: its terminal api/3
  was removed`, `that pin was unpinned on desktop`; one never there is
  `there is no pane #… in api`. Every result is checked whole before it
  is kept: at most 64 tabs, 16 panes in a tab, 8 splits deep and 64 KiB
  encoded a session; 256 pins, 64 groups, paths of `MAX_PATH` and 256 KiB
  a machine; one past a bound is refused saying which (`a session has at
  most 64 tabs`). A refused edit changes nothing and is told only to its
  asker (`Error` with its id).
- **Events are bounded by weight too.** A structure is up to 64 KiB, so
  besides `KEPT_EVENTS` a subscriber's waiting events are bounded at about
  4 MiB and the kept ones at about 8 MiB (each change weighed by its tabs
  and panes, or its paths): past either, as past the count (`Missed` and a
  fresh snapshot; a resume from before what is kept is `Missed`).

### A daemon older than 0.1.1

`yori restart` (and `yori restart --check`, which `just install` runs
first) and `yori holders` move only a daemon of 0.1.1 or later. A daemon
older than 0.1.1 refuses this build's hello, naming the older version it
speaks, and is asked nothing more: these commands exit with code 3
(`TOO_OLD_TO_HAND_OVER`) and say to stop it, after which the next yori
command starts this build, and `scripts/install.sh` installs anyway.
Every other command (`ls`, `new`, `attach`, `kill`) says the same, without
the exit code: `the running daemon is older than 0.1.1 and can't hand its
terminals over to this build: stop it (its terminals end with it), and
the next yori command starts this one`.

## Holder protocol (built in M2)

Between a daemon and each of its holders (architecture.md, Holders), over
the holder's private socket `YORI_HOME/holders/<pid>.sock`. It relays bytes
and nothing else: program output out, input and sizes in. Holders have no
screens, members or roles; anyone who can open the socket is this
machine's user, and only the daemon does.

Each holder speaks one protocol major. A holder this build starts speaks
major 1 alone; one of 0.1.1 or older speaks legacy (major 0), which a
daemon of this build still adopts and drives, at that holder's revision.

**Which major a holder speaks** is known before a word is said to it,
never found by trying. Before it listens, a holder of this build writes
`holders/<pid>.major` beside its socket (0600): the major in decimal
digits and a line's end (`1`, then a newline). The socket keeps its name
in every major, since 0.1.1's tools read it as a pid. Each terminal's
record (`state/terminals.state`) keeps its holder's major too, set from
the link the daemon spoke to it on. To reach a holder, a daemon takes the
major from its `.major` file, which whoever listens on the socket now
wrote (a record may be of an older holder whose pid it took); else from
the records of its terminals, the highest if they disagree, which the
daemon logs; with neither, the holder is legacy's (a holder of 0.1.1 or
older writes no such file). A `.major` file that can't be read or holds
no number, or a major this daemon doesn't speak (`it speaks protocol major
7; this daemon speaks protocol majors 0 to 1`), leaves the
holder reported and running, as one of another generation is. A dead
holder's `.major` file goes with its socket, unless it is newer than the
socket (a holder that took the dead one's pid wrote it, and listens
next); a daemon that starts removes every `.major` file with no socket
beside it.

**Settling major 1.** The daemon writes the preamble, as a client does on
the daemon's socket (above): `YORI`, then the lowest and highest holder
major after legacy it speaks (`yori_proto::holder::SPOKEN`: 1 to 1, the
majors this build's holders speak). The holder answers `YORI` and the major chosen,
after which its frames begin; or a refusal in words (`the holder speaks
protocol major 1 and the daemon protocol majors 2 to 3: update the
holder`), and closes. A daemon of 0.1.1 that says its legacy hello where
the preamble goes is told nothing: the holder hangs up and logs it.

**Framing**: frames as above (no channels, no greeting), with a 1 MiB
frame limit, each one Protocol Buffers message, an envelope
(`yori.holder.m1` in `crates/proto/proto`): `ToHolder { oneof message }`
from the daemon and `FromHolder { oneof message }` from the holder. Bytes
from either side are untrusted: an oversized frame, or one that isn't an
envelope, ends that connection (never the holder, its programs, or the
daemon); so does a message its sender would make past the limit, which
the sender logs rather than send. A message whose case the reader doesn't
know (the `oneof` arrives unset: a later release's) is passed over, and
the connection carries on; one with a size past 65535, limits without
a cap the reader knows, or a path, an argument or an environment
variable that isn't UTF-8 (a terminal's cgroup directory is taken as its
bytes, whatever they are), is refused alone where it is read (logged)
and the connection carries on. A size the reader can hold but over 1000×500
(`yori_vt::MAX_COLS`, `MAX_ROWS`) is the holder's to refuse: a `Spawn`
answered `SpawnFailed`, a `Resize` ignored.

**Hello.** Each side's first frame is a `HolderHello { release, build,
pid, instance, capabilities }`, in its envelope's `hello` case (a second
one ends the connection). `release` is the release alone (`0.1.2`),
without the commit a build's version carries, as major 1 says a build to
clients. `instance` is a random number each holder picks
when it starts (0 from a daemon): saved screens are matched by it and the
terminal id, because every holder numbers its terminals from 1.
`capabilities` names what a later release of major 1 adds, at most 256 of
at most 64 bytes each; this release adds none, so each side sends none,
and a side sends a later addition only to a peer that named it. `Status`
says a holder of major 1 in legacy's terms (generation 1, revision 9),
which is everything a holder of revision 9 does.

**One daemon at a time.** A holder serves one daemon connection. If
another connection says hello meanwhile, the holder waits up to 2 s for
the first to end (its daemon may be going away: crashed, or handing
over), then answers its hello with `Busy` and hangs up. No connection can
take a holder from the daemon using it.

After the hello the holder sends `Terminals { terminals: [Held], more }`:
every terminal it has, with its id, name, command (at most 1024 bytes,
`MAX_COMMAND`: a longer one is kept cut at a character's edge), pid,
size, the offsets of the oldest and newest output it keeps (`start`,
`end`), its exit status if the program has ended, the folder its program started in (`started_in`, as
`Started` said it), so a daemon that adopts a terminal whose start it
never heard (a planned restart overtook it; sessions.md, Across
restarts) knows it too, and the token its program was started with
(`token`: the `YORI_TERMINAL_TOKEN` of `Spawn`'s environment, when it
gave one of the form a daemon makes), so a daemon whose record of the
terminal is lost or carries another token takes the holder's word
(sessions.md, Across restarts). A holder of legacy says no token. Then
`Limits`.

The list comes in as many `Terminals` pieces as keep each frame within
the 1 MiB limit, in order, `more` set on each but the last; a list that
fits in one frame (an empty one too) is one piece. The daemon gathers the
pieces before it acts on any terminal, at most 16 MiB of frames
(`MAX_LIST`, some 3000 terminals at the most each may say): past that it
refuses the holder as one it can't speak to, logs it, and reports it in
`Status`, left running. One wait bounds the whole greeting, from the
daemon's preamble to the list's last piece: 5 s, past which the holder
isn't answering. A holder that hangs up between
pieces is treated as one that hangs up between legacy's `Terminals` and
`StartedFolders`: none of the list is adopted, and it is reached again.
Something other than a piece after a piece that said `more` ends the
connection.

| Daemon → holder | Effect |
|---|---|
| `Spawn { id, name, command, argv?, cwd?, env, cols, rows }` | Start a program in a new PTY, in `cwd` if it is a folder, else in the holder's home (its `HOME`), else in `/`. Reply `Started` (below) or `SpawnFailed { id, reason }`. `env` carries the terminal's `YORI_TERMINAL_TOKEN` (32 hex digits): the holder takes it from there and, once the program has exited, ends every process carrying it (sessions.md, ending a terminal). A `Spawn` without a valid token is swept by its program's session alone (and its cgroup, if it has one). |
| `Input { id, bytes }` | Bytes for the program (or an exec's stdin), at most 64 KiB (`MAX_INPUT`): the daemon splits a bigger input into several, in order, so none comes near the 1 MiB frame limit. |
| `Resize { id, cols, rows }` | Resize the PTY. |
| `Kill { id }` | End the program: hangup; 1 s later, if it still runs, SIGTERM to its process group; 1 s later, SIGKILL. Then, as after any exit, what it started. |
| `Watch { id, from }` | Send output from byte offset `from` (or the oldest kept, if later), then live, then `Exited`. |
| `Forget { id }` | The daemon knows the program ended: drop it. A holder left with no terminals exits. |
| `Retire` | This holder's daemon version is no longer current: exit now if empty. |
| `Nudge { id }` | Resize the PTY one row smaller and, 100 ms later, back to its size then (the last `Resize`), by itself: the program draws itself again, and it is finished even if the daemon goes away meanwhile. Ignored for one row. |
| `Release { id }` | This daemon won't watch the terminal (it can't show it): stop holding it back for this connection (below), so its program runs on at once. A `Watch` already sent is unaffected. |
| `Exec { id, argv, cwd?, env, stdin }` | Run a command without a terminal through the login shell its environment names (`$SHELL -l -c 'exec "$@"'`), in `cwd`, its stdin a pipe (with `stdin`) or nothing, in a session of its own, capped as a terminal is (`exec-<id>-…` cgroup or `RLIMIT_NPROC`). `id` comes from the terminals' numbers. Reply `Started` or `SpawnFailed`. Its input comes as `Input`, ended by `EndInput`; `Kill` ends it. It belongs to this connection: when the connection ends, the holder ends it. |
| `EndInput { id }` | Close an exec's stdin. |

| Holder → daemon | Meaning |
|---|---|
| `Terminals { terminals: [Held], more }` | After hello: a piece of the terminal list, more pieces following while `more` is set (above). |
| `Busy` | After hello instead of `Terminals`: another daemon is connected. Then it hangs up. |
| `Started { started, folder? }`, `SpawnFailed { id, reason }` | The answer to `Spawn` or `Exec`. `started` is `{ id, pid, started?, cgroup? }`: when the program started (it leads a session whose id is its pid; a later leader of that number is someone else) and its own cgroup's directory, if it has one; the daemon keeps both in `state/terminals.state`, so if the holder dies it can kill that cgroup and end what is left in that session. `folder`, for a terminal: the folder the holder started it in (the `cwd` asked for if it is a folder, else the holder's home, else `/`), a full path of at most 4096 bytes (`MAX_FOLDER`) in UTF-8 (none: it isn't, or an exec). Said with the start, so the daemon knows it before it lists the terminal or records what the start said, and before anything of its program can say it ended. The daemon records it on the session history's `TerminalStarted` for a terminal started with an agent's conversation (Session history, above), checked as `Folder`'s is. |
| `Output { id, at, bytes }` | Output from offset `at` (at most 64 KiB). `at` later than asked means bytes were no longer kept: the daemon marks the screen approximate. |
| `Exited { id, code? }` | The program ended, so did everything in its cgroup and every process carrying its token, and all its output was sent. |
| `Limits(Limits)` | After `Terminals`, after every start, and whenever a terminal hits its process cap, each replacing the last. `Limits { cap, terminals }`: the `ProcessCap` new terminals get (above), and per terminal `{ id, cap, hit }`. |
| `ExecOutput { id, stderr, bytes }` | An exec's output (at most 64 KiB), at most 1 MiB of each stream in all; the rest is read and dropped. |
| `ExecEnded { id, code?, signal?, stdout_cut, stderr_cut }` | The exec ended, and so did everything in its cgroup, carrying its token or still in its session; all its output was sent first. A holder whose daemon connection has ended, and that has nothing left to run, exits (and one left with nothing while a daemon is connected exits on its `Retire`, which a daemon sends once nothing runs there). |
| `Wrote { id, bytes }` | `bytes` more of terminal `id`'s input have been written to its PTY, counted from that daemon's `Watch` of it (each write of an `Input`, as it is written). The daemon counts what it sent each terminal from its `Watch` on, less what the holder says it wrote, and bounds that (`MAX_WAITING_INPUT`, 16 MiB, `Input` above); the holder's own queue of a terminal's input, which a program that doesn't read lets grow, is bounded by it. Input the daemon sent before its `Watch` and written after it is told too, so the count can only come out short, never long. |
| `Program { id, program? }` | For a terminal the daemon watches: terminal `id`'s foreground program is now `program` (`Program { name, script? }`, Events and snapshots above; none: it can't be told). Sent once as the watch starts, whatever it is then (none too, so a daemon watching again after the terminal was unreachable never keeps an old one), then whenever it changes, in order with the terminal's output. The holder reads it on a thread of its own (never the PTY's), with a second for the reads that may wait on a file system, at most once a second per terminal, only after output (or the program's start). |
| `Folder { id, folder? }` | For a terminal the daemon watches: terminal `id`'s foreground process is now in `folder`, a full path of at most 4096 bytes (`MAX_FOLDER`) in UTF-8 (none: it can't be told). Read with the foreground program (`Program`), from the leader of the group in the PTY's foreground and only if it is in the terminal's own session, on the thread for reads that may wait (200 ms at most); one that can't be read leaves the last one. Sent as `Program` is: once as the watch starts, then whenever it changes, after the `Program` read with it. The daemon takes only a full path within the bound, and lists it as the terminal's folder while the program has reported none (OSC 7). |
| `InputMode { id, mode }` | For a terminal the daemon watches: terminal `id`'s PTY line discipline (`Raw`, `LineEcho`, or `NoEcho`), read via `tcgetattr` on the PTY master (`ICANON && ECHO` → `LineEcho`, `ICANON && !ECHO` → `NoEcho`, `!ICANON` → `Raw`). Probed as the watch starts and before each output or input-wrote report, sent whenever it changes. |

**Legacy: holders of 0.1.1 and older.** A holder with no record and no
`.major` file is spoken to as 0.1.1 spoke to it, in `yori_proto::legacy`'s
frozen types: postcard frames (1 MiB), and each side's first frame its
`Hello { generation, revision, version, build, pid, instance }`, the
daemon saying generation 1, revision 9, and its whole version, the
release and the commit. A holder of another generation
answers with its own hello and hangs up; the daemon reports it ("left
running: it speaks holder protocol generation 2…") and never signals it.
Within generation 1 the daemon speaks the lower of the two revisions
(`Status` shows it), and sends a holder only what its revision knows:
revision 2 added `Nudge` (a revision 1 holder is sent two `Resize`s
instead), 3 `Limits` and `Started` (with when the program started and its
cgroup; before, `Spawned { id, pid }`), 4 `Release` (an older holder holds
a terminal the daemon won't watch until its own cap, 5 s, runs out), 5
execs, 6 `Wrote` (an older holder's input isn't bounded), 7 `Program`, 8
`Folder`, and 9 `StartedIn { started, folder? }` answering a `Spawn` and
`StartedFolders([StartedFolder { id, folder? }])` right after
`Terminals`. The daemon reads each as the one message of major 1 it
means: `StartedIn` as `Started` with its folder, `StartedFolders` merged
into the terminal list. A daemon starts terminals only in a holder of
its own build, so a legacy holder is never asked to start one; it only
runs on until its terminals end.

Output is numbered by byte offset from the program's first byte, and each
holder keeps the last 1 MiB per terminal. The daemon applies each byte
once: it skips any it already applied, so replays and live output can
overlap safely. **Flow control:** while a daemon watches a terminal, the
program can't get more than 1 MiB ahead of what the holder has sent it;
past that the holder stops reading the PTY, so the program waits, as it
would for a slow terminal, and a live daemon never misses output. A
terminal is watched from offset 0 for the connection whose `Spawn` started
it until that connection sends its `Watch` (or ends), so not even its
first output is lost; and when a daemon connects, every terminal the
holder has is held back from the oldest byte it keeps until that
daemon's `Watch` for it, its `Release` (a terminal it can't show), or the
connection's end, and at most 30 s (`adopt_hold`), a safety net for a
daemon that hangs. With no
daemon connected (it is restarting, or crashed) the program runs freely
and the holder keeps the newest 1 MiB; a daemon that then asks for older
bytes gets a later `at`, sees the gap and marks the screen approximate.
If a daemon's connection to a holder ends without the daemon letting go,
or a holder doesn't answer a starting daemon, the daemon keeps trying it
with a growing wait (100 ms doubling to 5 s): when it answers, its
terminals carry on (from the output each had applied; a size the
driver gave meanwhile, then input typed meanwhile, held by the daemon,
are sent after each one's `Watch`, before any later input: `Input`
above); while it listens
but doesn't answer, they are unreachable; only if nothing listens did the
holder die, and they are lost (sessions.md, Lifetime and recovery).

What members are told of an unreachable terminal: version 4, above.

### This machine's key and who may connect

Built (`crates/net`). Each
Yori home has an Ed25519 **device key**, made by the daemon on its first
start (`device.key`, PKCS#8 PEM, 0600; architecture.md, Persistence), and
a **trust store** (`trust.json`) of the devices and members that may
connect to it, which only the daemon writes. A key is shown as its
**fingerprint**: the first 8 bytes of SHA-256 over the label `yori device
key fingerprint` and a NUL, then the 32-byte key, as 16 hex digits in four
groups (`4f2c 91d0 77ab a91e`), or first and last four (`4f2c…a91e`); and,
to paste, as 52 characters of lower-case base32 (`yori key`). A
fingerprint is a label people compare and type, never what authenticates
anyone. A network connection whose key stops being trusted while it is
open (`Untrust`, or a member left with no role) is closed saying why at
the transport too (the QUIC close's refusal: `this machine doesn't trust
your key …`), and the daemon goes on listening until each such close is
sent, even when nobody is left to let in; so the other end's client knows
at once, and dials no more. `who` in `Untrust` and `TrustName` is a name, the key itself, or a
unique prefix of at least 8 hex digits of a fingerprint (spaces allowed);
an ambiguous one is refused, listing what it matches. A name never reads
as a fingerprint prefix (8 or more hex digits, spaces or not) or as a key,
and this machine's own user's name is reserved: one offered is `unnamed`,
a rename to one is refused, a `trust.json` entry holding one is read with
that name replaced by `unnamed` (made unique; the log says so), and a
`who` that is a name and another key's
prefix at once is refused as ambiguous.

The QUIC transport (below) dials and accepts by these keys, and
hands each connection to `Daemon::admit` and `Daemon::serve_admitted`.

## Transports

Built (D22; `crates/net`'s `quic` and
`tls`). Every transport carries the same frames (Framing, above) and hands
the daemon a reader, a writer and a grant (D18); nothing in a message names
a role.

Two machines with no direct path between them pass this QUIC through a
relay: the same connection, between the same two device keys,
with its packets carried by the relay ("Through a relay", below).
What a machine and a relay say to each other is the relay protocol
(`yori-relay-protocol`).
A daemon is at its home relay while it listens and
someone needs the relay to reach it, and a machine is dialed through
its relay when its entry in the home's trust store says so ("Through a
relay", "Who is at a relay, and who is dialed through one").

- **This machine's Unix socket** (`YORI_HOME/daemon.sock`, 0600 in a 0700
  home): Owner of this machine.
- **QUIC between machines**, quinn with rustls on *ring*:
  - **Keys, not certificates**: each side's device key is its TLS
    1.3 key, sent as a raw public key (RFC 7250, an Ed25519
    SubjectPublicKeyInfo); the server asks for the client's. Each side
    accepts only an Ed25519 key: a peer showing an RSA or P-256 key, or
    none, fails the handshake, and one holding only someone's public key
    can't sign for it. The server name sent is a placeholder (`yori`).
  - **No 0-RTT and no resumption**: the server issues no tickets
    and takes no early data, so every connection is a full handshake.
  - **ALPN**: `yori` for the client protocol, `yori-pair` for
    pairing and joining (The pairing exchange, below), `yori-move` for a
    move (Direct paths, below), `yori-forward/1` for a forward connection
    (The forward connection, below; major 1 alone). The major is in each name: `yori/1`,
    `yori-movable/1`, `yori-pair/1` and `yori-move/1` are major 1's,
    `yori`, `yori-movable`, `yori-pair` and `yori-move` legacy's. A
    listener lists `yori-movable/1, yori/1, yori-movable, yori,
    yori-pair/1, yori-pair, yori-move/1, yori-move, yori-forward/1, yori-majors`, and its
    order decides (the first of its names the dialer offered), so the
    newest major both speak wins with no retry. A dialer offers one
    purpose's names, newest first, then `yori-majors`, settled on only
    when nothing else is shared (Framing, above): pairing and joining
    offer `yori-pair/1, yori-pair`, a move `yori-move/1, yori-move`,
    the client protocol `yori/1, yori` (`yori-movable/1, yori/1,
    yori-movable, yori` where its connection may move). Each
    connection's messages are in the major its own name settled. `yori-majors` connections have places of their
    own: at most 8 open at once and 2 from one address, so strangers
    asking never take pairing's or a trusted key's. A dialer allows the
    listener the one unidirectional stream its frame needs. Any other
    name fails the handshake. A `yori-pair` connection is refused at once,
    before anything is read, while no pairing window is open (`nobody is
    pairing with that machine now: run `yori pair` on it first`, in the
    dialer's words, as every refusal the pairing exchange tells is), and is
    held to the window's limits: one attempt at a time (another is
    turned away, code 2: `another pairing is in progress on that machine:
    try again once it is done`), at most one from a source address per
    10 s (code 2), and never this machine's own key (code 1). These limits
    are pairing's own: connections on `yori` never meet them. While an
    invite is live the connection's stream and `Hello` are read
    first, and it goes where `Hello`'s `purpose` says: `Join` to the
    invites (Joining with a key code, below, with limits of their own),
    `Pair` to the window and its limits, with what was read and what is
    left of its one 10 s budget before a code (counted from when it
    arrived, never again from the hand-over). At most 4 connections are
    read at once, one per source address, each given 3 s to say `Hello`;
    one more is turned away at once (code 2: `too many connections to this
    machine are saying what they are for: try again shortly`). An address
    whose connection doesn't say `Hello` in time (or says something else
    it can read) waits 10 s before one from it is read again (code 2: `a
    connection from your address didn't say what it was for in time: try
    again in 9 s`), so a few addresses that stall can't hold every place;
    one whose first message can't be read (a dialer from before 0.1.1,
    told to update) said something, and doesn't wait. An
    address is counted by its /64 for IPv6 (an IPv4 address written as
    IPv6 as itself), here and in the guessing limits below. Those turned
    away are logged, and told to whoever waits at `yori invite` and to an
    open window's owner (`PairNotice`), at most once each 10 s.
  - **Who is let in**: after the handshake the daemon looks the key
    the peer proved up in its trust store (`Daemon::admit`); a key it
    doesn't trust is refused before anything is read, the connection
    closed with code 1 and the reason as its text (`this machine doesn't
    trust your key 4f2c…a91e`), which the dialer shows. A key removed
    while connected is closed the same way (`this machine no longer
    trusts your key 4f2c…a91e`), even by a daemon then left with nobody
    to let in, which stops listening once it has said so.
  - **A machine that no longer trusts this home**: the dialer's client takes
    code 1 as final. It says so (`NotTrusted`; the CLI's `refused this
    machine`), dials it no more, and tells its own home's daemon
    (`MachineReached`), which keeps the machine's words with it: a later
    dial of it may get no answer at all (the daemon that refused may no
    longer listen, and an unknown key is never told more than it is today),
    so what it said is what every client of this home goes by. `yori
    machines` and the app say it doesn't trust this machine, never that it
    is offline, and the client crate doesn't dial it, until it is recorded
    again (a pairing, a join, `yori machines add`) or a client of this home
    gets in again (a CLI command that names it, or `yori machines`, still
    dials it once).
  - **One stream**: the dialer opens one bidirectional stream and
    the frames go on it exactly as on the Unix socket. The server allows
    one (a second can't be opened) and no unidirectional streams; the
    dialer allows the listener no bidirectional stream and one
    unidirectional, for the frame on a connection settled on
    `yori-majors` (Framing, above), which no other connection opens.
    Neither allows datagrams (except, on a connection that came through a relay or one
    that took its place, the few `crates/net` itself sends and reads to
    go direct, never passed on: "Going direct", below; on those
    connections `crates/net` also frames the stream beneath the
    protocol's frames); receive windows 4 MiB per stream and 8 MiB
    per connection at the dialer, 16 MiB per stream and 4 MiB per
    connection at the listener (whose stream window is a forward
    connection's, set before the handshake names the protocol: Forwards,
    Its transport), so the one stream holds at most 4 MiB unread either
    way; send window 8 MiB.
  - **Limits**: at most 32 handshakes in progress and 4 from one
    address; past 8 in all, or past 4 from one address, a dialer whose
    address isn't proved must first prove it (QUIC's Retry), so Initials
    spoofed from someone's address can't hold its places; 10 s per
    handshake; at most 8 connections per key and 64 in all, a connection
    past them closed with code 2 and the reason (`this machine already has
    8 connections open with your key`): turned away for now, so a client
    tries again later, where code 1 (a key not trusted) stops it for good.
    `yori-pair` connections, whose keys nobody has trusted yet, have 8
    places of their own (`this machine already has 8 pairing connections
    open`, code 2) and never take one of the 64, so strangers dialing it
    can't keep a trusted key out.
    Refusals are logged once a minute per kind, with a count.
  - **Timers**: a keepalive every `network.keepalive` (5 s) and an
    idle timeout of `network.idle_timeout` (30 s), the shorter of the two
    ends' holding. A connection with nothing heard for that long ends on
    both sides. The timers are for what says nothing: a network that is
    cut, a machine that is off or asleep. A machine that is up with no
    daemon listening says so, and that is acted on at once ("Nothing
    listens there", below). Every timer of the transport and the daemon named here (the
    defaults of these two; 10 s of not answering, 10 s per handshake, the
    pairing and invite waits) is one row of the timer table,
    `yori_proto::timers`: these values are its real ones, and
    `YORI_TEST_TIMERS=short`, for tests only, shortens them all in a
    daemon a test started (testing.md, "Timers in tests" and "Settings
    for tests").
  - **After an outage**: congestion
    control is quinn's (CUBIC), but once a client hears its machine again
    after 10 s of silence (not answering), what waits goes at once.
    Whatever was sent into the outage is lost with it yet still counted
    in flight, filling the window, and nothing past a full window goes
    but QUIC's loss probe, whose timer doubles with each probe lost (and
    is stretched by any round trip the outage's late acknowledgements
    measure): at 150 ms each way, 64 KiB of keys sent into a 12 s outage
    waited 2 to 16 s after the machine was heard again, and every key
    typed after waited behind them. So the client's connection is then
    let send up to 128 KiB (`REOPEN_BYTES`, twice the keys it may pass
    while not answering) past its window for at most 5 s
    (`REOPEN_FOR`), less each byte acknowledged, and sends a `MAX_DATA`
    of one byte more (held back from the next credit) for the machine to
    acknowledge, since quinn offers no ping: what was lost is found lost
    and sent again within a round trip. Nothing is sent on the wire that
    the protocol doesn't already send, and nothing polls: the client's
    hearing check (every 2.5 s, or when 10 s of silence would be reached)
    asks it. The silence is counted from the machine's last
    acknowledgement, when that is the last thing heard (it acknowledges
    each keepalive), not from the check that found it heard. Only what the
    machine itself sent is heard: frames in packets that decrypted and
    weren't one already had (`Path::heard`). A packet replayed on the way,
    or one a relay or anyone else made up for the connection's address,
    is never heard, so none of them keeps a connection whose machine has
    gone looking alive (S-081's meddling relay).
    - **While not answering**, each check also sends one small packet
      the machine must acknowledge (that `MAX_DATA`), past the window if
      it is full, so the machine is heard within a check and a round trip
      of the network coming back, not when the backed-off loss probe next
      fires; and the client checks again as soon as the first
      acknowledgement after the silence comes, not at its next check. No
      timer is added.
    - **The daemon's side**, which polls nothing: the first
      acknowledgement any connection gets after 10 s with none opens its
      window the same way (128 KiB for at most 5 s), and tells the
      client's look as above, when something that waited for an
      acknowledgement 2 s or three round trips, whichever is longer (a
      packet not lost is acknowledged a round trip after it went, on an
      idle link too), is in it, or quinn finds with it that what was
      sent meanwhile was lost (its persistent congestion: two packets the
      other end had to acknowledge unacknowledged more than three
      loss-probe times apart, some 1 s at 150 ms each way, nothing
      acknowledged between them), or finds anything lost with it when the
      first packet that needed an acknowledgement after the last one had
      waited that long (it is then lost, or it would be in the
      acknowledgement). That last is the case of an end that hears the
      other all along, only its own way cut: it sends no keepalive into
      the outage (each end's keepalive waits for 5 s of hearing nothing),
      so what it loses may be only what it wrote shortly before the heal
      and the loss probes after it, under three loss-probe times apart
      when the round trip varies (quinn's loss probe waits the round trip
      and four times its variation): on a link whose delay varies 100 to
      400 ms each way, as a loaded machine's does, 128 KiB of output
      written 2.5 s before the heal came 5.5 s after it, and now about
      1.2 s. An acknowledgement of
      nothing but packets that needed none (the other end acknowledges
      those in passing, with the next thing it sends) doesn't end the
      silence, unless quinn finds a loss with it: after an outage the
      other end's first packet may acknowledge one this end sent just
      before the cut, older than anything sent into it, and find nothing
      lost; taken as the end of the silence, it left the acknowledgement
      that found the output lost a round trip later no silence to reopen
      after, and 64 KiB of output came 4.2 s after the heal instead of
      about 1.2 s. The 10 s are counted from
      the last acknowledgement, whatever was sent since: counted, as before,
      from the first packet sent after it, an outage that began a second or
      two after the last exchange left only 8 or 9 s by the time the client
      was heard again (the daemon's next keepalive went into the outage),
      and its output came about 2.9 s after the outage healed, every time.
      Something that waited is what tells an outage from an idle link: on an
      idle link each end's keepalive is put off by what it hears and what it
      sends, so one end can go 10 s and a round trip between
      acknowledgements while it hears the other all along, but each of its
      keepalives is acknowledged within a round trip of being sent and
      nothing is lost: never "heard again". Only packets that need an
      acknowledgement count (quinn tells of every packet sent, and the
      acknowledgements an end sends need none; it asks for the window just
      before it makes one that needs an acknowledgement, never before one
      that only acknowledges, and that is how the first is told), and only
      acknowledgements, which the other end must sign: no
      datagram from elsewhere opens a window or holds one shut. It holds
      whichever way an outage cuts: cut both ways, what went into it is
      found lost; cut one way, the end cut off gets no acknowledgement,
      and what it sent either waited through the outage and is
      acknowledged at last or is found lost. quinn sends nothing
      at all past a full window while data waits, not even the
      acknowledgement of what came in, so a daemon whose output filled
      its window during the outage would stay unheard, its client's
      probes unanswered; past 10 s with nothing acknowledged a connection
      lets a probe past its window whenever quinn wants to send
      something the other end must acknowledge (something arriving, a
      timer, a write), at most every 250 ms. A probe is two datagrams at
      most: a window simply lifted let quinn's whole batch of ten go
      (14.5 KB each time), and one alone, lost at the heal, left the end
      unheard until its client's next look (64 KiB then came 3.2 s after
      the heal with one datagram lost and 5.7 s with two, against 0.7 s;
      with two datagrams, 0.7 s and 3.2 s). At
      150 ms each way, 64 KiB of output written into a 12 s outage
      arrived 8.6 s after it healed (and into a 20 s one, 14.8 s), the
      client hearing the machine again only 5.5 s (12.5 s) after it
      healed; now both come within about 1.2 s wherever the outage falls
      among the keepalives, and so does output with only the daemon's way
      cut. With only the client's way cut it hears the daemon's keepalives
      all along, so it never says not answering. Only an acknowledgement
      can tell it its way is back, and only something sent after the heal
      gets one: left to its own loss probe, backed off by what it sent
      into the outage, a line of keys came 5.3 to 5.8 s after the heal on
      the default timers (1.4 s where the probe happened to fall near the
      heal), and 2 to 4 s on the short ones. So a client's look, the poll
      it makes every 2.5 s anyway, probes in this case too: when nothing
      the client sent has been acknowledged for 10 s and the first packet
      since that needed an acknowledgement has waited 2 s or three round
      trips (the test the daemon's own asking uses, below), each look
      sends the probe a look sends while not answering. The first one
      after the heal is acknowledged, what was typed is found lost and
      sent again: the keys come within a look, the probe's round trip
      and their own way of the heal, about 3 s at most on the default
      timers at 150 ms each way (measured 0.5 to 2 s, and 0.5 to 0.7 s on
      the short ones), and a look more if that probe is lost: each probe
      puts quinn's own loss probe off again. No timer is added and the
      client still never says not answering here. No look probes on an
      idle link that works, where nothing waits that long. With the
      client's way cut and nothing typed, its own keepalive is what waits
      once one has gone into the outage (the daemon's packets then come
      more than a keepalive apart, its loss probes backing off), and the
      looks probe then too: one small packet a look until the heal or the
      idle timeout (6 in a 25 s cut on the default timers, none in 8 or
      11 s on the short ones). A command line connection is looked at the
      same way whether or not it has a home to tell
      (`crates/net/tests/heal.rs`). An end with nothing left to send is
      never asked for its window, so none of that reaches it: a daemon whose
      output is all in flight, lost with the outage (a line, a screen:
      anything under its window), answers what it hears after the heal with
      acknowledgements alone, which nothing acknowledges, so it finds
      nothing lost. Its output waited for its next keepalive (one keepalive
      after the last packet it sent or heard) or its backed-off loss probe,
      whichever came first: 2.5 to 5.6 s after the client heard it again on
      the default timers, whichever way was cut, and 1.7 s with a keepalive
      of a second, where the ten-datagram batches had emptied even 64 KiB
      into the outage (issue #173; the tests before it wrote 64 KiB into
      outages that ended as a keepalive was due). So the end that
      accepted, which has nobody polling whether it hears the other, asks
      to be acknowledged itself: past 10 s with nothing acknowledged, and
      with what it sent first since waiting 2 s or three round trips,
      each packet it sends that only acknowledges is followed by one small
      packet the other end must acknowledge (as a client's probe is), at
      most every 250 ms. That is one for each packet it answers, on no
      timer of its own, and never on an idle link, where nothing waits
      that long; quinn's own loss probes look the same to it, so each of
      those (backed off, seconds apart) brings one small packet more.
      The asking is the connection's, not one path's: quinn makes a
      connection's transport state anew whenever its client's address
      changes (it keeps it only for an IPv4 address whose port alone
      changed, and a daemon listening on `[::]` sees none of those), so
      each connection accepted has a transport configuration of its own,
      through which whatever state quinn makes for it asks.
      The output now comes 0.1 to 0.4 s after the client hears the daemon
      again, for a line or 64 KiB, either cut, on either table. Output
      written less than 2 s before the heal hasn't waited long yet: it comes
      once it has, or at quinn's own loss probe, not yet backed off, if that
      is sooner (1.2 s after the client heard the daemon again, written 1 s
      before the heal).
  - **A forward connection yields** (gate M8f, Q4): its congestion
    control is the daemon's own, `yori_net::quic::Yields`, delay-based
    in the shape of the IETF's LEDBAT++, so a forward uses what the path
    has spare and leaves no queue at the bottleneck for a keystroke to
    wait in. It keeps the queueing delay it adds near a 5 ms target
    (`YIELDING_TARGET`):
    - **What it measures.** Each acknowledgement's round trip. The
      *base* is the least of the current slowdown cycle and the one
      before it. A *measurement* is the least round trip from a moment
      on, over a quarter round trip and 32 samples; less the base, the
      queue. Noise only adds to a round trip, so the least of enough
      samples is what the queue adds; a busy machine's scheduling (a
      median 4.5 ms a sample at load 24 on 12 CPUs, 1.4 ms the least of
      32) passes for little queue. Fewer samples, over a whole round
      trip, tell only room (a queue under a quarter of the target, which
      noise can't make up) or a queue over twice the target (acted on at
      once); a queue between waits for 32, however many round trips that
      takes. Through a relay the least of one round trip's few samples
      read 1 to 7 ms with nothing queued, and a forward deciding on them
      crawled (gate M8f, Open during build row 1).
    - **Every decision on a fresh measurement.** After each change of
      the window it measures again from a round trip on, once what is
      sent under the new window comes back: it never acts twice on the
      queue one window built. On a path of a millisecond, deciding on
      each round trip's samples instead grew the window from 2 to 655
      packets before the queue it built showed, by then the whole 200 ms
      buffer.
    - **Probing**, from the start and whenever the queue reads empty
      twice with no bigger window known: half the window more each
      measurement while it is full, measured once the queue that growth
      builds is all there (a round trip and three quarters on), until the
      queue reads a quarter of the target; then what is over the target
      goes at once.
    - **Steady**, toward the target: above it, the window loses the
      excess queue's share of it (at most half); under it and full, it
      gains half the room left's share; with the queue empty (under a
      quarter of the target), it goes back at once to the biggest window
      measured to queue nothing since the last loss (a flow that shared
      the path has gone), or gains all the room.
    - **A queue not its own**: when the window is at its least, or a cut
      by the excess leaves most of a queue over twice the target, the
      queue is another flow's, or the path grew longer. It slows down to
      measure the base again, keeping the window it knew, and goes back
      to it once the queue reads empty: once the other flow has gone, or
      after two slowdowns in a row, which learn a longer path.
    - **Slowdowns**: two round trips after probing ends, the window
      drops to two packets for two round trips, emptying its own queue
      so the base is measured again (it never creeps up on its own
      queue), then doubles back to the window that queued nothing. The
      next comes 19 times as long after the last one ended as it lasted
      (LEDBAT++ waits 9: 19 keeps a lone forward over nine tenths of the
      link).
    - **Loss** halves the window, once for what was in flight, and
      forgets the window it knew; persistent congestion takes it to two
      packets.
    - **After an outage** it is let nothing past its window: not the
      128 KiB a session's connection is let send once the other end is
      heard again (After an outage, above), which went into the path's
      bottleneck as the terminals' keys went again (at 2 Mbit/s, a
      keystroke waited 195 ms behind it after a 15 s outage, against 5 ms
      without it). Its probes still go, two datagrams as quinn's own loss
      probe sends past the window, only sooner: with none, a forward sent
      nothing for as long again as the outage lasted, until that loss
      probe's backed-off timer fired.
    - **Every packet acknowledged at once.** By default an end waits up
      to 25 ms to acknowledge a lone packet, and once the window is small
      every round trip measured would be that much longer; through a
      relay a forward carried less, and less evenly, without it (gate
      M8f, Open during build row 2). So each end asks the other, with
      QUIC's acknowledgement frequency extension (which quinn speaks,
      and advertises, at both ends), to acknowledge every packet as it
      comes. A listener chooses its transport before the handshake names
      the protocol, so every connection of Yori's asks, at both ends: a
      session's connection then acknowledges each packet rather than
      each second one, some 2% more bytes the other way during bulk
      output.

    Against a bulk flow under the usual controller on a shaped link
    (20 Mbit/s, a 200 ms buffer), a keystroke waits a median 2 to 6 ms
    and at most some 13 ms behind a forward at round trips of 1 to 60 ms,
    direct and through a relay (where what waits on the device's own
    connection to the relay counts too), rather than 160 and 200 ms; and
    on a simulated bottleneck of the same rate a lone forward carries
    over nine tenths of what a plain connection does, and the link again
    within two seconds of a route growing longer or a second of another
    flow ending (the measurements: gate M8f, Open during build rows 1 and
    4; the tests: `yori-net`'s `yielding` tests, in `just slow-tests`,
    and the controller's own). An older peer needs nothing new: it acknowledges as
    asked, and a forward connection is new in itself.
  - **Where it listens**: one UDP port, `network.port` (4710), on
    `[::]` dual-stack (or `0.0.0.0` where IPv6 isn't there), or only on
    `network.listen`'s addresses; only while someone may be let in (a
    device or member trusted, a live invite, an open pairing window), and
    never after it hands over. A port in use is said in `Net` and the log and tried again every
    2 s, never swapped for another. The tests and the scenario harness set
    `YORI_TEST_ANY_PORT`, which only a daemon a test started takes
    (`YORI_TEST_STARTED`), so their daemons bind ports the OS picks and say
    them in `Net` (`port = 0` stays
    refused in `config.toml`).
  - **Dialing**: each client dials with its home's key (read
    from `device.key`), the machine's key expected, at every address its
    home keeps for it (host names resolved at each dial; an IP address
    never looked up): IPv6 first, each next 250 ms later, the first
    handshake proving the right key winning. An address answering with
    another key is refused (`studio at 10.0.0.4:4710 answered with another
    key (4f2c…a91e)`); when one gives up
    the next is tried at once; none answering says
    what was tried (`can't reach studio at dev:4710 (no answer); if it's
    behind a router, its UDP port 4710 must be reachable`). A dial to a
    loopback address goes out on a loopback socket. Nothing is mapped or
    published: a connection uses exactly the address dialed, or the relay
    it was dialed through and, once it finds one, a direct path to the
    machine ("Going direct", below).
  - **Through a relay** (D34; `crates/net`'s
    `relay`). Built. Everything above holds for a connection
    that goes through a relay: the handshake, the device keys, the ALPNs,
    the one stream, the limits and the timers are the same, because it is
    the same QUIC connection. Only where its packets go differs, and that
    is decided beneath quinn, by the socket `crates/net` gives it: quinn
    sends to and hears from one **stable address** for each machine it
    reaches through a relay (an address in 240.0.0.0/4, which no network
    routes, so it is never a real machine's; a datagram that claims to
    come from one is dropped), and never learns which way a packet went.
    - **Reaching the relay** (`yori-relay-client`). A machine reaches its
      relay over QUIC, and over TLS on TCP on the same port when the
      relay's UDP gives no connection within a second, and speaks the
      relay protocol (`yori-relay-protocol`) in a protocol major settled
      before the first frame, the relay's list deciding, so the newest
      both speak wins with no retry. Over QUIC the machine offers the
      application protocol names `yori-relay/1` (major 1), `yori-relay`
      (legacy: the protocol of the relay deployed at 0.1.0 and of Yori
      0.1.1's machines) and `yori-majors`, in that order; over TCP its
      HTTPS request asks `Upgrade: yori-relay/1, yori-relay`, and the
      relay's `101` names the one it chose. A relay that speaks major 1
      (`yori-relay` 0.2.0 and later) settles it, its frames Protocol
      Buffers (`yori.relay.m1`); a relay that lists only `yori-relay`, as
      the deployed one does, settles legacy, spoken byte for byte as
      0.1.0 speaks it. A relay
      that speaks none of the machine's majors says which it does (over
      QUIC its majors answer on `yori-majors`, over TCP a `426` listing
      them), and the machine says so, naming the side to update (`the
      relay relay.example.org: it speaks protocol majors 2 to 3; this
      machine speaks 0 to 1: update this machine`), trying TCP after QUIC
      only where the answer couldn't be read; a majors answer whose length says more
      than 72 bytes is refused unread. In major 1 the relay's challenge
      lists its capabilities and the machine's proof its own, each at
      most 16 names of at most 32 bytes: a challenge past that ends the
      connection, and a machine uses something new only where the relay
      lists it (this release asks nothing new of a relay, and lists
      nothing). A refusal for a reason this release doesn't know, a newer
      relay's, is said as that (`the relay relay.example.org refused this
      machine's proof of its key for a reason this release doesn't know`),
      and the connection goes on as the refusal's kind says: a refused
      listen or dial leaves it going. A take-over may settle another
      major than the connection it takes over: its claim is bytes from
      TLS and a MAC, the same in both. What two machines say through the
      relay is their own QUIC, opaque to it and the same in every major.
    - **A listener** has one UDP socket. It takes direct connections on
      it as before, and reaches its relay from that same socket, so the
      address the relay sees it at is the one its direct traffic comes
      from. Each dial the relay tells it of
      (`Arrived`) gets a stable address until the relay ends it. A dial
      costs its dialer nothing, so those kept are bounded: at most 256 at
      once, and 16 from one address as the relay says it, one more being
      hung up on; and when a dial arrives, those that have brought
      nothing make way for it first (hung up): one that never brought a
      packet for a handshake's time (10 s), or none for the idle timeout
      since its last, when every connection on it has ended. A dial the
      relay names twice stays as it was. The relay and the UDP socket are
      read in turn, so neither keeps the other from being heard however
      much it brings.
    - **A dialer** tries every direct address, as above, and the relay,
      all at once, and keeps the first path whose handshake finishes: a
      machine on the LAN connects as fast as before, and one with no direct
      path doesn't wait the direct attempts out. The relay's attempt has one
      `handshake_time` for reaching the relay, the dial and the handshake. A
      process holds one connection to each relay it dials through, on one
      UDP socket (bound for the relay's address as a direct dial's is for
      its machine's), with one dial to each machine there, which every
      connection of that process to that machine shares; the dial is hung up
      when the last of them has said its last, and the connection to the
      relay closed when no dial is left. A relay where nobody listens for
      the key, or whose listener didn't answer, counts as an address that
      didn't answer; a relay that can't be reached is said (`can't reach
      studio at
      10.0.0.4:4710 (no answer), the relay relay.example.org (…)`).
    - **The relay is trusted with nothing.** Who is let in is decided
      by the key proved in the handshake between the two machines, as on
      a direct path (D3, D18): a relay that passes a dial to another
      machine gets `the relay relay.example.org passed this dial to a
      machine with key 9c1d…07b2, not to studio`, and one that
      changes packets gets nothing through (they don't decrypt, and the
      connection hears nothing). The one thing taken from a relay is
      where it says a dialer is (`Arrived`'s address), and it is
      used for one thing: the limits that go by address count it, here
      (handshakes in progress from one address, and whether it must
      prove its address first) and in the daemon (pairing, joins,
      `Hello`'s wait). It is counted apart from the real addresses: "as
      its relay says, 203.0.113.7" and a connection from 203.0.113.7
      itself never share a count, so a relay that lies about it moves
      only the limits of those who come through relays, never those of
      a machine that dials directly (the log says `203.0.113.7 (as its
      relay says)`). It is never an address of the machine: a connection
      through a relay has none, at either end. It carries no `address`
      where messages give one (`NetConnection`, `PairPeer`: empty), a
      pairing accepted through a relay records no address to dial the
      other machine at: what is recorded is the machine's home relay,
      as it told it in the exchange (below).
    - **Who is at a relay, and who is dialed through one**. A daemon has one
      home relay (`network.relay`: Yori's hosted one unless `config.toml`
      names another, or `"off"`, in any case; a value that can't be read, a
      word that reads as a switch such as `"none"`, `"false"` or `"no"`
      among them, is at no relay as `"off"` is and said in the log, so
      a typo never sends a machine to a relay its owner didn't name; it
      is never told to its owners' homes as `"off"`). It is at
      it only while it listens (someone to let in) and someone needs the
      relay to reach it: a device or a member whose entry in `trust.json` says
      `through_relay` (it paired or joined through the relay, or its
      owner turned the relay on for it: `ReachMe`), a live invite made
      for anywhere, or a pairing window opened for anywhere. A daemon
      that lets nobody in, or only people on its own networks, is at no
      relay, and nothing of it is there; `"off"` keeps it away whatever
      its trust store says (it is reachable through no relay; dialing
      other machines through theirs stays per machine). One listening endpoint is at the relay (the
      first bound: a relay takes one listener for a key). Decided again
      at every change to the trust store and when a window opens or
      closes, but not while connections whose key is no longer trusted
      are told so (their closes may go through the relay); its log says `yori: reachable through the relay
      relay.example.org from now on` and `yori: nobody needs the relay
      to reach this machine: leaving it`.
      A machine's entry in the dialing home's `trust.json` has `relay`
      once the machine has told of one: `{ "at": "relay.example.org",
      "on": true }`. With `on`, everything that dials the machine with
      the home's key (the app's clients, `yori … --on`, `yori
      machines`) dials its addresses and its relay at once, expecting
      its key (`yori_relay_client::Dialed`); without, only its addresses, as
      before relays. A client already connected reads the home's
      listing again before its next dial, and dials so from then on.
      `on` is set when the machine was added with a
      `y1:` address, and by its owner (`yori machines relay`,
      `Client::set_relay`); a machine paired or joined at an address
      has its relay kept, off. Turning it on or off asks this home's
      daemon first (D27: the home decides): it lists the machine as it
      is, keeps what the machine told of its relay, and takes the change
      (`MachineRelay`, `Home` then `Dial`) or refuses it, and only then is
      the machine asked (`ReachMe`); a machine that refuses puts the
      home's `Dial` back as it was, so neither end is left changed
      alone.
    - **No packet over 1200 bytes.** A relay carries packets of at most
      1200 bytes, QUIC's smallest. A connection made through a relay, at
      both ends, starts at that size and never looks for a path that
      carries more (no path MTU discovery), so it never sends one a
      relay would drop; it keeps to the relay for life. One that goes
      direct is a connection of its own, which looks for more ("Going
      direct", below). A connection dialed direct is as before.
    - **Going direct** (D30; `crates/net`'s `relay::direct` and
      `quic::moving`). Built. A connection that came through a relay
      on `yori` moves to a direct path when there is one, and back to the
      relay when that path dies. Each move is a **new QUIC connection** on
      the new path, with a handshake of its own; what the client protocol
      carries goes on on it from exactly where the old one left off, and the
      old one is closed after. The daemon and the client crate hold one
      connection throughout: an attachment doesn't end, and no byte is
      lost or comes twice. Nothing of quinn's own changes: it migrates
      none of these connections, and each keeps to one path for its life.
      - *Only once let in* (D27: the daemon decides). Nothing below
        happens until the daemon at the end that accepted the connection
        lets the other end in on `yori`, a trusted key
        (`Connection::go_direct`); never on `yori-pair`. The end that
        dialed tells and probes nothing until it hears the other end's
        addresses. So a stranger who dials through the relay (with a
        `y1:` address, say) learns no address of the machine's, and makes
        nothing be pinged.
      - *Addresses.* Each end tells the other every address it has, in
        QUIC datagrams of the connection itself, grouped by the socket
        that answers there (`Addresses { generation, sockets: [{ socket,
        addresses }] }`, in the major the connection's stream began in:
        legacy's postcard, or major 1's `Said` (`yori.move.m1`, below,
        where an address this release can't read is passed over alone);
        at most 8 addresses and 8 sockets, a
        socket's number a random 32-bit one for each of a dialer's
        sockets and 0 for a listener's one, a socket with no address
        another machine reaches told with none; answered `Have { generation
        }`; each change told again `direct_probe_every` apart,
        three times at most on each connection that carries it, until the
        other end has it, so one told only on a path that died is told
        again on the one that takes its place): its interfaces'
        addresses at the socket's port (loopback and link-local left out;
        a socket bound to one address tells that one) and, first, the
        address its relay sees it at, when it reaches the relay over UDP
        from that socket. Only `crates/net` sends and reads them; a
        connection dialed direct takes none, and a peer that takes none
        stays on the relay. A socket's addresses are looked at every
        `direct_addresses_every` (5 s), and again before each batch of
        pings goes, off the async threads, once for all its connections. What the other end told last is
        `Connection::told_addresses`.
      - *Probes.* Straight over UDP, from the socket that reaches the
        relay, beside the connection's QUIC packets: exactly 61 bytes,
        starting with a byte whose QUIC fixed bit is clear and `ydp`
        (our endpoints never let the other end grease that bit, so no
        QUIC packet sent to them starts so; only a datagram of exactly
        that size is read as a probe), then a ping or a pong, an id, a
        challenge, and an HMAC-SHA256 tag under a key both ends export
        from the connection's TLS session (`EXPORTER-yori-direct-path-key`),
        over what the probe says and which end sent it. The id is the first
        8 bytes of HMAC-SHA256 under a second exported key
        (`EXPORTER-yori-direct-path-id`) over `yori direct probe id 2`
        and a zero byte, the sending end (1 the dialer, 2 the listener),
        the sending socket's number and the receiving socket's (each 4
        bytes, big-endian): each pair of sockets has its own, so a machine
        on two networks shows each a different one, and a path's ids
        can't change while it lasts. A pong carries its ping's id. Each
        end takes the ids of every pair of a socket of the other end's
        latest generation and one of its own, both ways, and those of its
        direct path while it is on one. An end pings from a socket of its
        own only once the other end has said `Have` for a generation
        naming it, and only to a socket of the other end's latest
        generation: at an address it told, or one a ping came from, to the
        socket that ping named. A ping counts only on the socket its id
        names. A ping carries a challenge drawn
        at random; it is answered once (a challenge seen lately isn't
        answered again; at most 32 pongs a second for a connection) with
        a pong of the same size, carrying it back, to where it came from.
        A pong counts only if it carries the challenge of a ping of this
        end's sent within `direct_quiet`, comes from the address that ping
        went to, and lands on the socket that ping left from (at a
        listener whose one socket is bound to every address, on the
        address it was sent from: each of its probes goes from where the
        system sends to its destination, as the last look found, pinned;
        a listener bound to one address sends every probe from it, and
        none where the system would send from another):
        the other end got that ping there. What doesn't
        count is dropped unanswered, and where a ping came from proves
        nothing.
      - *A try* pings every address there is for the other end (those it
        told, and up to 4 its pings came from that it didn't tell) three
        times, `direct_probe_every` (250 ms) apart, and listens for
        `direct_quiet` (3 s). The first address whose pong comes back is
        where the end that dialed moves the connection. An address that
        another machine's connection dialed straight from the same
        socket goes to is never taken. An address only this host or this
        link reaches (loopback, link-local), told or pinged from, is
        probed only when the relay is reached on this host or link too,
        or when it is where the connection was reached: a machine behind a
        relay elsewhere never has this end probe its loopback ports or its
        link's neighbours.
      - *A move.* The end that dialed dials the new path: straight to
        the address, out of the UDP socket whose probes found it (so it
        passes the routers they opened), or, going back, through the
        relay on a dial of its own, at the process's connection to that
        relay as it is now (a new one, if the relay was lost since). It
        is a dial like any other (TLS 1.3, the two device keys, the other
        end's key expected) on the ALPN `yori-move/1`, then legacy's
        `yori-move` (a dial to a machine sharing neither is given up as a
        move turned away is). Its transport is a
        direct connection's, with path MTU discovery from 1200 bytes up;
        one through the relay keeps to 1200 (below). On its one stream it
        says `Resume { token, number }`: the connection it carries on, by
        16 bytes both ends export from the first connection's TLS session
        (`EXPORTER-yori-move`, so nobody else knows them), and which of
        its moves this is, each numbered after the last. The daemon at
        the other end lets it in by its key exactly as a fresh dial (a key
        it doesn't trust, or no longer trusts, is refused as a fresh dial
        is, closed with code 1); only then is it heard
        (`Connection::moves_in`), and only for a connection of that key,
        which the daemon let go direct, with that token. That end answers
        `Resumed { delivered }`, how much of the dialer's protocol it has
        delivered, and reads on on the old connection meanwhile. Until
        the end that dialed hears that answer nothing has changed: a move
        turned away, unanswered within `handshake_time`, or on a path that
        dies is given up and the new connection closed, and the
        connection goes on where it was. Once answered, the end that
        dialed carries on on the new one and says so, with how much it has
        delivered (`Moved { delivered }`); the other end then switches
        too, unless a later move already did, and closes the old one. The
        end that dialed never closes the one it left: a close from there
        could arrive first, on a faster path, and end the connection
        where the word hasn't. A connection on `yori-move` takes a place of
        its own (at most 8 waiting for a key, and 64 in all), and only if
        its key has a connection here that its daemon let go direct (one of
        any other key, trusted or not, is closed at once with code 5, "no
        such session", `it carries on no connection of this key's`, as is
        one whose `Resume` names no session here that lasts; code 5 tells a
        stranger no more than a refusal did), never one of the 8 a key's connections have, so a
        key with all of those taken still moves; once it takes over, it holds the place of the
        connection it took over, and its own is given back. One that never
        takes over holds its place until it closes. A move back through
        the relay is a dial on the process's one connection to that relay,
        never another connection there. A close goes out through each of
        the connection's underlying connections and their endpoints, and
        `Closer::close` waits for them, so a process that exits tells the
        other end at once. The process's `Hearing` hears whichever
        connection carries it now, and a move is heard as an answer. A
        move answered with code 5 ends the connection: the other end has
        lost it (`Ended::NoSuchSession`), and its holder connects again;
        so does a move whose connection ends at the other end while it
        moves. A move the other end can't carry on now is closed with code
        2, turned away for now (it came straight from where no ping of its
        connection came, as a dial that comes after its path's pong was
        let go does; it said nothing within `handshake_time`; its stream
        isn't open yet; or a later move carries it on), and code 1 is only
        ever its daemon's refusal of the key. Any close of a move but code
        5 leaves the connection where it was, and the next path found
        moves it again; a resume (below) ends on more.
      - *Resuming*. At the end that
        dialed, a connection on `yori` whose dial through the relay ended
        (the relay ended it, the place's connection there was over, the
        relay restarted), or a direct one whose path died and whose move
        back failed, is moved through a fresh dial of the place, by the
        move above (`Resume { token, number }`), until the other end would
        have idled it out: from when this end last heard the other on what
        carried it, plus its idle time (both ends' are the same setting;
        QUIC holds each connection to the shorter of the two). The first
        attempt goes at once, waiting for the place to be back at its
        relay; one that fails any other way (nobody listening yet, busy,
        no answer) is tried again after 1 s, doubling to 8 s
        (`take_over_retry_most`), none starting later than 2 s
        (`take_over_least`) before the deadline, and one given up is
        never begun again for what carried the connection then, nor a
        move back through the relay for it: its idle time ends it. Code
        5, a refused key (1) and a broken stream (4) end the connection at
        once, as the
        other end said, and its holder connects again (a key whose trust
        was revoked is refused there, and says so); code 3, restarting,
        ends it as a restarting daemon's close does. The waits reached are
        kept until 30 s (`relay_stable`) after a resume succeeded, so a
        dial that keeps ending is resumed at most each 8 s. A connection
        the other end closed never resumes, and nor does a pairing or a
        join: only a connection its daemon let go direct moves. While a
        connection waits to resume (or a direct one's move back waits for
        the place's connection to its relay), the place's waits to come
        back to the relay are 8 s at most from its last try; and a
        listener's keeper's too while any connection it accepted waits for
        its dialer to come back through the relay (one relayed, within its
        idle time, or one direct whose path went quiet). A move back
        through the relay waits for the place's connection while it is
        made afresh, a handshake's time at most.
      - *What the stream carries.* On every connection on `yori` that
        came through a relay, and those that take its place, the one
        stream carries frames of `crates/net`'s own (each its length, 4
        bytes big-endian, then the frame in the major that connection's
        name settled: legacy's postcard on `yori-movable` and
        `yori-move`, major 1's `MoveFrame` envelope, `yori.move.m1` in
        `crates/net/proto`, on `yori-movable/1` and `yori-move/1`, where
        a frame of a kind this release doesn't know is passed over; a move
        may settle another major than the connection it carries on, and
        the protocol's bytes inside stay in theirs): `Data { at, bytes }` (the
        protocol's bytes, at most 16 KiB, `at` where in it they start),
        `Ack` (how many of the other end's it has delivered, every
        64 KiB, and at once for all of it once the other end's `Finish`
        came, so an end that wrote its last knows when all of it is
        delivered, #245), `Finish { at }` (sent once the stream's writer
        finished it, or dropped it, as a QUIC stream dropped is finished),
        and `Resume`, `Resumed` and `Moved` above. Each end keeps what it wrote until the other end
        acknowledges it (at most 16 MiB; the protocol's writes wait past
        that), and after a move writes again from the first byte the
        other end said it lacked, so what was on its way on a path that
        died arrives too; bytes that come twice are passed over. A stream
        that ends or breaks waits for a move. One that carries what none
        of these streams does (a frame that can't be read, bytes past a
        gap, an acknowledgement of bytes never written, a `Finish` that
        isn't at the end, a `Resume`, `Resumed` or `Moved`, or a
        `Resumed` or `Moved` saying more was delivered than this end wrote)
        ends its connection: closed with code 4 and the reason ("its
        stream broke: …"), which the other end is told. The client
        protocol's frames go inside, as on the Unix socket.
      - *Straight connections.* A connection the end that dialed makes
        straight from its place's socket makes connection ids that start
        with a tag of its own, so what comes back from one address goes
        to the connection it is for, even with two of one process's
        connections, or one and the one moving into its place, going
        there; what looks like a stateless reset there (a short header of
        none of theirs) goes to each of them, which knows its own. It sends
        from the local address it was first heard on (or where the pong
        that proved its path landed), and so do the pings to where it goes
        out of the same socket, from the newest such connection's: never
        from another network. Once this end's own addresses change, its
        pings go from where the place is now, under the probe ids of now,
        but for a direct path's keepalives (below), while each connection
        keeps to where it was heard or sends nothing; one moved away from
        is let go of, with its socket, once it is closed. On Linux this is checked with a real address taken
        away while direct (network namespaces of a test's own, the wire
        captured: `just root-tests`), and on a test network of the tests'
        own whose addresses come and go. On macOS it rests on quinn-udp's
        `IP_RECVDSTADDR` and has not been checked there yet. At
        the listener, a straight arrival is taken as a move only from
        where a ping of one of its connections came lately, with quinn's
        migration off and the datagrams that tell addresses; one on
        `yori-move` from anywhere else is refused. Any other straight
        arrival is a direct dial, as before, unless it chose
        `yori-movable`: then it is the first
        connection of a session, as one through the relay is, its stream
        carried in frames from the first byte, its token exported from
        its own TLS session; when what it sends goes unacknowledged for
        `direct_quiet`, or a look finds the dialer's networks changed, its
        dialer moves it back through the relay, or resumes it there. Like
        any straight arrival it takes no datagrams (which protocol it chose
        is known only once its handshake is done), so the two ends tell
        their addresses once another connection carries the session.
      - *While direct* the path is pinged every `direct_keepalive` (1 s),
        on the path itself: out of the socket the
        pong that proved it landed on, from the local address it landed
        at, by the probe ids of the ping that pong answered, on the
        connection dialed straight there from them; never on another
        session's connection to the same address, nor from a socket or
        address the path wasn't proved on. A path no such connection
        carries now (it ended, or may no longer send from there) is pinged
        as any address is, from where the place is now, by the ids of now.
        Each end keeps the ids of the ping that proved its path, and those
        the other end's pings from the path's address came by, for as long
        as the path is the one it goes by, so neither end's later changes
        leave a working path's keepalives unanswered. Only a pong that
        landed where the path's own did keeps it. Once no such pong has
        come back for `direct_quiet` (3 s), or what the connection sent
        has waited that long for an acknowledgement (a path that passes
        probes and not QUIC), the end that dialed moves it back to the
        relay, and that address is tried again only at the retry, or, if
        this end moved while on the path, at once from where it is now.
      - *While relayed* a try starts every `direct_retry` (5 minutes), and
        when either end's addresses change (or, if that happened while it
        was direct, as soon as it isn't): at once, but never sooner than
        `direct_try_least` (30 s) after the last try began. An address a
        try pinged that never answered is pinged again only at the
        retry, when this end's addresses change, or once a ping comes from
        it. One try runs at a time.
      - *Its own once direct*. A
        connection that went direct needs nothing of the relay: it lasts
        while its path does, whatever becomes of the relay or of the
        listener's being at it. What came through a relay stays so for
        the daemon (`Remote::Relayed`): a device that reaches a machine
        through its relay can't turn the relay off from there, whichever
        way its packets go. Which way they go now is `Connection::via`
        (for the app to show).
      - *Remembered by an owner's home* (a list of its own). A
        client whose home is an owner of the machine tells its home where
        the machine may be dialed straight (`MachineRelay`, `Told`), the
        list as it stands when the client starts listening and each change
        after: the address it was reached straight at last, whatever kind
        (it proved to be the machine's), then those it told that another
        machine anywhere could reach (no loopback, link-local, unspecified,
        multicast or broadcast address, no port 0, none of the relay's
        240.0.0.0/4), at most 8. The home keeps them in the machine's entry
        (`told`, replaced each time; each an address and a port going direct
        would use, checked again as the trust store is read, what can't be
        kept dropped with a note) and dials the machine at them as well as
        at its addresses and its relay, so a machine first reached by a
        `y1:` address is reached directly while its relay is down. They are
        where to try, never who answers there: the handshake proves the
        key.
      - *Seen from a network.* Each path is a connection of its own, with
        its own handshake and connection ids, and nothing that links one
        to another is sent in the clear: quinn never carries one to
        another path (its migration is off for these, at both ends), each
        sends only from the local address it started on, and the probe ids
        change, after a fresh look at its own addresses before every
        batch of pings, before a ping goes from a new address. A path that
        works stays on the network it was found on, its keepalives on it
        by the ids that network has seen, for as long as nothing moved
        under its address; once the machine moved away from that
        address (another network on the same address, or the address
        gone), it stops, and the connection goes on through the relay and
        then a new direct connection from where the machine is now.
        A machine's connections to its relay keep to where they were
        heard too (below). An observer on two networks sees two
        connections, not one moving.
    - **A machine's connection to its relay** is never carried to another
      address (the relay turns quinn's migration off), and follows the
      machine to each new network instead: once
      the machine moves to another network it reaches the relay again from
      where it is now, on a new connection with a handshake and key
      proof of its own, and takes the old one's place over: its listening and every dial
      on it go on, a listener's and a dialer's place alike, and so does
      every connection through it, nothing above noticing. A move is
      never a port. A dialer's place has a UDP socket for each local
      address and network epoch,
      each on a port the system picks: one on every preferred address
      another machine could reach of each settled interface with a default
      route, in the binding order (by the route's metric, then interface
      index, then address), and one on demand on an address of an
      interface without a default route when a flow goes out from there (a
      probe whose destination the system reaches from it), which closes
      `relay_stable` (30 s) after its last flow; none on a tentative or
      deprecated address, and none for a probe to one of this machine's
      own addresses (loopback aside, where the relay is reached on this
      host too). At most 16 are open, ranked in one order: the relay's
      socket first, then those on interfaces with a default route, then
      those bound on demand, ties by the current socket for an address,
      then by number; at the cap a new socket displaces only one ranked
      strictly lower that carries nothing (and the machine's log says
      once that it has as many as it keeps), the relay's alone displacing
      the lowest even when it carries flows. Each socket's number is
      random, drawn again while another open socket has it. What a move is comes from one view of the machine's
      networks for each process (`crates/net`'s
      `relay::direct::system_networks`), made by the process's entry point
      and given to its dialers and listener (`SystemNetworks`: the daemon's,
      `yori`'s, and the app's through `yori_client::Options::dials`; a
      socket given none, or a test's listed addresses, has a view of its
      own). Its **looks** read the networks in one go, off the async threads
      (Linux: four routing netlink dumps, of the links with their counts of
      carrier changes, kinds, masters and lower links, of the addresses with
      their states, of the routes of every table, multipath next hops each
      and none the kernel marks dead or whose link is down, and of the
      neighbours, all four within 10 s, or read as networks that can't be;
      macOS: the interfaces' list, each link's time of its last change,
      each IPv6 address's flags, and the routing table's default routes,
      scoped ones too, and link-layer entries). What the system says
      (Linux: a routing netlink socket in the link, address, route and
      neighbour groups, its buffer enlarged, the kernel's messages alone;
      macOS: a routing socket, passing over route lookups' answers and
      route messages this process caused, which tell of no change) only
      wakes a look, gathered for 50 ms, whoever sent it and whatever it
      says, words dropped included; so do
      a look asked for before every batch of pings, `direct_addresses_every`
      (5 s) passing, and an interface due to settle or an address to have
      left; and no look starts within `network_look_least` (250 ms) of the
      last, so a thousand forged messages a second make at most four. A
      hearing or a reading that fails is said in the log with why, once,
      until one succeeds (a hearing, until one has lasted a minute).
      While the links, the addresses or the routes can't be read (the
      neighbours alone failing only leaves the routers' hardware addresses
      unknown), nothing is judged and the process goes through its relays
      alone: every socket bound to one of
      its addresses closes, nothing is told or pinged, a direct path goes
      back through the relay, and the connection to the relay is taken
      over onto a socket whose source the system chooses (a dialer's bound
      to no address, the listener's sending without pktinfo), so a move is
      noticed only when the relay stops answering; its daemon says so in
      `Net` (`direct_paths`). The first look that reads them again judges
      from the epochs the last reading left, and the connection to the
      relay is taken over onto a socket of its epoch. Each interface
      the link dump lists is on one network for an **epoch**, numbered from
      one counter for the process, so a number is never reused, whatever
      an interface's index: the first look finds the machine as it is;
      after it a new interface takes the next number, and so does one
      whose network changed, as its fingerprint says: its carrier (with
      the devices beneath a bridge, bond or VLAN that a network comes in
      by: physical ones and the stacking kinds, not a container's veth or
      a virtual machine's tap, not across namespaces, at most four levels
      down) changed at all (every link drop is a move), a gateway in a
      family's set replaced (one gone and another present), or a router's
      hardware address differing from the one remembered for it in the
      epoch (an unknown one, or an entry that expired, never compared). A
      gateway added with none gone joins the epoch (a router
      advertisement, then DHCPv4), one gone or back unchanged changes
      nothing (a route deleted and added back), and a new epoch's
      gateways start from its first reading, its routers remembered then
      only from entries the system holds as confirmed. An interface gone
      from the link dump is forgotten, its epoch ended. The log says
      each epoch that ends for a change of network (`yori: the network on
      <interface> changed (carrier)`, `(gateway)` or `(router)`), naming no
      address. An interface whose epoch began is unsettled until it has
      kept one fingerprint for `network_quiet` (500 ms) with a gateway, or
      `network_settle` (2 s) has passed since the first change that
      unsettled it, and never sooner than a gap after it last settled:
      `network_settle` after a change that came alone, doubling for each
      within it, up to four times `network_settle` (8 s), so a carrier
      flapping each second costs a take-over every 8 s. An address missing
      from a look has left only once still missing a look `network_quiet`
      or more later; a tentative one (duplicate address detection) is
      neither missing nor new. At most 64 interfaces with addresses
      (those with an address beyond their own link first, then those with
      only link-local ones), and 16 addresses each, are held. A socket whose interface's epoch ended, whose
      interface is gone, or whose address left closes at the look that
      sees it, silently: its gate closes first, so nothing more leaves it
      (not even quinn's close of a connection on it), then its endpoint and
      every connection on it; a connection to the relay over TCP from it
      is closed then and there with `SO_LINGER` 0, so one reset leaves its
      port, and one more in answer to each relay segment still in flight,
      each back to where that segment came from, and nothing else (the
      one thing a move sends that could link two networks, which the
      owner accepted). A direct path on it goes back to the
      relay at once. The place's connection to the relay goes out of the
      socket for the address the system reaches the relay from (over TCP
      from a TCP socket bound to that address too, dialed only to those
      of the relay's addresses the send rule holds toward from that
      socket, as its UDP is), and is taken over
      from another only when that socket closes, when the send rule fails
      for its pair (below), or when the relay stops answering: a change
      on one interface touches only that
      interface's sockets. A take-over waits for the interface of
      the address it goes from to settle, goes out of the current socket
      there, binding one if there is none, and is given up and made again
      from where the relay is reached then when that address changes; one
      for a relay that stopped answering goes out of a fresh socket at the
      same address, the old one carrying nothing more of the connection
      and kept only while connections dialed straight from it use it.
      Once a take-over is proved, the transport connection it replaced is
      closed (over TCP with `SO_LINGER` 0). A probe goes out of the current
      socket for the address the system reaches its destination from; a
      direct path's keepalives out of the socket its pong landed on, while
      it is open; a pong out of the socket its ping landed on, from the
      address it came to; and a connection dialed straight out of the
      socket that proved its path, which its ping left from, even when the
      place has taken another at that address since, and none at all once
      that socket is closed or the send rule fails for its pair (the move
      is refused and the connection stays where it was). What the place
      tells is read from its sockets: the one its connection to the relay
      was proved on first, with the address the relay sees it at before its
      own, then those bound on demand, then the eager ones in the binding
      order, at most 8, and only preferred addresses another machine could
      reach. A socket that can't be bound is tried again at the next look;
      one the relay needs and can't have is said in the machine's log, once,
      until one is. A send that fails as a network loses a datagram is lost;
      one that fails otherwise is said in the machine's log, once. **The
      send rule**: every flow at both
      ends (a connection to the relay, a direct path's keepalives, a
      connection dialed straight, a ping, a pong) goes on a pair of a local
      address and a destination, and only while the rule holds for it: the
      local address is still on the machine as the process's latest look
      found it (a dialer's socket's, on its interface in the socket's
      epoch); the route the system would use for new traffic to the
      destination leaves by that address's interface; and the route a
      packet from that address takes there leaves by that interface too,
      or never leaves the machine (Linux: `RTM_GETROUTE` with the source
      and the destination, a policy by source included; macOS: a lookup
      scoped to the address's interface). Another address of the interface
      being the one the system prefers fails nothing. It is evaluated at
      each look, off the async threads, for every pair each socket's pair
      filter holds, before anything acts on the look, and read without
      waiting between looks. A look the system doesn't answer a pair's
      route lookup at (it can't be asked, it times out, or macOS's answer
      is lost among the routing socket's other messages) decides nothing
      for that pair: it keeps its last answer, and one not held yet stays
      queued, so a lookup that fails never moves a flow. Every socket wrapper (each of a dialer's
      sockets, and the listener's one) has a pair filter: a transmit on a
      pair the rule failed for at the last look is discarded, whatever flow
      it belongs to, and one on a pair not held yet is discarded too and
      its pair queued, which asks for a look. A flow's starter (a first
      connection to the relay, a take-over, a reconnect, the listener's
      keeper) evaluates its pair before its first send, and while the rule
      fails for every pair toward the relay nothing goes toward it (said
      once in a place's log); the upkeep queues a ping's pair before the
      look it waits for, and a pong's pair is kept at both ends for
      `handshake_time` after it, so the straight connection that follows
      finds it held. A failing pair is cleared only when the rule holds for
      it again; a pair nothing has sent on for the idle time is forgotten
      (a pong's not before its `handshake_time`), and a filter holds at
      most 256, a new one waiting for room; forgotten, a pair isn't held,
      so nothing goes on it until a look evaluates it again. When the rule
      fails for a connection to the relay's pair it is taken over from the
      socket for where the system reaches the relay from now (over TCP
      closed at once first, with `SO_LINGER` 0), and a dialer's direct path
      whose pair fails is left at that look. At a listener, a transmit
      naming no source (a ping, a new connection to the relay's first
      packets) is given the address the system sends to its destination
      from, as the last look found, set through pktinfo; its own
      endpoint's transmits go by the filter only toward a destination the
      filter holds (a straight connection following a pong), every other
      connection made to its port going as it always did. A path whose
      pair fails at a listener is silenced there, its pongs and its
      straight connection's packets alike, and the dialer, hearing nothing,
      moves it back to the relay within `direct_quiet`; the listener's
      other pairs (its connection to the relay, its take-over, other
      paths) go on. A listener keeps its
      socket, the one it listens and tells its peers on, which its
      connection to the relay shares. Each of its connections to the
      relay sends only from the local address the relay's packets for it
      came to first, told apart by the connection ids in its own handshake
      packets (this end's are 8 bytes of its own; the relay's are never
      retired, as its ids have no lifetime and its migration is off), so
      the one left behind sends nothing from the new network and its ids
      are never seen there. Where the one sending now was heard (over TCP,
      its socket's own address) is the listener's relay source: once a
      look finds its interface in another epoch or gone, or its address
      left, the connection is taken over from the listener's one socket,
      over TCP closed at once first, as a place's is. A socket remembers
      16 such connections, and forgets the one that sent least recently
      first, never the one that carries the place. A take-over the relay refuses
      (the place is gone) ends the connection, and a listener comes back
      to its relay as after any loss of it.
    - **A relay that goes away** is silence to the connections
      through it, as a cut network is: not answering after 10 s, ended
      by the idle timeout, and the client dials again by every path. A
      relay stopped by SIGTERM or SIGINT closes its own connection with
      each machine first, so a machine
      knows at once that it lost its relay, rather than by its silence;
      the connections through it see silence still. A
      listener that is meant to be at its relay comes back to it by
      itself: it tries again 1 s after the relay is lost or can't be
      listened at, then after twice as long each time, up to 60 s, for
      as long as it is meant to be there (`relay_retry_first` and
      `relay_retry_most` in the timer table). The waits start again
      from 1 s only after a connection to the relay that lasted 30 s
      (`relay_stable`): a relay that takes a listener and drops it
      moments later is tried no faster than one that can't be reached.
      Its log says once that the relay was lost (`yori: lost the relay
      relay.example.org: trying again until it is back`) or, for one it
      was never at, that it can't be listened at (`yori: can't listen at
      the relay relay.example.org: …; trying again until it can`), and
      once that it is listening there again. A relay that holds its
      packets back (`Limiting`) is said in its log, once a minute at
      most.
    - **A dialer's place lasts while it is used**: one for each relay
      and key in a process, shared by every client the process makes (the
      app's, `yori`'s, a daemon's pairings), alive while a dial, a session
      or an attempt uses it. Its connection to the relay over (a take-over
      refused, the relay restarted), the dials on it end and the place makes
      a fresh connection after the same waits as a listener's (1 s doubling
      to 60 s, from the first again after one that lasted 30 s), from its
      socket for where the machine is now, for as long as it is used: a
      session gone direct goes on, and its move back through the relay
      dials on the place's fresh connection, waiting for it. The public
      address a machine tells is the one its relay said for the
      socket the connection to the relay is proved on now, and only
      while it is: none while a take-over is under way, none from a
      socket the place has moved off before the take-over from the new
      one is proved, none while the place makes a fresh connection.
    - **A listener that closes** still tells the machines it reached
      through the relay (its closes go out through the relay first, a
      restart's with code 3), waits for them, then leaves the relay; a
      daemon that stops or restarts in place waits for that too before it
      exits or execs, so its place is gone at once and the next daemon
      listens there at once. **A listener that goes to another relay,
      or whose relay is turned off,** first closes, with code 3, every
      connection that came through the old one and still goes by it, so
      each dialer takes the reconnect for a restarting daemon, and waits
      until each close has gone to the relay (at most `let_go_wait`)
      before it says `Leaving` there; one gone direct goes on. From the
      moment it is leaving, what it sends there goes on the stream, never
      lost, and `Leaving` in turn after it; the relay passes it on on the
      stream and tells the dialer `Ended` in turn after it, so the dialer
      reads the close first. A
      connection's packets that had come in datagrams by the time a
      control frame is read are read before it too, at both ends of a
      connection to a relay.
    - **Leaving a relay.** A machine that gives its place at a relay up
      on purpose says so (`Leaving`), so the relay forgets the place at once and a dial to the
      key finds nobody listening: a listener that leaves its relay (its
      relay turned off), goes to another, or closes, and a dialer's
      place whose last use is gone. A process that ends (`yori`, the
      app, a daemon that stops or restarts) gives every place its dials
      have at a relay up first, and waits for each relay to have read
      it, within the leave's bound. A machine that crashes, or loses its
      network, says nothing, and the relay keeps its place for its
      grace.
  - **Nothing listens there** (issues #170).
    A machine that is up, with no daemon bound to the port dialed (it
    crashed, was stopped, or Yori isn't installed there), answers each
    datagram with ICMP "port unreachable" (type 3 code 3; ICMPv6 type 1
    code 4). A dialer acts on that fact at once, where it used to learn
    it only by waiting out a timer:
    - **A dial** to that address fails as soon as the answer comes,
      not after the handshake's 10 s (`can't reach studio at dev:4710
      (nothing listens there); …`). It still counts as nothing having
      answered, as a dial that timed out does, so the app shows no error for
      it.
    - **A connection** is told so at once, and doesn't end on it: the
      answer isn't authenticated, so it is a hint, never the end of a
      connection whose peer TLS proved (the owner, 2026-11-14). Its
      client says the machine is **offline at once** ("offline · seen
      …") and dials it afresh beside the connection. What that dial
      finds decides, and nothing else:
      - **It is told the same at every address** ("port unreachable"
        again): the hint is borne out. The connection is ended, saying
        so (the transport's `Ended::NotRunning`: `nothing listens there
        any more: its daemon isn't running`), and the machine is dialed
        again with the growing wait, as after any end.
      - **It gets in, and reaches the daemon the connection reaches.**
        The daemon says which it is: the fresh connection subscribes
        from where the client's listing is, as every connection does,
        and a daemon that answers `Resumed` has those events, so it is
        the same one (a crash starts over; a planned restart carries
        them on, and closes its connections first). The hint was false:
        the fresh connection is closed and the old one kept, with
        everything attached on it, and the machine is online again.
      - **It gets in, and reaches another daemon** (one started since:
        it answers with a snapshot): the connection is to a daemon that
        is gone. The fresh one, already greeted and subscribed, takes
        its place; nothing is dialed a third time.
      - **Anything else** (silence for a handshake's time, a daemon that
        takes no connection now, another key, a name that doesn't
        resolve, no socket, a hello refused): nothing is known either
        way, and nothing is done. The connection is left to its own
        timers, as if nothing had been said, so a hint during a network
        outage never ends it sooner than they would.

      So a machine whose daemon crashed is offline, never "isn't
      answering", where it used to count as not answering after 10 s and
      end only at the 30 s idle timeout. The machine's answer comes to
      the next datagram the dialer sends: at the latest its next
      keepalive (5 s), at once when anything is typed or asked. Keys
      typed while a connection is in doubt are bounded as while its
      machine isn't answering (64 KiB). No timer is added, and nothing
      is decided by which of two things comes first. A command line
      connection of its own (`yori invite --on`, which waits up to an
      hour) follows the same rule, less the replacing: refused again, it
      ends; otherwise it is left to its timers.
    - **Only where the OS passes it on**: Linux, which queues the error
      for a socket that asks (`IP_RECVERR`, `IPV6_RECVERR`), read through
      a descriptor of the dialer's own (`crates/net/src/platform/icmp.rs`),
      and asked for only while that reader lives. Every other error
      queued (host or network unreachable, a datagram too big, "port
      unreachable" for another address) is read and dropped: none says
      the daemon dialed is gone. Asking changes what the transport sees
      of its socket too: each error is also returned once by the
      socket's next plain read or write, ahead of a datagram that waits.
      quinn 0.11 reads again after any error and its sends log one and
      go on, so nothing is lost; a test holds a quinn upgrade to that
      (`a_connection_goes_on_while_errors_for_another_address_arrive`). macOS and
      the BSDs tell only a *connected* UDP socket, and refuse a datagram
      that names its destination on one, which the transport's do; they
      have no error queue. So a dialer on a Mac hears nothing, and the
      timers decide there as before (read from XNU's `udp_ctlinput` and
      `udp_output`, not measured on a Mac).
    - **Only a dialer**, on the socket it dialed from. A daemon's
      listening socket is shared by every connection it took, and its
      clients' ports go with their processes: the daemon keeps its
      timers.
    - **A network that is cut says nothing**, so nothing changes for it:
      not answering after 10 s, the idle timeout, a handshake's 10 s. Nor
      for a firewall that drops; one that answers "port unreachable"
      itself (many do when they reject) reads as no daemon listening.
    - **Trust**: the error isn't authenticated, and forging it takes no
      place on the path. The kernel hands a socket any ICMP error that
      quotes a datagram from the socket's address and port, and what is
      acted on must also quote the address and port dialed. Those, and
      the dialer's own address, are known or guessable, so anyone who can
      send the dialer a packet, from anywhere, has only its source port
      to find: at most 65,536 forged packets (shown in review, with one
      packet for a known port). That is why it only ever *starts* a
      dial. Forged for a live connection, it makes the machine say
      offline until the fresh dial has said hello (a few round trips),
      and costs that one dial and hello; the connection is kept, since
      the daemon reached is the one it reaches, and nothing attached on
      it is touched. It never ends a connection by itself, and whoever
      repeats it repeats only that.
      Forged for a dial in progress, it fails that dial, which is tried
      again with the growing wait; a dial has proved nothing yet, and
      whoever can do this can as well be answered with silence. QUIC's
      own packets can't be forged so.
    - **A daemon restarting** (issue #186;
      version 31) stops listening before the next one listens, so a dial
      in between is refused at once (or, while the old daemon still
      holds the port, turned away as by one too busy), where it used to
      wait inside one handshake. So the daemon says what it is doing: on
      a handover and on a restart in place it closes every connection
      from another machine with close code 3, "restarting" (no text),
      where an exit closes them with code 0. A client that hears it
      (`Ended::Restarting`) says "connecting…" and dials again, at once
      and then after 250 ms, doubling; while nothing takes a connection
      there (nothing listens, nothing answers, or it is turned away for
      now, at one address at least: one that never worked, a name that
      doesn't resolve, changes nothing) it stays "connecting…" and never
      says "offline", for as long as a handshake may take (10 s) from
      when the connection closed. That is the wait a dial into the gap
      always had where the OS reports no refusal. At that moment, with
      no daemon back, the machine is offline, whether a dial is waiting,
      under way or just failed, and is dialed on with the growing wait
      as before. Only a restart is waited through: a daemon that stops,
      or crashes, leaves its machine offline at once. Anything the machine answers of itself (another key,
      another protocol, a key it doesn't trust) is said at once, as
      ever. A peer older than this reads code 3 as a plain close and
      does as it did. The codes: 0 nothing to say, 1 refused (a key not
      trusted), 2 turned away for now, 3 restarting.
  - **A daemon that starts again is felt at once** (D27: the daemon
    tells). One restarted without
    closing its connections (it crashed, or was killed) comes back on
    its port with nothing of them; each machine still sending on one is
    answered, by the daemon there now, with a QUIC stateless reset (RFC
    9000, 10.3), and its connection ends then (`Ended::Lost`, "reset by
    peer"), straight or gone direct, and is dialed again at once, never
    at its quiet time. An endpoint resets a connection it has no state
    for only when its own connection ids would have named it (they carry
    a check under a key of the endpoint's), with the token the other end
    was given for that id, made under the endpoint's reset key: a
    listener's endpoint makes both keys from its device key (HMAC-SHA256
    under its secret half, `"yori stateless reset key 1"` and `"yori
    connection id key 1"`), so they are the same after a restart and
    nobody else's. A machine's dialing endpoints keep quinn's random
    keys: none outlives its process at its port. A daemon that hands over
    closes its connections first, so no reset is ever sent for a
    connection another endpoint of the same key still has.
  - **The LAN**: while it listens, and `network.announce` allows,
    a daemon announces itself by mDNS as a `_yori._udp` service (mdns-sd),
    with the TXT properties `n` (its name), `fp` (its fingerprint's 16
    hex digits) and `t` (a live key code's 16-bit tag, as 4 hex
    digits), at its port; never for a daemon listening on loopback alone,
    which nobody on a LAN could reach. `Nearby` browses for 3 s;
    `WatchNearby` (version 30) browses for as long as the watch lasts,
    and tells each service as it resolves and as it is removed (A watch
    of the machines nearby, below). Every watch and browse under way
    shares one mDNS browse, which stops with the last. A record
    that doesn't read as one (a name that isn't one, a fingerprint that
    isn't 16 lower-case hex digits, port 0, a tag that isn't 4 hex digits)
    is ignored. The scenario harness gives its daemons a LAN of its own
    instead (`YORI_TEST_LAN`, an address on loopback; JSON datagrams
    `announce`, `withdraw`, `browse` and `nearby`, and `watch` and
    `unwatch`: a browse answered again, to where it came from, as soon as
    its answer changes), taken only by a daemon a test started
    (`YORI_TEST_STARTED`; one a person started ignores it and uses mDNS),
    and a daemon a test started with no `YORI_TEST_LAN` uses no LAN at
    all, so no test multicasts. `[network] lan = false` in `config.toml`
    turns the LAN off whatever else says (nothing announced, `Nearby`
    and `WatchNearby` refused: `lan = false` in config.toml), and every test daemon but the
    scenario harness's sets it; a `lan` that can't be read is off, and so
    is the LAN when `config.toml` itself can't be read or its `network`
    isn't a table (fail closed, as `listen`).

### The forward connection (`yori-forward/1`)

A forward (Forwards, above) is carried daemon to daemon on a QUIC
connection of its own, from the device that holds it to the machine:
never inside a connection on the client protocol, so what it carries
never waits behind a terminal's bytes, or theirs behind it.

- **Dialed as any dial to that machine**: at its addresses, raced with
  its home relay while this home has the relay on for it, offering
  `yori-forward/1` alone. One per machine, shared by every forward to
  it, dialed when a forward is opened or a TCP connection arrives and
  none is up. It never moves: when it ends (its network went, the
  machine's daemon restarted), its TCP connections end with it, and the
  next TCP connection dials a new one. The relay passes its packets as it
  passes every connection's.
- **Who is let in**: the key the handshake proved, as on `yori`, and then
  only an Owner of the machine; any other is closed with code 1 and
  `only an owner of this machine can open its ports`. One whose
  ownership is taken away while connected is closed the same way, at
  once, before the change that took it is answered.
- **Its transport**: its own loss recovery and congestion window, its
  controller chosen in one place at both ends
  (`yori_net::quic::forward::congestion`): the one that yields to the
  other connections on the path (A forward connection yields, above),
  whichever end sends, a download from the machine or an upload to it;
  receive windows of 16 MiB a stream and 64 MiB the
  connection, and at most 1024 streams open at once. A listener can't
  tell a forward connection from another before its handshake, so every
  connection it accepts allows 16 MiB a stream, and 4 MiB the
  connection until the machine lets a forward connection's key in,
  which raises it to 64 MiB: the one stream of a connection on `yori`,
  `yori-pair` or `yori-majors`, a stranger's included, holds at most
  4 MiB unread, as before forwards. Asking the other end for an
  acknowledgement after an outage (a `MAX_DATA` of one byte more, After
  an outage, above) leaves each connection's window as it is.
- **One bidirectional stream per TCP connection**, opened by the
  dialer. It starts with a frame, a 4-byte big-endian length and a
  `yori.forward.m1.Open { port }` (at most 64 bytes), naming a port from
  1 to 65535 on the machine's loopback. The machine connects to
  `127.0.0.1` and then `::1` at that port, never another address, and
  answers `Opened {}` in a frame of the same shape; then each side's
  stream carries the TCP connection's bytes as they are. A TCP
  half-close is the stream's finish, and a TCP reset the stream's reset,
  each way. A TCP connection given up before both ways finished (its
  forward stopped, the forward connection ended or closed) is reset at
  both ends, never finished, whatever it was waiting on.
- **A port refused**: the machine resets the stream at once, before any
  answer, with code 1 (nothing listens there: both addresses refused),
  2 (it couldn't be reached otherwise) or 3 (the frame couldn't be
  read, or named port 0); 0 is a TCP connection reset. The device then
  resets its TCP connection, so the program that opened it is refused at
  once.
- **What is recorded**: each end's log counts forward connections, the
  TCP connections each carried and their bytes, never an address, a
  port or what was carried.

## The pairing exchange (`yori-pair`)

Built (`crates/net`'s `pair`). Pairing and
joining with a key code run it on a `yori-pair` connection, so that a
man in the middle shows as two screens showing different codes. The
**dialer** is the TLS client, the **accepter** the TLS server; TLS has
already proved each side's device key to the other (Transports, above).

**Messages.** One bidirectional stream, opened by the dialer. Each message
is a frame of a big-endian `u32` length and at most 4096 bytes, exactly
one message with nothing left over, in the major the connection's name
settled: on `yori-pair/1` major 1's `PairMessage` envelope (`yori.pair.m1`
in `crates/net/proto`, a `oneof` of the messages below; one this release
doesn't know is refused), on `yori-pair` legacy's postcard `pair::Msg` at
version 3, as 0.1.1 says it. Anything else ends the connection: every
message that can't be read, by either side, at any step of pairing or of
joining, is refused saying why first. Each side waits at most
10 s for the other's next message (the people have 2 minutes to answer,
below):

| Message | From | Meaning |
|---|---|---|
| `Hello { purpose, name, user, addresses, capabilities }` | dialer, first | No version in major 1: the name settled the major, and `capabilities` names what the dialer can do in pairing beyond what major 1 began with (none yet), at most 16 names of at most 32 bytes each, a hello listing more or longer refused; legacy's has none. Legacy's carries `version`, which is 3, 0.1.1's (any other, from a release before it, is refused, saying the version the dialer speaks and that it is the one to update yori, `yori update`; 3 since the home relay added `HomeRelay`, the twelfth message, after joining's, and the let-in letter has each side name who let the other in: `Paired` and `Joined` carry it, and `LetInBy`, the thirteenth, comes right after `HomeRelay`). `purpose`: `Pair { both }` or `Join { tag }` (Joining with a key code, below). `name`, `user`: what the dialer calls itself and the user it runs as, labels for the other side to show. `addresses`: where it may be dialed back, possibly none. |
| `Welcome { name, user, addresses, capabilities }` | accepter | It goes ahead, saying the same of itself, its `capabilities` bounded as `Hello`'s. |
| `Commit(c)` | dialer | Step 2, below. |
| `Nonce(nA)` | accepter | Step 3. |
| `Reveal(nD)` | dialer | Step 4. |
| `Confirm(yes)` | either, once | Its person's answer to "does the other screen show the same code?", sent as soon as given. |
| `Paired { let_in_by }` | accepter | Both said yes and it recorded what was agreed. `let_in_by`: the device whose client opened the window (this machine's own key on its own socket, and from inside a terminal here, whoever started it), which the dialer's daemon keeps with the machine's record as who let it in, for every session. |
| `Salt(s)` | accepter, a join | The salt of the invite whose code has the tag `Hello` named (or a stand-in). |
| `Proof(p)` | dialer, a join | Its proof that it knows the code, bound to this TLS session. |
| `Joined { session, session_name, role, let_in_by }` | accepter, a join | Both said yes and it recorded the dialer as a member of `session` with `role` (`Viewer` or `Editor`). `let_in_by`: the device whose connection said yes (`ConfirmJoin`; this machine's own key on its own socket, and from inside a terminal here, whoever started it), which the joiner hands its daemon with the machine's record (`MachineAdd`), kept for that session. |
| `Refused(why)` | either | It stops, saying why; nothing is recorded. |
| `HomeRelay(relay)` | a pairing's dialer, right after `Hello`; the accepter, right after `Welcome` | Its home relay, as a relay is written (`relay.example.org:8443`), or none when it uses none. What the other side records for the machine, so it can be dialed through its relay; it decides nothing about who is let in. A join's dialer sends none (it is never dialed back). |
| `LetInBy(key)` | dialer, `both` alone | Right after its `HomeRelay` (`Hello`, `HomeRelay`, then this): the device that asked for the dial (the client whose `PairDial` started it, a remote owner's client included, or this machine's own key on its own socket), which lets the accepter in there. The accepter keeps it with the dialer's record once both people said yes. |

**The exchange** (steps 1 to 5), where `D` and `A` are the dialer's and
the accepter's Ed25519 keys (32 bytes each, as TLS proved them), `‖`
concatenation, `0` one zero byte, and `H` SHA-256:

1. Both export 32 bytes `E` from the TLS session (RFC 8446 section 7.5:
   label `EXPORTER-yori-pair`, empty context). The two ends of one session
   get the same `E`; any other session gets another.
2. The dialer draws a fresh 32-byte random `nD` and sends `Commit(c)`,
   `c = H("yori pairing commitment" ‖ 0 ‖ D ‖ A ‖ E ‖ nD)`.
3. The accepter draws a fresh 32-byte random `nA` and sends `Nonce(nA)`.
4. The dialer sends `Reveal(nD)`. The accepter computes `c` again from
   what it knows; if it differs, it sends `Refused` and stops.
5. Both compute `h = H("yori pairing code" ‖ 0 ‖ D ‖ A ‖ E ‖ nD ‖ nA)`,
   read its first 8 bytes as a big-endian `u64`, and show that number
   modulo 1 000 000 as six digits, `482 · 913`.

Every field is fixed-length, so the hashed bytes read only one way, and both
sides hash the keys in the same order (dialer first). The dialer is bound
to `nD` before it learns `nA`, and the accepter picks `nA` without knowing
`nD`: neither side, nor anyone between them, can steer the code. A man in
the middle holds two TLS sessions with two exported values (and his own key
in each): passing messages on is caught at step 4 (the commitment names the
other session), and running the exchange himself with each side gives two
codes that agree one time in a million. A commitment recorded in one
session never matches in another (replay), the two sides send different
messages so neither's can be reflected as the other's, and a session whose
two keys are the same key is refused (a machine never pairs with itself).

Fixed vector (`pair::tests`): `D` and `A` the Ed25519 public keys of the
seeds `[1; 32]` and `[2; 32]`, `E = [3; 32]`, `nD = [4; 32]`, `nA =
[5; 32]` give the code `305 · 173`.

**The confirmation**. Both people are asked whether the other screen
shows the same code; each side sends its person's answer (`Confirm`) at
once, and tells its person when the other side said yes first. Either no
refuses on both sides (`the codes didn't match: nothing was paired`), and
nothing is recorded. When both said yes the accepter records the dialer,
then sends `Paired`. With the dialer it records whether it came through
this machine's relay (`through_relay`: it reaches the machine so from
then on); the dialer records the accepter's home relay with the machine,
dialed through it from then on if the pairing went through it (a `y1:`
address) and kept off if it went to an address. With `both`, each
records the other the other way round by the same rule. **Only the accepter decides the time**, since it is
the side that records: its people have 2 minutes from when its code was
shown (a code reaches its client within 10 s or the attempt ends), and when
they are up it sends `Refused` (`the codes weren't confirmed in time:
nothing was paired`). The dialer gives its own person 2 minutes too, but
once it has sent its yes it never gives up on its own: it waits for the
accepter's word (`Confirm`, then `Paired` or `Refused`) for 2 minutes and
10 s more, and if none comes, or the connection ends meanwhile, it says it
doesn't know (`the other machine never said whether it paired (…): check
`yori trust ls` on it`), never that nothing was paired, since the accepter
may have recorded it.

**Peer text.** Everything the other side says that is shown or logged (a
`Refused` reason, the name and user in `Hello` and `Welcome`, a QUIC close
reason, a `LetInNoMore` reason) is made safe first, where it comes in (`yori_net::name::peer_text`): every control
character (C0, DEL, C1) and every bidirectional override or isolate
(U+202A to U+202E, U+2066 to U+2069) becomes a space, and it is cut at
200 characters, so nothing a peer sends can drive a terminal (an escape
sequence, a clipboard write) or forge a log line.

The nonces, `E` and the code are secrets: their `Debug` and
`Display` print `[secret]`, and a code is shown only to the person
comparing it, never logged.

### Joining with a key code

Built (`crates/net`'s `code` and `join`,
the daemon's `invites`). A key code is three words from `crates/net/words.txt`
(1024 short, common, distinct English words written for Yori, none a prefix of
another) and two digits, `otter-lamp-49-river`: about 36.6 bits, typed in any
case with `-` or spaces. Each invite has a random 16-byte salt `S` and
its code's 16-bit tag `T` (the first 2 bytes of `H("yori key code tag" ‖ 0
‖ code)`; no two live invites share one), and the daemon keeps the code's
**verifier** `V = H("yori key code" ‖ 0 ‖ S ‖ code)` (`code` as
`otter-lamp-49-river`), never the code. `V` is as sensitive as the code
(it is enough to make a proof): it is only in `trust.json` (0600), and
only while its invite is live: taken away with the invite when it expires,
or, if it expired while no daemon ran, when the daemon next starts, before
anything reads the store (the log says how many went). The joiner never
sends the code:

1. It dials the address it was given (`yori join <code> --at <address>`;
   a `y1:` address is dialed through its relay, expecting its key), or,
   without one, the machines announcing `T` on the LAN (a daemon
   announces, in its LAN record's tag, the tag of the live invite someone
   waits on, and none while nobody waits; said
   before `Inviting` or the waiting `InviteWait` is answered, so a join
   typed as soon as the code is shown finds it), on
   `yori-pair`. Each machine announcing `T` is tried in turn, its key held
   to the fingerprint it announced; when there are several, `yori join`
   lists them first, and one refusing the code (`that key code doesn't
   open anything here: …`) passes to the next (`studio (4f2c…a91e)
   doesn't have that key code: trying the next`), for at most 2 minutes in
   all (then it says to give `--at`). With `--at` it accepts
   whatever key answers (it can't know the inviting machine's). It sends `Hello` with `Join { tag: T }`, the name it
   offers, and a blank `user` (no user's name is sent either way before
   both people have confirmed). Anyone on the LAN can announce any tag and
   answer as the inviter: the code is then revealed to them (below), and
   the six digits both people compare keep them out. Everything from the
   stream opening to the join being taken (step 3) has one 10 s budget,
   and the exchange after it 10 s of its own.
2. After the guessing check below, the accepter answers `Salt(S)`, that
   invite's salt, or one that stands in for it, the same each time for a
   tag no live invite's code has (made from a secret kept in `trust.json`,
   so the same after a restart too). A salt sent with no proof back counts
   as a wrong code. The joiner sends `Proof(p)`, `p = H("yori
   key code proof" ‖ 0 ‖ X ‖ V)`, where `X` is 32 bytes exported from this
   TLS session under `EXPORTER-yori-join`, so it can't be replayed on
   another connection. **Whoever the joiner reaches can test codes against
   `p` offline** (it holds `X` and `S`; about 36.6 bits take minutes): treat
   a key code as revealed to whoever answers the join. What keeps someone
   who learned it out is step 4, the six digits both people compare; and an
   invite is short-lived and lets one join in.
3. The accepter checks the proof in constant time (against a stand-in when
   no invite has the tag). A code that is wrong, expired, used up or taken
   away gets one `Refused`: `that key
   code doesn't open anything here: it is mistyped, it expired (…), it
   was used already or taken away: ask whoever invited you for a new
   one` (at most 200 characters, all a peer's text may be), so a refusal tells a guesser nothing, and nothing is
   recorded. A machine with no live invite reads nothing of a `yori-pair`
   connection: with no pairing window open it is refused at once (`nobody
   is pairing with this machine now: …`), and a window refuses a `Join`
   (`this is a pairing window: …`); the joiner tells its person either as
   that wrong-code refusal, never as a pairing. After a wrong code, that
   address (an IPv6 one by its /64) must wait 10 s before its
   next try (`a wrong key code was tried from your address just now: try
   again in 9 s`), and past 10 wrong codes a minute from anyone the
   machine takes no join for the rest of that minute. The check is taken
   before the salt is sent and reserved in the same step, so joins at once
   from one address get one try between them (`another join from your
   address is being checked`). A right code is refused when nobody waits
   to confirm it (`nobody is there to let you in`), or while another join
   with it is under way. Otherwise it takes one of the invite's three joins,
   written down before anything more is sent, and never given back however
   the join ends: the dialer can work out
   the digits during the exchange, before it finishes it. A join that can't
   be written down, or with none left, is refused.
4. Otherwise the accepter sends `Welcome` (its name, a blank `user`) and
   `HomeRelay` (its home relay, or none), the exchange runs (above), and
   each screen shows six digits.
   The inviter's waiting connection is sent `JoinAsked` with the digits;
   the joiner's person is asked too. Both answers cross as `Confirm`, and
   both must be yes (both people confirm). As in pairing, **only the
   accepter decides the time**: it gives the people 2 minutes from when the
   inviter is asked; the joiner, once it has said yes, waits for the
   accepter's word (its 2 minutes and 10 s more) and never gives up on its
   own, so the two never disagree. If the invite stops letting anyone in
   while the join is under way (taken away, expired, revoked by failed
   joins, or its session ended), or the inviter stops waiting, the
   accepter gives no answer: the joiner is refused saying how
   (`whoever invited you took the invite away`, `the invite expired`,
   `the invite was revoked after 3 joins with it failed`, `the session
   you were invited to ended`, then `: ask whoever invited you for a new
   one`; `nobody is there to let you in: whoever invited you stopped
   waiting`), never that the codes didn't match. The join it took
   stays taken. A join keeps the machine listening (and at its
   relay, when it came through it) from its `Hello` until its
   connection is closed, so its last word reaches it though the invite
   was the machine's only reason to listen (#232). Once both have said yes, anything but
   `Joined` or `Refused` (no word, the connection ending, another message)
   leaves it unable to know whether it joined, and it says so, never
   suggesting joining again: `the machine never said whether you joined
   (…): ask whoever invited you whether you are listed in their `yori
   trust ls`; if you are, add the machine with `yori machines add`, or ask
   them for a new invite`.
   Names and text the other side sent are shown and logged made safe
   (`peer_text`: no control characters or bidi overrides and isolates), and
   a name offered is made one as pairing makes one (`clean_name`).
5. The accepter records the dialer's key as a member with the invite's role
   in its session (named as the dialer offered, made unique), uses the
   invite up, and sends `Joined`; the waiting connection is sent
   `JoinEnded { LetIn }` and then `InviteOver { Used { by } }`, and every
   Owner's subscription `AccessChanged`. A no, or no answer in
   time, records nothing, and the join stays taken: once the third wasn't
   let in, the invite goes. The joiner's home then records the machine (`MachineAdd` with
   `gives: Sessions`; joined at a `y1:` address, the relay's
   `MachineAdd`, with no address and its relay on; joined at an address,
   its home relay is kept too, off). A member who joined through the
   relay is recorded as reaching the machine through it
   (`through_relay`) in the same write that uses the invite, so the
   machine stays at its relay for them: an invite for anywhere may have
   been its only reason to be there, and it is still there to send
   `Joined`.

Invites are records in `trust.json`, nothing signed: they survive a
restart (`InviteWait` waits on one again), expire by the wall clock (taken
away when they expire, so a machine with nobody else to let in stops
listening), and a session removed takes its invites, and its members'
roles there, with it, when it goes and again when the daemon next
starts. The code, its verifier and the proof are secrets: never logged;
invites are named by id (`#9e3779b97f4a7c15`). Names a peer offers are shown
without control characters or bidirectional overrides and isolates (U+202A
to U+202E, U+2066 to U+2069).

## Still to come

Settled on 2026-11-04, and built after M3.

- **exec, files, put on another machine**: built over QUIC (`yori exec
  --on`); S-026…S-028's step on another machine came with M4.
- **Compression**, if mobile bandwidth needs it, comes first as
  compression per channel, not a different screen model: every client
  still runs libghostty-vt and is sent bytes.

## Rules for changing the protocol

- Every message type has a round-trip test in `crates/proto`, and the
  frame decoder has property tests (`crates/proto/tests/frames.rs`).
- Adding an enum variant or a field is incompatible with postcard (fields are
  positional). Bump `PROTOCOL_VERSION` for any change, and append: new
  variants at the end of their enums, new fields at the end of their
  types. **No version from 0.1.1 on keeps a client from a daemon**: a
  daemon lets in a legacy hello of 0.1.1's version and refuses any older
  one (The handshake, above), and a message it
  can't read is answered with an `Error` (no id) on its channel, the
  connection kept; a client passes over a message it can't read. What two
  versions share works, and what they don't fails alone: a feature is used
  only where the daemon's capabilities list it. A daemon from before this
  rule refuses another version, saying the one it speaks (`protocol 39 is
  not supported (this daemon speaks 16)`, `proto::speaks`): it is older
  than 0.1.1, which this release doesn't speak to, and the client crate and
  `yori` dialing another machine say so, naming the side to update (`it
  runs a Yori older than 0.1.1 (protocol 16), and this Yori speaks to 0.1.1
  and later: update Yori there`). This machine's own daemon of that age
  can't hand over to this release: the client crate says `the running
  daemon is older than 0.1.1 and can't hand its terminals over to this
  one: stop it (its terminals end with it), and it starts again as this
  one`, and `yori` alike, of itself (`… over to this build …`), its
  `yori restart` exiting with 3. The
  handshake (`Hello` and the greeting) never changes.
- **A field appended to a type every version reads went in the other
  side's shape** (made general in version 20, until 0.1.1): each such
  field carried the version that added it, and was left out of what was
  written for, and not read from, a peer of an older version. They
  were: `Present::looking` (16), `Present::asking`
  (18), from 20 `Present::you` and `ask_order`, `MemberInfo::you`,
  `SessionInfo::role`, from 22
  `Attached::terminal_id`, from 23 (`AGENT_LIST_SINCE`)
  `TerminalInfo::started_by` and `agent`, from 24 (`SEEN_SINCE`)
  `AgentInfo::seen`, from 25 (`ORCHESTRATE_SINCE`)
  `TerminalInfo::parent`, `AgentInfo::asked_at` and `moved_since_asked`,
  from 26 (`SHARED_SINCE`) `SessionInfo::shared`, from 35
  (`WORKTREE_SIZES_SINCE`) `Worktree::size`, from 37
  (`CONVERSATION_SINCE`) `TerminalInfo::conversation`,
  `Happened::TerminalStarted`'s `conversation` and `folder`, and the first
  fields appended to client messages, `Create`'s and `Start`'s
  `conversation`; and the fields of who may connect, the machines this
  home dials, relays, invites and pairing that versions 20 to 39
  appended. None is shaped any more: this release speaks legacy to 0.1.1
  alone, whose peers speak 39, so every field is always written and
  read; what isn't
  sent is read as its default (false, none). A client knows its daemon's version
  as the one it said hello in, or, when a daemon lets a newer hello in,
  as the one its capabilities show (`proto::daemon_version`: 38 without
  `"chat"`, 37 without `"relay"`, 35 without `"conversation"`, 34 without
  `"worktree-sizes"`, 33 without
  `"worktrees"`, 31 without
  `"release"`, 30 without
  `"restarting"`, 29 without
  `"nearby-pushed"`, 28 without
  `"reach-kind"`, 27 without `"machine-seen"`, 26 without `"private-move"`, 25 without
  `"shared"`, 24 without
  `"orchestrate"`, 23 without `"seen"`, 22 without
  `"agent-list"`, 21 without `"session-history"`, 20 without
  `"agent-status"`, 19 without `"control-news"`, 18 without `"roles"`, 17 without `"asks"`). The proto
  tests check every daemon message as versions 15, 17, 19, 21, 22, 23,
  24, 25, 26, 27, 28, the one before the current and the current version read it, and pin the bytes of 19 to 28 both ways. A version
  numbered when it merges is written in one constant (as
  `AGENT_LIST_SINCE` and `HISTORY_SINCE`), which its shape, its capability's reading and
  `PROTOCOL_VERSION` all use, and its tests name it, not its number, so a
  renumber is one edit. A message added in a version is never sent to an older peer:
  each is kept from it where it is made (the words it always had in its
  place, or nothing), and the daemon's writer drops one that would be,
  as a last guard (`ServerMsg::since`, `Change::since`). A field appended
  to another type from now on joins them, or goes in a message of its
  own.
- The holder protocol follows its own rule: within major 1 a later
  release only adds `oneof` cases and fields, sending one only to a peer
  whose hello names it; anything else is a new major, which a holder's
  `.major` file and its terminals' records say. Legacy's generation 1 is
  frozen at revision 9; any other generation is never spoken to.
- **Restarting a daemon of 0.1.1**. `yori restart` asks a daemon that
  doesn't answer the preamble in this version's own restart messages,
  as 0.1.1 reads them; so does `yori restart`'s wait after a restart in
  place that failed, when the daemon carries on as the build it was. One
  older than 0.1.1 refuses the hello and is left running (A daemon older
  than 0.1.1, above). So **the greeting (`Welcome`, a refusal), `Status`,
  `LegacyHandover`, `LegacyHandoverInPlace`, their answers (`Status` with
  its `DaemonStatus` and `LimitsStatus`, `HandoverOk`,
  `HandingOverInPlace`), `Done` and `Error`, and every type inside them
  (`BuildInfo`, `HolderInfo`, `ProcessCap`, …), never change in legacy:
  not a variant's number, not a field.** `crates/proto`'s tests pin those
  frames byte for byte as 0.1.1 encodes them (`RESTART_GOLDEN`) and their
  variant numbers, so a change to any of them fails there.
- New behaviour that older peers can ignore goes behind a capability string.
  One exception so far keeps version 8:
  `HandoverInPlace` and `HandingOverInPlace`, and only on these
  conditions, which any other exception must meet too: the request is
  local only (Owner of the machine on the local socket; refused over the
  network, where the grant can't be the machine's), it is sent only to a
  daemon whose `Welcome` lists the capability (`"in-place"`), both
  variants are appended at the end of their enums (no other variant's
  number moves), and the answer goes only to that request, so no version 8
  peer that lacks them ever reads either. Bumping the version would have
  left `yori restart` unable to ask a version 8 daemon to hand over at
  all. Like every number here, it goes
  when the protocol is reset to version 1 before the first release.
- Every capability is in the capability registry,
  `crates/proto/capabilities.toml`, once, with the protocol it belongs to
  and the release it came in; code names it by its generated constant
  (`yori_proto::capability`, whose `CLIENT_PROTOCOL` is the list a daemon
  sends, `CAPABILITIES`), and `just check` refuses removing one within a
  major ([engineering/schemas.md](engineering/schemas.md)).
- Never put authorisation in the protocol. Roles come from the transport.
- Document every message here, in the same PR.

## Microphone pass-through (`"mic"`, major 1)

Capability `"mic"` (release `0.1.46`, envelope block `560..609`,
`yori/client/m1/mic.proto`): lets an Owner or driving Editor pass live
microphone audio into a `mic_ready` Linux terminal over a dedicated
`yori-mic/1` QUIC connection (or local channel frames on Unix sockets).

- **Terminal channel messages (`ClientMsg` / `ServerMsg`):**
  - `MicStart { id, start }` (560): request to stream Opus CBR (48 kHz mono,
    20 ms, 24 kbit/s, DTX off) into the attached terminal. Refused for
    Viewers, in-terminal callers (`MadeFrom::Terminal`), terminals with
    `mic_ready == false`, or terminals driven by another person (never
    silently steals driving). Reply `MicStarted { id, started }` (560)
    carries `stream_id`, a 32-byte `token`, `control_generation`,
    `alsa_pulse_plugin`, and `shared_machine_editors`.
  - `MicStop { id }` (561): stop passing the microphone on this channel.
    Reply `Done`.
  - `MicAudio { stream_id, seq, payload }` (562): Opus frame (≤ 1188 bytes)
    on a local Unix socket or in-process channel.
  - `MicStopped { reason }` (561): daemon revoked the active stream
    (`ControlMoved`, `RoleChanged`, `TakenOver`, `TerminalEnded`,
    `HelperUnavailable`, `StreamLost`).
  - `MicRecording { recording }` (562): live notice when `yori mic` reports
    at least one uncorked capture stream open on the terminal.
- **Presence, listing, and history (behind `"mic"`):**
  - `Present::mic` (11): which connection currently holds the live mic.
  - `TerminalInfo::mic_ready` (19): whether the terminal was spawned with
    Yori's virtual microphone environment (`PULSE_SERVER` / `ALSA_CONFIG_PATH`).
  - `Happened::MicUsed { terminal, address, by, times, last }` (19):
    coalesced metadata-only session history entry (30 s window per terminal
    and person, gated to clients advertising `"mic"`).
- **Dedicated audio transport (`yori-mic/1`):**
  - Separate QUIC ALPN `yori-mic/1` with its own per-key connection pool
    (2 per key, 32 total) and 64 KiB datagram buffers.
  - After handshake, the client opens one bidirectional stream within 5 s
    to send `MicAttach { stream_id, token }` (40 bytes) and receive a 1-byte
    acknowledgement; one warm connection per machine may re-attach across
    terminals without a new QUIC handshake.
  - Encoded Opus frames travel as unreliable QUIC datagrams
    `[stream_id: u64 LE][seq: u32 LE][opus_payload]` (≤ 1200 bytes total);
    frames older than 100 ms are dropped rather than queued.

## Setting up a machine (`"setup"`, major 1)

Capability `"setup"` (release `0.2.2`, envelope block `660..709`,
`yori/client/m1/setup.proto`): what Yori may set up on a machine once an owner
of it agrees ([designs/setup-steps.md](designs/setup-steps.md)). Only for an
owner of the machine, local or over the network; anyone else gets
`NotAllowed`, and so does a client that doesn't list it. A client sends none
of it to a daemon that doesn't.

- `WatchSetup` (660): answered `SetupSteps` (660), which is told again, with
  id 0, at each change until the connection ends. Sent again, the daemon looks
  again at what is installed.
- `PlanSetup { step, environment }` (661): what a yes would do, changing
  nothing. Answered `SetupPlan { parts, revision, left_alone, also }` (661):
  each part's file and the exact text Yori writes there (`adds`), the items with
  a part it would leave as it is, and why, and the parts it adds by itself soon
  after (`also`), where the login shell has them elsewhere than `environment`
  does. Never anything that is in a file
  now. An unknown step is `NotFound`.
- `AnswerSetup { answers, environment }` (662): each answer names its step and
  the revision the person was shown. `Done` once all are kept, together; the
  work goes on, and `SetupSteps` tells how. If one is of a revision that isn't
  the daemon's, `SetupStepChanged` (662), and none is kept.
- `environment`: the caller's own `PATH` and the variables that move agents'
  settings, at most 32 KiB each. It belongs to the request it came with: the
  daemon runs those answers, or that plan, with it and nothing else. Heeded
  only from a client on the daemon's machine, and ignored from any other.

A standing or a reason a later daemon tells reads as unknown, never as an
error. `SETUP_REASON_ADD_TO_PATH` (7) carries the shell `PATH` line for the
optional `command` setup step when `~/.local/bin` is not yet on the login
shell's `PATH`. The client crate makes every text safe to show as it comes in.
