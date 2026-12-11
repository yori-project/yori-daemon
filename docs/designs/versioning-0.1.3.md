# Design T9d.2: 0.1.3, what 0.1.2 left out

Gate: [M9d](../gates/M9d.md) (Open during build 27 to 31) · Status: **Built** (released as 0.1.3, 2026-12-11)

Part of [versioning.md](versioning.md). 0.1.2 shipped protocol major 1 and
the file rules; building the app on its crates showed what they didn't
carry (owner, 2026-12-11: release 0.1.2 first, then these as 0.1.3). Each
is an addition within major 1, plus the client crate's API, changed in a
patch release as for 0.1.2 (Open during build 4, 30). Built in two
branches: the daemon's repository (daemon, protocol, client, `yori`, the
harness's core), published as 0.1.3's crates; then the app on them.

## Promises

1. **A daemon says its commit.** Major 1's `Build` carries the commit the
   daemon was built from and whether the release pipeline built it, as
   `yori --version` says them. The client's `Build` holds them as one
   value that can't say "released" without a commit, and is shown by one
   rule in the version crate (`0.1.3 (a1b2c3d)`, `0.1.3 (a1b2c3d, local
   build)`, the release alone when the build doesn't say). A 0.1.2 daemon
   sends neither and is shown by its release alone (Open during build 27).
   `Build`'s Display, `yori holders`' daemon line that `yori connect`'s
   probe reads, is unchanged.
2. **The client keeps each machine's build from its welcome**, as a
   watch (its value now, and the next change), and the app reads it
   there: no asking `Status` on a timer for it (D27). Every change of
   build ends the client's connection, so the next welcome says the new
   one: a hand-over's daemon exits, a restart in place closes its
   clients' connections at the exec (only the home's lock and the
   listening socket cross it, and a client's reconnect waits in the
   socket's backlog), and a stopped daemon's connections end with it.
   So the daemon tells nothing more, and no message is added. A 0.1.1
   daemon's welcome says no build: an owner's client asks its `Status`
   once per connection and keeps the build it says (with the commit read
   from its version's stamp) while that connection is the client's, as it
   keeps the files of 0.1.2. A member's client, refused `Status`, never
   knows a 0.1.1 daemon's build.
3. **The owner's clients see the files a daemon didn't read, told.** A
   daemon tells each owner's connection that lists the capability
   `files-not-read-news` the files it left alone and set aside: once
   right after the welcome, before any answer and before the latest
   release, then whenever the lists it would answer in
   `Status` differ from the ones it last told that connection. Only the
   chat relay's lists change while a daemon runs (a chat found to be a
   later release's or damaged at a later read, and dropped when its
   session ends); every other kind's is fixed before the first
   connection. A client of a daemon without the capability (0.1.2) reads
   the lists from `Status` once per connection; a change while it runs
   is seen at the next connect, and the design says so rather than
   polling. A 0.1.1 daemon's status carries no lists: the client says it
   doesn't know, never that there are none. A member is never told and is
   refused `Status`, as today. The app shows them on the machine's card in
   Settings → Machines, one line each, in the words `yori holders` uses,
   which the client crate keeps in one place for both
   (`yori_client::files_not_read_lines`) (Open during build 28).
4. **No `None` that never comes.** The client's `Session::shared` is a
   `bool` and its `role` a `Role`: every daemon able to connect (0.1.1 and
   later) fills both for each session it sends. The wire keeps `optional
   Role role` (a field can't change within a major), so the client's rule
   for a session sent without one is to leave that session out and log
   it, never to refuse the whole listing. The app's paths for `None` go;
   its launch cache shows sessions through the app's own type until a
   daemon answers, never through the client's (Open during build 29).
   `Happened::TakenPrivate` stays: releases 0.4.10 to 0.4.13 wrote it and
   a live session's history is kept without an age limit.
5. **Chat items a later release replaced are said** in that chat, once per
   event, when the client reports `ChatEvent::Replaced`, in words the
   owner approves (Open during build 28).
6. **`yori --version` says its build.** After the first line, which is
   unchanged since every release reads only it, a line `build <id>`: this
   binary's build id, as `yori holders` says a running daemon's. Worked
   out only when the version is asked for, never on other commands. The
   update notice, when there is one, follows it (Open during build 31).
7. **The harness checks a server runs the build it was sent**, for every
   end: `~/.local/bin/yori --version`'s `build` line there against the
   daemon line of `yori holders` there. A build that prints no such line
   (0.1.2 and earlier, under `app-scenarios-as-released`) is checked by its
   SHA-256 alone, and the step says so. The ends' own build-name rule
   (`DaemonChecks::build_name`) goes: the harness's core owns this check.
8. **S-120 runs to its end** once 0.1.3 is the latest release: it stamps
   the latest release as the one before (0.1.2), which a 0.1.3 daemon may
   hand over to (Q6). It is the app's scenario, run by the app's runner.

## State

Nothing new on disk. The daemon: each connection keeps the capabilities
its client's hello listed (bounded by the hello's own limits) and the
files-not-read lists it last told it (as large as the status's lists: one
entry per file kind, plus one per chat the chat relay holds). The client:
per connection, the welcome's `Build` and the latest lists, replaced by
each telling, dropped with the connection.

## Messages

All in major 1, additions only:

- `Build`: `string commit = 3` (empty when the build doesn't say), `bool
  released = 4`. Filled from the daemon's stamped version. `released`
  without a commit is read as a build that doesn't say, and logged. A
  restart-in-place successor's record, built before the successor runs,
  keeps only its build id and says no commit. A 0.1.1 daemon's status
  build, which says only its version, is read for its commit from that
  version's stamp (`0.1.1+a1b2c3d` read as released with `a1b2c3d`).
- `FilesNotRead { repeated FileLeftAlone left_alone = 1; repeated
  FileSetAside set_aside = 2; }`, from the daemon, at the next free number
  in the sessions-and-terminals block of the daemon's envelope. Sent only
  to an owner's connection whose hello listed `files-not-read-news`.
- The capability `files-not-read-news`, registered with release 0.1.3, the
  first added since the registry began. So: each connection keeps its
  client's hello capabilities and the daemon uses new behaviour only
  where the client listed it; the client crate lists it among those it
  reads; and the legacy welcome lists legacy's frozen capabilities, so a
  0.1.1 client is never sent a name from after it.
- The client's API: `Build { release, build, made }` with `made` one of
  "doesn't say", released with a commit, local with a commit;
  `Client::build()` as a watch of the build the connection now said, in
  its welcome or, to an owner's client of 0.1.1, its status (`None` while
  there is none, and to a member's client of 0.1.1), and
  `Client::files_not_read()` as a watch, whose value is "not told" or the
  two lists, each with its value now and the next change;
  `Session.shared: bool`, `role: Role`.

## Transitions

- A connection opens: if it is an owner's and listed the capability, the
  daemon tells it the lists after the welcome, before any answer and
  before the latest release.
- The chat relay finds a chat a later release's or damaged at a read, or
  forgets one whose session ended: for each owner's connection told, if
  the lists now differ from those last told it, it is told again.
- A client of a daemon without the capability: it asks `Status` once
  after the welcome. No telling can race that answer, since that daemon
  sends none. An owner's client of 0.1.1 asks it too, for the build.

## How it fails

- **Killed or restarted:** a new daemon, a new connection: told again
  after its welcome.
- **Lost connection:** the client's watch goes back to "not told"; the
  app marks the card's lines as last seen, as it marks an unreached
  machine, until the machine is reached again.
- **Two owners at once:** each connection is told the same lists.
- **A member:** never told; `Status` refused.
- **A 0.1.2 daemon:** no commit (release alone), no telling: lists read at
  connect, stale until the next connect if a chat is left alone meanwhile.
  **0.1.1:** no lists: "not told"; the build from `Status` for an owner,
  none for a member.
- **A 0.1.2 client of a 0.1.3 daemon:** never lists the capability, so is
  never told; ignores `Build`'s new fields.

## Tests and scenarios

- Golden bytes for `Build` with and without the new fields, and for
  `FilesNotRead`; a 0.1.2 welcome read by the 0.1.3 client; the legacy
  welcome's capabilities unchanged (the frozen test).
- The daemon: an owner's connection listing the capability is told after
  its welcome; a chat turning out a later release's at a later ask tells
  it again, and its session ending tells it again; an unchanged list
  tells nothing; a member's connection, and one without the capability,
  never told.
- The client: the watch from a telling; from `Status` with a 0.1.2-shaped
  daemon; "not told" from 0.1.1 and after a lost connection; 0.1.1's
  build asked of `Status` once by an owner's client, never by a
  member's, and gone with a lost connection; a session
  without a role left out and logged; `released` without a commit read
  as not saying; a new build told through `Client::build()` across a
  hand-over and a restart in place, against real daemons.
- `yori --version`: line 1 equal to `Version::shown`, line 2 the binary's
  build id; S-119's step that sees no release line checks only that.
- The harness: the server check failing when the daemon runs another
  build; a build without the line checked by SHA-256 and said so.
- The files' four sentences pinned where the client crate keeps them.
- The app: the card's lines from each kind and reason; the chat's line
  for `Replaced`; the card's commit from `Client::build()`, with no
  `Status` timer.
- S-120 after 0.1.3 is published; S-139 and S-140 unchanged.

## Wording for the owner

Proposed, built only once approved:

- `yori --version`, line 2: `build 1a2b3c4d5e6f`; when the binary can't
  be read: `build unknown: <why>`.
- The app's card, one line per file, as `yori holders` says them: `<kind>
  file left as it is: a later release wrote it (file major <n>)`, `<kind>
  file left as it is: it needs features the running daemon lacks: <a,
  b>`, `<kind> file was damaged and set aside: its copy is at <path>`,
  `<kind> file was damaged and couldn't be set aside: left as it is`.
- The chat's line for replaced items: proposed by the app's branch.

## Questions for the owner

None open: rows 27 to 31 are answered. The telling after the welcome
(promise 3) is how row 28's "the daemon tells owners" is built, chosen
over answering `Status` first because a telling can't then be overtaken
by an older `Status` answer.

## Review

2026-12-11, by a reviewer who didn't write it: the run-time lists are the
chat relay's alone; the capability needs the hello's capabilities kept per
connection, the client's list and a frozen legacy welcome; a telling
races a `Status` answer; the client API is a watch, not a terminal's
event; plain `role` needs a rule for a session without one and the app's
launch cache its own type; `TakenPrivate` stays; the version line must not
hash on every command; the harness check needs a rule for builds without
the line; `released` without a commit; the app read the build by asking
`Status` every 30 s. All taken in above.
