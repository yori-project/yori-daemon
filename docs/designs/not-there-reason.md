# Design T5q.3: a structured "not there" reason on ListFolder and ReadFile refusals

Gate: [M5q](../gates/M5q.md) (Q11) · Status: **Reviewed** (2026-12-11)

Today a client learns that a folder or file isn't there only from the
daemon's words (`there is nothing at /home/alice/code/ci`): `Error {
message }` is all a refusal of `ListFolder` or `ReadFile` carries. A
client that marks a pin "missing" has to match those words, which D27
rules out, and which already fails today (the words a client matches
aren't the words this daemon says). This task makes "the path isn't
there" a value the daemon tells, behind a capability, in protocol major 1.

## Promises

1. **The daemon says "not there" as a value.** A `ListFolder` or
   `ReadFile` refused because nothing is at the path is answered
   `Refusal { not_there { path } }` with the request's id on channel 0,
   to a connection whose hello listed the capability `not-there`. Nothing
   is opened and nothing changes, as with every refusal.
2. **Only when the system said so.** "Not there" means the system answered
   "no such file or folder" (`ENOENT`) while the daemon resolved the path
   (symlinks followed, as every file request follows them) or opened,
   read or listed what it resolved to. So it covers a path that never
   was, one removed, a folder on the way removed, and a symlink that leads
   nowhere. Nothing else is "not there": a file where a folder was asked
   for, a folder where a file was, a file on the way (`ENOTDIR`), a symlink
   loop, permission denied, a path refused before it is looked for (empty,
   too long, a NUL), a daemon handing over. Each of those is the `Error`
   it is today, in the daemon's words. Where the daemon can't tell (it
   may not look), it never says "not there".
3. **Owner only, decided first.** The owner check comes before the path
   is looked at, as today: a connection that isn't an Owner of the
   machine is refused `only an owner of this machine can list folders`
   (`… read files`) whatever the path, and never learns from a refusal
   whether something is there.
4. **`path` is where the daemon found nothing**: absolute, the path asked
   for joined to home when it was relative; or, when it went between
   being resolved and being read, the path it had resolved to. The same
   path the daemon's words name today, and always exactly it: a path that
   isn't UTF-8 (a relative one under a home whose name isn't) is said in
   words, never as a value whose path is near it.
5. **Only these two requests.** `WriteFile`, `EditFile`, `Exec`'s `cwd`
   and `Put` are refused in words as today, even when nothing is at the
   path: the gate asks for listing and reading only.
6. **An older peer is served as today.** A client whose hello doesn't
   list `not-there` (a client of 0.1.3 or before, legacy, `yori`'s own
   connection, the scenario harness's client) is sent the `Error` with the
   daemon's words, unchanged. A daemon that doesn't list it never sends
   the value, and the client crate then gives the words as
   `Error::Refused`, never reading them as "not there".
7. **The client crate gives it as its own error.** `Client::list_folder`
   and `Client::read_file` return `Err(Error::NotThere(path))` for this
   refusal, and only for it; its `Display` is `there is nothing at
   <path>`, the sentence the daemon says to a client that can't read the
   value, so a person sees the same words from any daemon. The client
   crate's hello lists `not-there`. A caller (the app's pin, T5q.8)
   marks missing what the request it sent was about: the pin whose
   folder it asked for, never by comparing `path` with a pin's, since the
   daemon's path may be joined to home or resolved differently from the
   caller's.

## State

Nothing new, in any party.

- **Daemon:** the capabilities each connection's hello listed, already
  kept for the connection's life (at most 256 of at most 64 bytes) and
  dropped with it. Nothing is remembered about paths: each request looks
  afresh.
- **Client crate:** nothing kept. Each answer is turned into the call's
  result and forgotten.
- **App** (the app's gate): whether a pin is marked missing, from the
  last answer about its folder, as today; only its source changes.

## Messages

All in `yori.client.m1`, additions only.

- **`Refusal`** (`answers.proto`) gains a case: `NotThere not_there = 11;`
  with `message NotThere { bytes path = 1; }` (10 is T5q.1's `Watched`).
  Its comment, and the Rust case's, say "nothing at the path", apart from
  `NotFound` (no terminal or session by that name). The path is bytes, as every
  path on the wire is, read into Yori's own `String` as a listing's folder
  is (a path that isn't UTF-8 refuses that message alone). Yori's own
  `Refusal` gains `NotThere { path: String }`. Major 1's alone: legacy's
  `Refusal` is frozen, so the case is marked not to be encoded for legacy,
  and an attempt fails loudly (the connection's writer says the message
  couldn't be sent) rather than sending a case 0.1.1 can't read; it is
  never attempted, since a legacy hello lists no capability.
- **Capability** `not-there`, protocol `client`, registered in
  `crates/proto/capabilities.toml` with release 0.1.4 (the owner decides
  the version at tagging), after T5q.1's `checked-end`, named in code as `capability::NOT_THERE`. A daemon's
  welcome lists it (every registered capability, as today); the client
  crate lists it in its hello (`CAPABILITIES_READ`); `yori`'s own
  connection and the harness's client keep 0.1.1's list and so don't.
- **Every match on the cases** learns the new one: the client crate's
  orchestration refusals (`from_wire`) read it as no orchestration
  refusal (`None`), and `yori`'s `--json` names `Error::NotThere` as
  `refused`, as it names `Error::Refused`.
- **What a receiver may conclude:** a client sent `not_there` knows the
  system found nothing at `path` when the daemon looked, and nothing
  more: the next look may differ. A client sent an `Error` concludes
  nothing about whether the path is there, whatever its words say.

What each older peer does:

| Client | Daemon | What the client gets |
|---|---|---|
| this release's client crate | this release | `Refusal { not_there }` → `Error::NotThere` |
| this release's client crate | 0.1.2 or 0.1.3 (major 1, no `not-there`) | `Error` words → `Error::Refused` |
| this release's client crate | 0.1.1 (legacy) | `Error` words → `Error::Refused` |
| 0.1.2 or 0.1.3 client | this release | `Error` words, as today (its hello doesn't list it) |
| 0.1.1 client, `yori`'s own connection, harness | this release | `Error` words, as today |
| this release's client crate | a later release with a case this one doesn't know | `Error::NotAnswered`, the existing rule for an answer it can't read |

## Transitions

There is one: a request is answered.

1. `ListFolder` or `ReadFile` arrives on channel 0.
2. Not an Owner of the machine: `Error` words; done (promise 3).
3. Handing over: `Error` words; done.
4. The path is checked (empty, too long, NUL: `Error` words) and
   resolved, then opened or listed, off the async threads, as today. The
   files module gives a typed "nothing here" error, carrying the path,
   wherever the system answered `ENOENT`; its words are the sentence the
   daemon says today, so every other request that meets it (`WriteFile`,
   `EditFile`, whose missing file is such an error too, `EditPins`) is
   refused in the same words as before.
5. On success: `Listing`, or `Reading` on a new channel, as today.
6. On that typed error, `list_folder` and `read_file` in `transfer.rs`
   turn it into the value themselves: `Refusal { not_there { path } }`
   if the connection's hello listed `not-there`
   (`conn.listed(NOT_THERE)`, checked there), else the error goes on as
   today, to the `Error` with its words. The connection's general refusal
   (`Conn::refused`) is left alone, so no other request can ever answer
   with the value. Any other error: `Error` words.

Nothing is written to disk.

Client crate:

1. `list_folder` gets `Listing`, `Error`, or `Refusal`. `Refusal {
   NotThere }` → `Error::NotThere(path)`; `Error` → `Error::Refused(words)`
   as today; any other refusal case → `Error::NotAnswered`, as an answer
   that isn't one.
2. `read_file`'s wait for its channel gets the same on channel 0 instead
   of `Reading`, and turns it the same way, through the one helper both
   use.

## How it fails

- **Daemon killed or restarted mid-request:** nothing was written. The
  client's call ends `Error::Disconnected`, as today; asked again, the
  new daemon looks afresh. Promise 1 holds: "not there" is only ever
  sent after a look that found nothing.
- **Network lost, slow or cut:** the answer arrives whole or not at all
  (`Disconnected`). An answer that arrives late says what was true when
  the daemon looked; the client keeps nothing, and a caller that asks
  again gets the state then. No timer or poll is added: the app asks when
  it would ask today (opening a pin, the pins' check).
- **The path changes as it is looked at:** removed between resolving and
  listing (or opening) is "not there", truly at that moment; made between
  is listed. Never a cached answer.
- **A second client at once:** each connection is answered by its own
  hello. Two clients of one owner, one listing `not-there` and one not,
  get the value and the words for the same look.
- **A hostile peer:** it can only list the capability and ask. A
  non-owner is refused before the path is looked at (promise 3), so a
  member learns nothing of the file system. An owner already may list
  any folder; the value tells it nothing the words didn't. The path sent
  back is bounded by the request's own (at most 4096 bytes) plus home's.
  A flood of requests is the existing one-at-a-time request queue's.
- **Disk failing a read:** an I/O error other than `ENOENT` (`EIO`,
  `EACCES`, `ELOOP`, `ENOTDIR`) is words, never "not there" (promise 2):
  the daemon doesn't claim absence it didn't see.
- **An older peer:** the table above. The client crate never reads words
  as "not there", so an app on an older daemon marks nothing missing and
  shows the words, as the gate answers.
- **Hand-over to a new daemon:** requests during it are refused in words
  (`the daemon is restarting`); the new daemon serves each connection by
  its own hello. Nothing crosses.
- **Legacy encoding:** the case is never encoded for legacy (promise 6);
  were it ever attempted, the writer's error says so instead of sending
  bytes 0.1.1 can't read.

Not covered, by the gate's scope: a refusal value for the other file
requests (promise 5), and "not a folder" or "not a file" as values. A
pin whose folder was replaced by a file is refused in words and so not
marked missing.

## Tests

Written first, each seen to fail:

- **Protocol:** `Refusal::NotThere` round trip in major 1, its golden
  bytes, a non-UTF-8 path refused alone; the legacy encoding of it
  refused; the schema check passes (additive) and the capability is
  registered; legacy's welcome still lists only 0.1.1's.
- **Daemon** (major 1, real daemon in a scratch home): an owner's
  connection listing `not-there` asking `ListFolder` and `ReadFile` of a
  path that never was, of a removed folder, under a removed folder, and
  through a symlink that leads nowhere, each answered `not_there` with
  the absolute path; a relative path answered with it joined to home;
  the same without the capability answered in today's words; a member
  listing it refused "only an owner…" for a missing path; a file asked
  to be listed, a folder asked to be read, a file on the way, and an
  unreadable folder, a symlink loop (`ELOOP`), and a path refused before
  it is looked for (too long, a NUL) each in words; `WriteFile` into a
  missing folder, `EditFile` of a missing file and `EditPins` of a
  missing folder in words, even with the capability listed.
- **`yori`:** `failed_why` names `Error::NotThere` `refused`.
- **Client crate contract test** (real daemon): `list_folder` and
  `read_file` of a missing path give `Error::NotThere` with the path, and
  its `Display` equals the words a legacy client of the same daemon is
  given for the same path; a file listed gives `Error::Refused`. Against
  the crate's own major-1 fake daemon without `not-there`, the words
  `there is nothing at /x` give `Error::Refused`, never `NotThere`. The
  crate's hello lists `not-there`.

## The connection, lost and made again (added: T5q.3-3)

The app's pin task re-checks its pins when the client's connection to a
machine's daemon is made again, since a daemon that restarted or handed
over may see its folders otherwise. For another machine the client's
`state()` already says it; for this machine's daemon the state stays
`Local`, and nothing said it. No protocol change: the client crate
already knows, since it reconnects by itself.

- **API:** `Client::connection()` gives a `ConnectionTold`, a watch of
  `yori_client::Connection`: `Lost` (no connection now: not made yet, or
  lost, and being made again by the crate itself) or `Serving { nth }`
  (connected and serving requests, its `nth` connection since the client
  was made, 1 the first). `now()` and `next()`, as `Client::build()`'s.
  Every client has it, this machine's own included.
- **When:** `Serving` once a connection is the client's, after its
  subscription is answered and its listing published, so a caller told
  it can ask at once; `Lost` when the connection that was the client's
  ends, or the client is closed for good. A connection that replaces one
  in doubt (another machine) is a new `Serving` with no `Lost` between.
- **Closed for good is final:** a client closed is `Lost` and stays so,
  even when a connection it was making is made after. Whether it is
  closed is read under the watch's own lock, which a close takes after
  marking it closed, so a close on another worker thread is either seen
  before `Serving` is said or says `Lost` after it. A connection that
  ended before it was installed is `Lost` too, whether or not it was
  still the client's when that was found.
- **What a caller concludes:** a `Serving` with a higher `nth` than it
  last saw means the connection was made again, even when the watch
  folded a `Lost` into it; re-check then. Nothing is a timer or a poll.
- **State:** one watch per client, in memory, gone with it.
- **Test:** a client of a real daemon (contract test): `yori restart`
  under it ends its connection, and the watch says `Serving { nth: 2 }`
  once, after which a request is answered at once, and it stays
  `Serving { nth: 2 }`. Against a daemon the test plays, each step when
  the test says: its connection ends, `Lost`; closed for good, `Lost` as
  the close returns, and still after its reader ends; closed while a
  connection is being made, never `Serving` once it is made; a
  connection taking another's place, `Serving { nth: 2 }`, still so
  once the one it replaced has ended.

## Docs

`docs/protocol.md`: "Exec, files and put" (a `ListFolder` or `ReadFile`
refused for nothing at the path, as a value, and what an older peer
gets), the refusal cases, and the capability list (`not-there`).
`docs/product.md`: **Not there** in the vocabulary, and **Pin** marked
missing only from it. `docs/command-line.md` (the client crate's API):
`Error::NotThere` and `Client::connection()`.
`docs/engineering/daemon-testing.md`: the client crate's tests above.

## Questions for the owner

In the gate's Open during build:

- **T5q.3-1**, decided: a file where the folder was, or a file on the way
  (`ENOTDIR`), stays words, not "not there"; only `ENOENT` is (the
  coordinator, on the owner's "we discussed enough", 2026-12-11).
- **T5q.3-2**, open: `yori-proto`'s `Refusal` and `yori-client`'s `Error`
  each gain a case, which breaks a caller that matches every case: 0.1.4
  as for 0.1.2 and 0.1.3, or 0.2.0. Recommended 0.2.0 (what semver
  promises anyone taking the published crates by range). The owner
  decides at tagging; the capability is registered with 0.1.4 meanwhile.
  At 0.2.0 the golden folder `0.1.4/`, the registry's release (and the
  generated constants that carry it) and the golden test's list of the
  major's releases move together (the gate's row says how).
- **T5q.3-3**, decided: the client crate tells, for every client, its
  own machine's included, when its connection is lost and made again
  (section above), with no protocol change (the coordinator, on the
  owner's "we discussed enough", 2026-12-11).

## Review

2026-12-11, by a reviewer who didn't write it: the value must be made in
`list_folder` and `read_file` themselves, not in the connection's general
refusal, so `WriteFile`, `EditFile` (whose missing file is the same
error) and `EditPins` stay words, with tests for each; the client's case
carries a `PathBuf`, and the app marks missing by the request it sent,
never by comparing paths; `yori`'s `failed_why` and the orchestration
refusals' `from_wire` must take the new case; the table names `yori`'s
own connection; a Docs section; tests for `ELOOP` and a path refused
before it is looked for; the case's comments told apart from `NotFound`.
Decided with it: `Watched` is case 10 and `NotThere` 11, capabilities in
that order; `ENOTDIR` stays words. All taken in above.
