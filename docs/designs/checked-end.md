# Design T5q.1: the checked end, and who ended or removed a terminal

Gate: [M5q](../gates/M5q.md) (Q1 to Q4; Open during build T5q.1-1 to
T5q.1-5; Changes to locked answers, Q1) · Status: **Reviewed** (2026-12-11)

Today a client works out "nobody else is on it" from its own copy of the
listing and sends an unconditional `Kill`: someone who starts watching in
between has their terminal ended with no question. This task has the
daemon decide it at the moment of ending (`EndChecked`, refused as
`Watched`), and has everyone who may see a terminal told who ended it
(`ended_by` on its exited state, `by` on the history's `TerminalEnded`)
and who removed it (`by` on `Change::TerminalRemoved`). Behind the
capability `checked-end`. The app's part (asking, closing a watched pane)
is the app's gate, on this task's published crates.

## Promises

1. **The daemon decides, at once.** `EndChecked { terminal, others }`
   ends the terminal's program only if everyone who watches or drives it
   at that moment is named in `others`, but the caller's own connection.
   The check, the note of who ended it and the end sent to its holder are
   one step under the terminal's lock, so no attach lands between them:
   someone who attaches after it was sent was not on it when it was
   decided.
2. **Who is counted** (the owner's answer to the app gate's Q2, "your
   other devices count", 2026-12-11; Changes to locked answers): another
   person is one entry, as D26 counts people (this machine's owners, every
   connection of the machine's grant, as one; a member by their key, named
   by its fingerprint); each of the caller's own **other** connections is
   an entry of its own, named by its connection (the listing's member id),
   never by its device. A connection that proved no key and isn't the
   owners' is an entry of its own too (none is made today). The driver is
   always a watcher. Naming someone who isn't on it changes nothing.
3. **Refused, nothing ends, everyone named.** Anyone not named: refused
   with `Watched { people }`, naming everyone it counted, each once, in
   the listing's order of members (by member id), and the program is not
   touched. The refusal is sent only after the caller's subscription has
   been sent the listing as it was when it was decided, so a client's list
   already has everyone it names.
4. **The listing says how to name each member.** Every `MemberInfo` sent
   carries, for the connection it is sent to, the entry an end counts it
   as (`counted_as`: its id and name, as `Watched` would give them) and whether it
   is that very connection (`this_connection`). So a client takes
   `others` from the listing with no rule of its own, and gets exactly the
   entries, and order, `Watched` would.
5. **Permissions as for `Kill`, refused as values.** An Owner ends any
   terminal, an Editor only the ones they started, a Viewer none. Refusals
   are values, never words: `NotFound` (no single terminal this
   connection may see at that address), `NotAllowed`, `Ended` (its
   program has already ended), `Unreachable` (its holder isn't answering
   or is being reached again, or the daemon is handing over). Permission
   comes before anyone on it is looked at.
6. **A new message, never a field on `Kill`.** A daemon without
   `checked-end` answers it `Unsupported` and ends nothing; heard in legacy
   it is refused, nothing ended. `Kill`, `KillAll` and `yori kill` end
   unconditionally as before (Q2, Q4), with one change shared by every
   end: refused once a hand-over is claimed, as transfers are.
7. **The client crate never sends `EndChecked` to a daemon that doesn't
   list `checked-end`**, and says so as a value (`NotChecked`), sending
   nothing and never falling back to `Kill` (Q2). It answers `Ended` on the
   daemon's `Done`, and `Watched` only once its list has the listing the
   refusal was decided on.
8. **Who ended it is told.** A terminal whose program ended after a
   person's end (`EndChecked`, `Kill`, `KillAll`) was sent to the holder it
   is linked to is listed exited with `ended_by` naming them; a helper
   ended because its parent's program ended is listed ended by whoever
   ended the parent, unless someone had ended it first (Open during build
   T5q.1-4), and only once the parent exited: one that was lost names
   nobody, as how it ended isn't known. If two people end it before the
   program has gone, the first is named. An end sent on a holder link that broke before the program
   ended is forgotten once the terminal is reached on a new link and still
   runs. A program that ended by itself is listed with none. The ender is
   kept in the terminal's record and, once it exited, in its sessions
   entry: it survives a planned restart, and a crash or reboot after those
   writes (How it fails says what a crash before them loses).
9. **Owners' devices stay the owners'.** `ended_by` and `TerminalRemoved`'s
   `by` name the device (its name and fingerprint) only to subscriptions
   of the machine's owners; a member is told the owners as this machine's
   name, with no fingerprint, as sharing-and-security.md promises. Each
   carries `you` (the receiver's own person) and `this_device` (the
   receiver's own device: this machine's socket, or the same key).
10. **The session history says who ended it:** `TerminalEnded` carries
    `by` (as every history entry names people), none when its program
    ended by itself, with words "alice ended api/2 (exit 129)", "alice
    ended api/2" for a signal (Open during build T5q.1-5).
11. **Who removed it is told**, `by` on `Change::TerminalRemoved`: the
    person whose `Remove` took it off the list (and its helpers with it);
    none when the daemon removed it. A removal that leaves its session
    with no terminals is told `TerminalRemoved` first, then
    `SessionRemoved` (Open during build T5q.1-1).
12. **An older peer of major 1 is served as today**: a 0.1.3 client never
    sends `EndChecked` and skips the new fields; a 0.1.3 daemon sends none
    of them and the client crate reads none as "not said". A 0.1.1
    (legacy) client's bytes are unchanged.

## State

| Who | What | Where | Written | Forgotten | Bound |
|---|---|---|---|---|---|
| Daemon | A running terminal's ender: who (this machine's socket, or a key), their name here, and the holder link it was sent on | the terminal's state (memory), and its record in the in-memory records, then `state/terminals.state` (`ending_by`) | under the terminal's lock, record first, before the end is sent; the file in the background | when its program has ended (moved to its exited state); when it is reached on another link and still runs | one per running terminal |
| Daemon | An exited terminal's ender | the terminal's state, and its entry in `state/sessions.state` (`ExitedEntry.ended_by`) | with the exit, as the exit is written today | when the terminal is removed | one per exited terminal (at most 32 per session) |
| Daemon | The ender as each subscriber is told it | the event log's facts of the terminal (`TerminalFacts::ender`: person, device, name, fingerprint) | with each listing of it | with its facts | one per listed terminal |
| Daemon | Who removed a terminal, until its removal's event is made | the event log, by terminal id (the event then carries it, kept as every event is) | by the session, as it lets the terminal go, only if it was there to remove | when the listing without it is diffed, in the same call | one per removal under way: none once it returns |
| Daemon | This machine's name, to name the owners to members | the event log | at start | never | one string |
| Daemon | `by` on the history's `TerminalEnded` | the session's history file | as entries are written today | with the history | one per end |
| Client crate | `ended_by`, `counted_as`, `this_connection` in the listing; removal news | the session list (watch); a broadcast of removals | as events apply | the list: with the terminal; the news: once read, or lagged | the broadcast's capacity |

`EndChecked` and its check keep no state. Who an ender is shown as comes
from its recorded identity by the starter's rule (`Daemon::starter_shown`):
this machine's socket and keys trusted as its devices are the owners; any
other key is that member, named by the name it had here then.

## Messages

All in major 1, additions only. The capability `checked-end` is
registered in `crates/proto/capabilities.toml` with the next release
(`client`), listed by the daemon's welcome as every registered one is,
and among the client crate's `CAPABILITIES_READ`.

**`people.proto`, new:**

```proto
// How an end names someone on a terminal: another person, as the daemon
// counts people (D26), or one connection.
message PersonId {
  oneof who {
    // This machine's owners, one person.
    Owners owners = 1;
    // A member, by their key's fingerprint: 8 bytes.
    bytes member = 2;
    // One connection, by its member id: each of the caller's own other
    // connections, and any connection that proved no key and isn't the
    // owners'.
    uint64 connection = 3;
  }

  message Owners {}
}

// Someone on a terminal as an end names them, and what to call them: the
// owners by this machine's name; a member by the name the listing gives
// them; a connection by its device's name in the trust store, or this
// machine's name for its own socket.
message Watcher {
  PersonId id = 1;
  string name = 2;
}
```

`Person` gains `bool this_device = 4`: the receiver's own device.

**`sessions.proto`, `MemberInfo`:** `Watcher counted_as = 8`, whom an
end from the receiving connection counts that member as, and what it
calls them (the receiver itself is counted as a connection too), and
`bool this_connection = 9`, the receiving connection itself. Both are
worked out for each connection they are sent to, as `you` is.

**`terminals.proto`, a new request** (`ToDaemon`, sessions-and-terminals
block, next free number):

```proto
// End a terminal's program only if everyone on it but this connection is
// in `others`: answered `Done` once it is asked to end, or refused (as a
// value), nothing ended. Permissions as for `Kill`.
message EndChecked {
  string terminal = 1;
  repeated PersonId others = 2;
}
```

Read with its checks: at most `MAX_OTHERS` (256) entries, refused alone
past it (`RequestRefused`); a `member` that isn't 8 bytes, or an entry
with no case, refuses the message.

**`answers.proto`, `Refusal` cases:** `Watched watched = 10` (`message
Watched { repeated Watcher people = 1; }`), and `Nothing unreachable = 12` (11 is T5q.3's `NotThere`).

**`terminals.proto`, `TerminalState.Exited`:** `Person ended_by = 2`.
**`sessions.proto`, `Change.TerminalRemoved`:** `Person by = 3`.
**`history.proto`, `TerminalEnded`:** `Person by = 4`.

**Files** (`crates/daemon/proto/yori/files/m1/`), optional fields, so no
format changes and an older release keeps them unread. The ender's device
is each file's existing `Starter` message (this machine, a key, or one
nobody can name), and their name beside it: `sessions.proto`
`ExitedEntry`: `Starter ended_by = 6; optional string ended_name = 7;`;
`terminals.proto` `TerminalRecord`: `Starter ending_by = 15; optional
string ending_name = 16;`. Both are read by one rule (`Ender::kept`): a
device read as a starter is, nobody unless one is named.
`history.proto` `TerminalEnded`: `Person by = 4`.

**Yori's own types** (`yori_proto`): `ClientMsg::EndChecked { id,
terminal, others: Vec<PersonId> }`; `PersonId { Owners, Member(Fingerprint),
Connection(u64) }`; `Watcher { id: PersonId, name }`; `Refusal::Watched {
people: Vec<Watcher> }`, `Refusal::Unreachable`; `Person::this_device`;
`MemberInfo::counted_as: Option<Watcher>`, `this_connection`;
`TerminalState::Exited { code, ended_by }`; `Change::TerminalRemoved {
session, terminal, by }`; `Happened::TerminalEnded { …, by }`. Legacy says
Yori's own types with postcard, so every new field is `#[serde(skip)]`,
and `EndChecked` and the new refusals are appended last and never said in
legacy: legacy's golden bytes and its "release agrees" tests stay as they
are.

**The client crate's API** (for the app's closing task):

