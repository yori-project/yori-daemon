# Design T9d.1, the crossing: from 0.1.1 to 0.1.2

Part of [versioning.md](versioning.md) (promises 5, 6 and 7).

0.1.1's protocols are **legacy**, the major before major 1, spoken by
0.1.2 and every release until the next major's, like any major before.
Every path for a peer older than 0.1.1 is deleted (the version 2 bridge,
the oldest restartable version, every shape for a version below 39).

## What legacy covers, exactly

- **The client protocol at version 39 only**, both ends: the daemon serves
  it, and the client crate and a daemon dialing another machine speak it
  when the listener settles on a legacy name or a local daemon's answer to
  the preamble doesn't begin `YORI` (or there is none). A legacy hello at any other version is refused in words:
  "this machine runs Yori 0.1.2, which speaks to 0.1.1 and later: update
  the Yori connecting to it".
- **Pairing and joining at version 3**, on `yori-pair`, both ends.
- **Moving**, 0.1.1's frames on `yori-move`, and the direct-path
  messages carried inside a legacy connection, both ends.
- **The holder protocol, revisions 1 to 9, daemon side only**: holders of
  0.1.1 and older still running are spoken to at the lower of their
  revision and 9, as 0.1.1 does, until they drain. A 0.1.2 holder speaks
  major 1 only, so the holder side's legacy code is deleted.
- **Files**: every format 0.1.1 reads ([versioning-files.md](versioning-files.md),
  "Legacy readers").
- **The relay protocol** of the deployed relay and 0.1.1's machines
  ([versioning-relay.md](versioning-relay.md)).

## Where legacy's types come from

Postcard is positional, so the legacy speaker can't use Yori's own types:
the first field 0.1.2 adds to one would change its legacy bytes.

- The client and holder protocols, history entries and the state files'
  protocol parts: **a frozen copy of 0.1.1's types, `yori_proto::legacy`**,
  copied from 0.1.1's source (the same bytes as the published 0.1.1 crate)
  and cut to what legacy needs: version 39's shape for peers, and the one
  older shape history format 1's entries were written in; the version 2
  bridge and every older shape left out. Depending on the published 0.1.1
  crate under another name can't work: a crates.io user, the app among
  them through `yori-client`, would need `yori-proto` 0.1.1 and 0.1.2 from
  the same source at once, which cargo refuses for two semver-compatible
  versions. A module rather than a crate of its own: it is deleted with
  legacy in one change, needs no publishing step of its own, and is public
  only as far as the daemon's and the client crate's legacy readers need,
  documented as frozen. Its types become Yori's own in one place, beside
  it.
- Pairing's messages, moving's frames and the direct-path messages are
  copied the same way into a frozen `legacy` module of `yori-net`, held to
  0.1.1's golden bytes.
- The client's chat file types at format 1 are copied likewise into the
  client crate's `legacy` module. The daemon's older state formats already
  have frozen modules; format 15's are pointed at `yori_proto::legacy`.

All of it is deleted with legacy.

## The update, step by step

0.1.1's `yori update` (and the app's Update, which runs it, and `yori
connect`, which runs the same commands on a server) runs **the new
binary** for every step that talks to the daemon, so the crossing is 0.1.2's
code talking legacy to a 0.1.1 daemon:

1. `<new> --version`: compared with the release fetched.
2. `<new> restart --check`: it sends the preamble; 0.1.1 closes with
   nothing answered; it says the legacy hello 39, asks `Status`, then
   `Handover { successor, force, check: true }`. 0.1.1's check passes:
   same generation, revision and state format not lower, release not
   older.
3. On macOS the release's app is installed beside the old one; the binary
   is renamed into place.
4. `<new> restart`: legacy again. With the `in-place` capability,
   `HandoverInPlace`: 0.1.1 hashes its installed binary, checks it is the
   successor's build, copies it into `builds/`, saves every screen and
   seals its files in format 15, and execs the copy in its own process.
   The 0.1.2 image reads the format-15 files, converts and writes them in
   their file majors, reaches every holder in legacy, and serves; `yori
   restart` connects again (now answered) and checks the build. Without
   it, `Handover`; 0.1.1 exits and `yori restart` starts the 0.1.2 daemon.
   If the exec fails, 0.1.1 carries on: the reconnect gets no answer to
   its preamble, says legacy, sees the 0.1.1 build and reports the failure,
   as today.