- `Feature::CheckedEnd`.
- `PersonId { Owners, Member(Fingerprint), Connection(MemberId) }` and
  `Watcher { id: PersonId, name: String }`.
- `Member::counted_as: Option<Watcher>` (none from a daemon without
  `checked-end`) and `Member::this_connection: bool`, both as the daemon
  sent them in that listing.
- `Terminal::others(&self) -> Vec<Watcher>`: every watcher's `counted_as`
  but this connection's, each once, in the listing's order: what
  `Watched` would name.
- `Client::end_checked(&self, terminal: &TerminalId, others: &[PersonId])
  -> Result<CheckedEnd, Error>`, with `enum CheckedEnd { Ended,
  Watched(Vec<Watcher>), AlreadyEnded, NotFound, NotAllowed, Unreachable,
  NotChecked }`. `Ended` once the list says the program ended (exited,
  lost or gone), the same wait as `Client::end`, so a `Remove` right
  after finds it ended. `Error` for what isn't the daemon's answer
  (`Disconnected`, `Closed`, …), and, as for `Client::end`, a program the
  list still says runs 10 s after it was ended.
- `Person::is_this_device: bool`, said only of `ended_by` and a removal's `by`
  (false everywhere else).
- `TerminalState::Exited { code, ended_by: Option<Person> }` (it stops
  being `Copy`).