5. 0.1.1's updater writes how it ended in `update.json`, which the 0.1.2
   daemon answers `LastUpdate` from, to the 0.1.1 app (in legacy) or a
   0.1.2 one.

## What 0.1.2 keeps for it

Each of these is an interface between releases, tested against the real
0.1.1 release by S-139:

- `yori --version`'s first line, `yori <release> (<commit>)` or
  `(<commit>, local build)`.
- `yori restart` and `yori restart --check`, `--force` accepted, exit 0 when
  done, 3 when no daemon can hand over (installed anyway), anything else a
  refusal with its words on stderr.
- In legacy `Handover` and `HandoverInPlace`, the successor `BuildInfo {
  version: "0.1.2+<commit>", build: <hash>, generation: 1,
  holder_revision: 9, state_format: 15 }`. True in 0.1.1's terms: 0.1.2
  speaks holder revision 9 and reads state format 15. The same numbers in
  the legacy `DaemonStatus` and the legacy holder hello; `restart.state` at
  file major 16 keeps only the release and build that saved it
  (`saved_by`), for people reading it.
- The build hash: the same algorithm (`yori-build-id`), since 0.1.1
  compares its installed binary's hash with the successor's build, and
  hashes the copy again before the exec.
- **The in-place exec's arguments**, which cross from one release's image
  to the next's: the text `daemon --service --in-place
  lock=<fd>,socket=<fd>,core=<n|unlimited> --installed <path>`, with the
  lock's and the socket's descriptors kept across the exec; from 0.1.2 on
  an unknown key is ignored and the flags are frozen for the major (the
  first draft called these postcard and said nothing crossed: both wrong).
- Holder sockets at `holders/<pid>.sock`, for every major: 0.1.1's `yori
  connect --uninstall` script, run on a server from another machine,
  takes each socket's name without `.sock` as a holder's pid, as a daemon
  adopting holders on start does. A holder's major is in `<pid>.major`
  beside it, which that script never looks at.
- `update.json`'s keys; `daemon.lock` and `daemon.started` as text.

## Output that crosses releases

`yori connect` reads another machine's `yori`, and the app reads this
machine's, so their output is an interface too:

- `yori --version`, `yori holders` (its first line, `daemon …`), `yori key
  --json`, `yori ls`, `yori trust add --json` (read by `yori connect`'s
  probe and steps);
- `yori restart --check`'s exit codes and words; `yori update --check`'s
  one line;
- `yori connect --events` lines, read by the app.

The rule is the protocol's: a JSON key or a line's word is only ever
added, never renamed or given another meaning; readers ignore what they
don't know. Each has a test of its output against the golden output of
each release of the major.

## Going back, and what is left open

- **To 0.1.1: refused while a daemon runs.** A daemon of 0.1.2 refuses every legacy
  `Handover` and `HandoverInPlace`, with `--force` too: "this machine runs
  Yori 0.1.2, whose files 0.1.1 can't read: install 0.1.2 or later" (naming the
  release running, from 0.1.3 on too). So `yori
  restart` of a 0.1.1 binary fails, and `yori connect` from a 0.1.1
  machine to a 0.1.2 server is refused plainly and leaves the server as
  it is (0.1.1's `yori connect` always sends its own build). With no
  daemon running nothing can refuse: a 0.1.1 installed by hand leaves the
  files of the next numbers alone, starts with no sessions and writes none
  of them, and can't reach the 0.1.2 holders, whose terminals run on;
  installing 0.1.2 again brings everything back. The release notes say
  exactly this.
- **A 0.1.1 app left open** after its machine updates speaks legacy to the
  0.1.2 daemon, so it keeps working, but a chat file a 0.1.2 client has
  rewritten since is a newer format to it: it says it can't read it, and
  Reopen Yori (the update pill asks for it) fixes it (owner question 3).
- **Gone from the reset design:** renumbering to 1, the forced hand-over,
  and numbers said that differ from those meant.