- `Happened::TerminalEnded { …, by: Option<Person> }`.
- `Client::removals(&self) -> RemovalList`, `next()` and `try_next()`
  giving `Removal::Removed { session: SessionId, terminal: TerminalId, by:
  Option<Person>, ended_by: Option<Person> }` (`ended_by`: the terminal's
  last, from the list before it went), published before the list that no
  longer has it; `Removal::Missed` when this reader fell so far behind
  that some went untold. A daemon before 0.1.4 tells a session's last
  terminal going only as the session going, so that removal is never
  told: the session leaves the list instead.
- These change public types within 0.1.x, as 0.1.3 did; the app moves with
  the release.

## Transitions

**An end** (`EndChecked`, `Kill`, each terminal of `KillAll`), from
connection `c`:

1. Resolve the terminal (`NotFound`); `may_end` (`NotAllowed`).
2. Take the in-memory records' lock, then the terminal's (the order
   `keep_seen` takes them in: nothing takes them the other way). A
   hand-over claimed: `Unreachable` (the hand-over writes the records it
   seals after it is claimed, under the same lock, so an end that saw
   none claimed is in what it seals).
3. Its program not running: `Ended`; unreachable or its link cut:
   `Unreachable`.
4. `EndChecked` only: count who is on it (Promise 2) in member-id order
   (its watchers' order); any entry not in `others`: refused `Watched`,
   once `c`'s subscription has been sent the listing as of now
   (`listed_first`).
5. Note the ender in its record (the first one sent, else this one).
6. Send `ToHolder::Kill` on the terminal's link; refused by the link: the
   record goes back to the ender the terminal had, `Unreachable`. Else, if
   no ender is set, set it, with the link. Answer `Done`. The records file
   is saved in the background.

**The program exits** (`terminal_exited`; adopted as one that ended while
no daemon ran, its ender from its record): the ender becomes `ended_by`:
the history's `TerminalEnded` `by`, `TerminalState::Exited { ended_by }`
(the log's `TerminalFacts::ender` gives each subscriber its own view), and
the sessions file's exited entry, written with the exit as today. Its
helpers not started to outlive it are ended with the parent's ender, each
keeping an ender it already had. A lost terminal has no ender.

**After a restart**, a helper whose parent ended while no daemon ran
(`end_orphaned_helpers`) is ended with the ender in its parent's sessions
entry.

**The terminal is reached again** (`carry_on` with a new link, then
`reached`): an ender noted on another link, the program still running, is
dropped and the records saved.

**`Remove`** (sessions file first, then history with `by`, then memory):
the log is told who removes it before the session's listing changes
(`Sessions::remove_by`, which notes it in the log only if the terminal is
there to remove, so a second `Remove` that lost the race leaves nothing);
the diff's `TerminalRemoved` for it takes `by` at once, and when the
session goes with it, `TerminalRemoved` is told before `SessionRemoved`.
The event carries the remover for as long as it is kept, and each
subscriber is told its own view as it is sent, resumed events too. The
daemon's own removals carry none; a lost kept terminal no longer kept
names who took the keep away.

**The client crate:** `end_checked` checks `Feature::CheckedEnd` first;
maps `Done` to `Ended` once the list says the program ended, by the one
wait a plain end has (`Core::until_ended`), and the refusals to their
outcomes. A `TerminalRemoved`
is sent as removal news with the terminal's last `ended_by`, before the
list without it is published; a session whose last terminal goes leaves
the list at once (`Change::apply`).

**A 0.1.3 client of this daemon**, between `TerminalRemoved` and
`SessionRemoved`: it lists the session with no terminals for as long as
the two frames take (they are sent together); its app may draw the
session empty for that moment.

## How it fails

- **Killed, and starts again.** The end is sent once its ender is in the
  in-memory records; the file is written in the background. Killed before
  that write lands: the next daemon has no ender, and the exit (if the
  program ended) is listed with none. Killed after it: the next daemon
  takes the ender from the record, and an exit after it is named. An
  exited terminal's ender reaches the sessions file with the exit; killed
  before that write, the next daemon finds the terminal as it finds any
  whose exit wasn't written (unchanged by this task).
- **Planned restart (hand-over, in place).** Ends are refused from the
  claim; an end that got its note in before the claim is in the sealed
  records, so the successor names it. An older successor keeps the field
  unread and lists no ender.
- **The holder link breaks after the end was sent.** The end may never
  have reached the holder: once reached again on a new link with the
  program running, the ender is dropped, so a later exit by itself isn't
  put on that person.
- **Lost, delayed or cut network.** Decided whole in the daemon; a cut
  connection: `Disconnected`, and the next listing says what happened.
- **A second client at once.** The terminal's lock orders them: the first
  end sent is the ender; a later one is sent again (harmless) or refused
  `Ended`. An attach and an end: one comes first under the lock.
- **A hostile peer.** `others` is bounded and checked as read; it can only
  name people, and grants nothing. A caller who may not end it learns
  nothing of who is on it. A member who grinds a key with another
  member's fingerprint (2^64 work) is counted as that member: only their
  own watching goes unasked.
- **The disk fails a write, then recovers.** What is in memory is told;
  the next successful write carries it.
- **The other end runs an older version.** Promise 12; `EndChecked`
  reaching a daemon that doesn't know it: `Unsupported`.
- **Not covered:** a program whose exit was already on its way when an end
  was sent is named as ended by that person (the daemon can't tell which
  came first). A subscriber sent a fresh snapshot (`Missed`) learns of a
  removal only as the terminal's absence (`Removal::Missed`).

## Tests and scenario

- **S-141** (`crates/daemon-scenarios/scenarios/checked_end.rs`, protocol,
  in-process studio): alice (owner), kai (editor), sam (viewer). Kai
  watches api/2: alice's checked end naming nobody is refused naming kai,
  api/2 runs; sam watches too: naming kai alone is refused naming kai and
  sam; naming both ends it; kai and sam see it exited, ended by alice, and
  then removed by alice. Kai's own terminal alice watches: his end naming
  nobody is refused naming studio's owners as "studio"; naming them ends
  it, ended by kai. Kai's end of alice's terminal is refused `NotAllowed`.
  A program that exits by itself has no ender. New steps in
  `crates/scenario`.
- **Proto:** round trips; refusals of a bad `member` and past
  `MAX_OTHERS`; legacy's bytes unchanged; a session's last terminal
  removed drops the session in `Change::apply`.
- **Daemon:** an attach racing an end, held between the check and the
  send, completing only after the send; a hand-over held after sealing
  refuses an end; an end held between its note and its send, a hand-over
  sealing meanwhile, is in the sealed records; the caller's own other
  connections counted one by one, this one not; owners as one person;
  first ender wins; `KillAll` names its caller; a link cut after the send
  drops the ender; the ender from a record after a restart, and in the
  sessions file; helpers' enders (D1, kept, after a restart); history
  `by` and its words; `TerminalRemoved` before `SessionRemoved`; each
  view (owner, member, this device) with a member subscriber;
  `EndChecked` heard in legacy refused.
- **Client crate:** never sent to a daemon without `checked-end`
  (`NotChecked`); each outcome; `Ended` only once the list says it
  ended; `Watched` only after its listing; a
  contract test that `Terminal::others()` equals what the daemon's
  `Watched` names, in order; removal news before the list without it.

Files over 400 lines that this task changes are split by responsibility
first (`crates/proto/src/client_msg.rs`), and any it pushes past 400.

## Questions for the owner

Answered: Open during build T5q.1-1 to T5q.1-5, as recommended
(coordinator on the owner's "we discussed enough", 2026-12-11). The rule of whom an end counts
changed (Promise 2; the gate's Changes to locked answers).

## Review

- 2026-12-11, a design reviewer and the app task's (T5q.4) review. What
  changed: the caller's own other connections count one by one, named by
  connection; the listing names each member as an end would, and marks the
  receiver's own connection; `Watched` sent after the listing it was
  decided on, in the listing's order; refusals as values and the
  `Unreachable` case; `Ended` on `Done`; owners' devices named only to
  owners, with `this_device`; removal news with the last `ended_by`, before
  the list without the terminal, and `TerminalRemoved` before
  `SessionRemoved`; ends refused once a hand-over is claimed, the ender in
  the in-memory records before the send; the ender tied to the holder
  link; helpers' enders; tests with stops between the check and the send
  and between sealing and an end; legacy refuses `EndChecked`; crash
  claims limited to what holds.
