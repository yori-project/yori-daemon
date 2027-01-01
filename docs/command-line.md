# The client crate and the command line

Status: **Draft**, except what's marked Built: the client crate (on protocol version 25) and the command-line client.

How a client reaches a daemon, through the client crate (`yori-client`),
and what `yori`, the command line, does with it, command by command. The
native app reaches daemons through the same crate.

## The client crate (`yori-client`)

Status: **Built** on protocol version 25 (the earlier versions' implementations are gone). The app
reaches a daemon only through it, and so does `yori attach` (D27): the
command line's attach window is built on it, so the two can't disagree. It
owns the connection and nothing of the UI: no screens (each pane feeds the
bytes to its own `yori_vt::Screen`) and none of `yori-proto`'s types in its
interface.

- **`Client::connect(home)`** (or `connect_with(Options)`: a name, the
  `yori` to use, the environment to start it with) reaches the daemon of
  `home`, starting it if none runs (below). `client.can(Feature)` says
  what the daemon offers: `Sessions` (several terminals in one session),
  `Keep`, `Pairing`
  and `Program` (each terminal's foreground program),
  `ControlNews` (control moved, keys going nowhere, handing back decided
  by the daemon) and `AccessNews` (who has access changed; both
  protocol 20), and `AgentList` (each terminal's agent status and who
  started it in the listing; protocol 23), `Seen` (each person's seen turn;
  protocol 24) and `Orchestrate` (helpers, `send`, `keys`, `read`, `wait`;
  protocol 25). Events and ending are always there on version 4 and later.
  `StartTerminal.keep` is `Some(true)`, `Some(false)` or `None` (the
  daemon's `keep_by_default`, which the app leaves it to). A terminal's
  state may be `LostKept` (lost while kept, listed until it comes back as a
  shell at the daemon's next start), which counts as ended; a `Member`
  carries its key's `Fingerprint` (none on this machine's own socket), and
  over the network its name is the trust store's.
- **Agents in the listing** (D27: the one model
  the app and the command line read). Each listed `Terminal` has
  `started_by: Option<Person>` (who started it, by the name its machine
  knows them by, with `is_you` as the daemon decides it) and `agent:
  Option<Agent>`: its program's own status record, for every terminal
  the client may see, attached or not: `state`, `needs`, `app`, `title`,
  `msg`, `progress`, `turn`, `held_when_heard` (the seconds its machine
  said the state had held) and `heard` (when this client heard it, by
  its own clock), with `held()` how long now: the one counted on from
  the other, so a client never compares its clock with a machine's, nor
  needs to have been up as long. The same state of the same turn said
  again keeps what was heard first while the two agree within 2 s, so it
  never jumps. `seen` is this person's seen turn as its machine keeps
  it (every turn from a machine without `Seen`, so none shows
  Finished), and `asked_at` and `moved_since_asked` what
  `wait` reads; a `Terminal` also has `parent`, the terminal it is
  a helper of. `started_by` and `agent` are `None` from a daemon
  without `AgentList`; the agents section, the Agents view and `yori
  agents` read them through `yori_client::agents`.
- **Another machine**. `Client::connect_to(home,
  machine)` (or `connect_to_with(Options, machine)`) reaches another
  machine `home` dials, named as `client.machines()` lists it (or by at
  least 8 hex digits of its fingerprint; anything else is refused, listing
  the machines there are), with the same `Client` API as `connect`'s. It
  reaches this machine's daemon first (starting it if need be) to read the
  machine, then dials it over QUIC with `home`'s own key (read from
  `device.key`) at the addresses `home`'s daemon keeps for it, by the key
  it keeps. When that connection ends it is dialed again at once, then
  after 250 ms doubling to 30 s, for as long as the client is kept (a
  machine that stops reading what the client sends counts as ending it
  once the client has read what the machine still sends, or
  `close_reason_wait` after the write that failed, whichever is first,
  though it keeps the connection open, #231);
  attachments say `Reconnecting` meanwhile and are attached again and
  redrawn after. A connection that came through a relay and moves to a
  direct path or back doesn't end: `crates/net` carries it on, on a new
  connection on that path, beneath the client crate, which neither
  reconnects nor loses a key (protocol.md, Transports, "Going direct"). When
  `home` is an owner of the machine, the addresses the machine tells inside
  such a connection are told to `home`'s daemon (`MachineRelay`, `Told`),
  which dials it there too from then on. A machine that refuses `home`'s key
  (it no longer trusts it) says why (`Error::NotTrusted`) and is tried no
  more, told either by the last message on the connection that ends
  (`LetInNoMore`, acted on at once, #231) or by the connection's close,
  waited for at most `close_reason_wait` once the connection ends: each
  attachment then ends `Detached("your access to kai-box was removed")`, or
  `Detached("build doesn't trust this machine")` for a machine `home`
  owns, rather than staying `Reconnecting`, and `home`'s daemon is told
  (`MachineReached`), which keeps it, so `connect_to` of that machine
  says `Error::NotTrusted` with its words at once, never dialing it, until
  it is recorded again (paired, or joined with a new invite); one
  that turns the connection away for now (it already has 8 connections with
  this key) is tried again with the growing wait (`Error::NoDaemon`
  meanwhile). Once it has reached it (said hello there and subscribed) it
  tells `home`'s daemon so (`MachineReached`, no refusal, on a connection of
  its own, in the background, at most 2 s), and again about once a
  minute while it answers and as a connection that answered to its end
  ends (but one closed with a refusal, which is told as that; those two
  only to a daemon with `Feature::MachineSeen`). The rule is
  `yori_client::reach` (`Reaches`, `REACHED_EVERY`), which the command
  line follows too for a connection it holds itself
  (`reach::keep_home_told`: `yori invite --on`'s wait on joins, any
  command's connection while it lasts; `yori attach --on` goes through
  `Client`), so both refresh once a minute. A command's connection is
  closed as the command lets go of it, never left open to its exit; one
  that attaches next on a connection of its own (`yori join`, `yori new
  --on`) waits until its first connection's end is told (`Conn::close`),
  so that end never lands after a refusal its attach is told and forgets
  it (S-035, its cli kind). What a client tells its
  home's daemon of a machine, reaches and refusals, goes one at a time in
  the order told, so a reach never lands after a refusal and forgets it.
  Across clients nothing orders them, so each reach is told with its kind
  (`ReachedMachine`: `GotIn` as it is reached, `Answering` once a
  minute, `Ended` as it ends; `reach::Told`), and the daemon lets only
  `GotIn` forget a refusal: another client's connection that ends just
  as one is refused never undoes it. So the daemon keeps when the machine was last reached, to within about a
  minute however the client ends, with a write at most every 30 s per
  machine, never one per keepalive.
  `client.machines()` (on a client of this machine's daemon) lists them:
  each `Machine` with its name, fingerprint, addresses, what it `Gives`
  this home there (`Owner`, or `Sessions` of `GivenSession { session,
  name, role }`), `let_in` (the letters this home's daemon keeps: who let
  this home in there, `Letter { device, covers, machine_itself }`, kept
  with a pairing or handed with a join's record by `record_joined`) and
  `last_seen`, when a client of this home last reached it, as its daemon
  keeps it (a time by this client's clock: the daemon says how long ago by
  its own, counted from when the list came, so no two clocks are compared;
  `None` if none has, or from a daemon without `Feature::MachineSeen`; a
  list read again that says the same keeps the same time, so it isn't a
  change). `seen_words(age)` says it as every client does ("seen 3 min
  ago"), and `seen_changes(age)` when those words next change.
  `client.key()` is this machine's `ThisMachine { name, fingerprint }`.
  `client.forget(machine)` dials it no more (`yori machines rm`; "Remove…"
  and "Leave" in the sidebar). `Fingerprint::parse` reads one back from its
  16 hex digits. `client.add_machine(key, name, addresses)` dials the
  machine of a pasted key from then on, as an owner of it (`MachineAdd`,
  `yori machines add`, on a client of this machine's daemon; the key as
  `yori key` prints it, spaces around it ignored; no address is refused);
  that machine decides whether it lets this home in. `Options::find_yori()`
  is the `yori` the client would start the daemon with, and
  `peer_text(text)` makes what another machine says safe to show.
  `client.leave_for_good(session)` (`Feature::LeaveForGood`, protocol
  version 11) gives up this home's role in a session shared with it; an
  Owner of the machine is refused.
- **Exec and git** (`Feature::Exec`). `client.exec(Exec { argv, cwd, env, stdin, timeout })`
  runs a command on the machine without a terminal, on a channel of its
  own whose credit is granted back as its output is taken, and returns
  `ExecOutput { code, signal, timed_out, stdout, stderr, stdout_cut,
  stderr_cut }` (at most 1 MiB of each stream, kept to that by the client
  too, whatever a daemon sends, and said cut); dropping the future
  closes the channel, which ends the command there (the `Close` waits
  for room when too much is waiting to be sent, never dropped), and a
  channel the daemon closes before saying how the command ended is
  `Error::Refused`, with nothing more sent on it. The daemon decides:
  an Owner of the machine only. `client.has_git()` runs `command -v git`
  there; `client.git(folder)` reads a folder in one exec (`git rev-parse
  --show-toplevel`, `status --porcelain=v2 --branch -z`, `diff --numstat
  -z HEAD --`, each `--no-optional-locks -C <folder>`, in the C locale,
  ended after 10 s) and returns `GitRead::Repository(Status)` (its root,
  branch, head, upstream, ahead and behind, the added and removed lines
  of tracked files against `HEAD`, each file's status and counts, and
  whether the output was cut), `NotARepository` or `NoGit`; another
  failure is `Error::Refused` with git's reason. `yori_client::git` has
  the parser, tested over recorded output. For the changes view:
  `client.git_changes(folder, Compare)` reads the status (each new file
  listed) and the staged, not-staged and new files' patches (`diff -M
  --full-index`, the first 200 new files' contents, whatever their
  names), or the branch's patch since its merge base (with the default
  branch, picked as the daemon's worktrees list picks it: an
  `origin/HEAD` that names no branch counts as none, and `main` or
  `master` is taken), or
  (`Compare::WorkingTree(ComparedWith)`, the worktrees tab's) the
  working tree's patch since what that machine's daemon compared
  the worktree with, as its list says (`worktrees::ComparedWith`: the
  merge base's commit, its own commit, or nothing), and then each new
  file: this read finds no base of its own, so the diff shows the lines
  the list's counts count (a commit the
  repository no longer has is git's failure, said), into
  `ChangesRead::Repository(Changes)`. Each section of the read's output
  starts with a marker holding a nonce new each read, so a file's
  contents (a NUL past git's first 8000 bytes, a marker of its own) never
  split one. Before any diff, a read of what isn't committed gives each
  not-staged and each new file its work-tree facts (`Changes::work_ids()`:
  its kind, exec bit, and the blob id of its bytes as they are, never
  through a filter, or a symlink's of its target), and each status entry
  its index entry (`File::index`); a file over 64 MiB, or past 1 GiB
  hashed in one read, gets no id (`WorkTree::TooBig`), its size read by
  `stat`, never by reading it. New files are listed from `git ls-files
  --others`, each once. `FileDiff::whole` says a file's patch came whole
  (not the one a cut ended in). `git::diff` parses patches byte for byte and makes one
  hunk's patch again from the bytes git wrote: a line that isn't UTF-8 is
  shown with U+FFFD and staged as it is (`Line::bytes`).
  `client.git_write(root, &Write)` stages or unstages a hunk (checked
  against the ids as read) or a file, every git there taking a path as
  the file it names, never a pattern (`--literal-pathspecs`: staging `*`
  stages the file called `*`), commits (`Write::Commit`, 60 s) or
  switches branch (`Write::Switch`, never forced), returning what git
  made or `Error::Refused` with git's own reason.
  A `Changes` is read through its accessors (`status()`, `unstaged()`,
  …), so nothing outside the crate builds or changes one, but a test, with
  the `test-hooks` feature (`status_mut()`, `set_cut()`, …).
  `client.git_write_list(root, &ListWrite)` stages (`Changes::stage_list`)
  or unstages (`Changes::unstage_list`; `ListWrite::list()` and
  `ListWrite::paths()` say which and what) any number of paths in one exec, the
  paths on its input (`list_fits` says whether they fit its 1 MiB) and
  `xargs -0` handing them to `git add --` or `git reset -q --`, never
  with none; staging passes over a path gone since the read (or a file
  now a folder, or a nested repository that is no longer one) and says
  how many (`Listed::gone`), and a path whose name isn't UTF-8 is never
  sent (`Listed::unnamed`; the read tells it apart from a UTF-8 name with
  a U+FFFD of its own, `Changes::names_exactly`).
  `Changes::discard_file` and `Changes::discard_hunk` give the discard of
  a not-staged file or hunk as that read showed it, or why not
  (`NotOffered`); `client.git_discard(root, &Discard)` makes the work
  tree match the index, never writing the index (a changed file written
  back, a new one deleted with the folders it empties, a deleted one
  restored, a hunk applied in reverse), after checking the index entry,
  the work-tree facts and the diff's ids are the read's, and refuses
  (`NotDiscarded::Changed`) when they aren't, putting back anything it
  moved. The index's copy is written beside the file and linked into
  place, never over a file, so a failed write leaves the file as it was;
  a set-aside copy that can't go back is kept and named
  (`NotDiscarded::Kept`). A hunk is discarded only from a file whose
  filters and line endings give its bytes back (`NotRoundTrip`
  otherwise, nothing written);
  `client.git_branches`
  lists them; `git_blob` and `git_sizes` read a blob and a binary file's
  sizes. The git menu's actions are `Write::Action`
  too (`git::action::Action`): `remote` (pull `--ff-only`, push, publish,
  fetch: never prompting, 120 s), `stash` (save, apply, pop, drop; its
  git takes pathspecs as git does, or `-u` would leave the new files
  behind), `branch` (rename, delete `-d`, merge `--no-edit`, aborted if
  it conflicts) and `last_commit` (amend, undo; both refused when `HEAD`
  is on its upstream); `Action::terminal_argv` is the same git command
  for "Run in a terminal". A changes read also gives `Changes::facts`
  (remotes, stashes, `first_commit`, `head_on_upstream`, `head_is_merge`) and
  `Changes::conflicts` (each unmerged file's diff against this branch's
  side, read with `git diff --ours`), and `Branches::tracked` the remote
  branches a local one tracks. Every one is an exec there, bounded (10 s
  unless said, 1 MiB of output, 1 MiB of input). No protocol change: it is the protocol's `Exec`. `Options::dialing`, a semaphore, bounds
  how many machines are dialed at once, every dial (the first and each
  redial) waiting for a permit.
- **How a machine is doing**: `client.state()` gives `MachineStates`, the
  state now (`now()`) and each change (`next()`): `Local` for this machine's
  daemon; for another, `Connecting` (dialing it, at first or again), `Online
  { rtt, path }` (its round trip said again when it moves by a tenth, and
  its path whenever it changes: the client's own
  connection's fact, never the daemon's): `Path::Direct { at, lan }`
  (where its packets go, and whether that is a private address on the
  subnet of one of this machine's interfaces, read by the process from
  the system once for each address: `SystemNetworks::on_a_lan`),
  `Relayed { relay }` (the relay this home dials it through, as a person
  reads it), or `MovingToDirect { relay }` while a move of this
  connection to a direct path is under way (only the end that dialed
  begins one, so the client knows it at once),
  `NotAnswering` once nothing at all has come from it for 10 s (not even a
  keepalive; before its idle timeout ends the connection), `Offline {
  why, last_seen }` when a dial failed (`last_seen`: when this client
  last heard it; what this home's daemon keeps is in `machines()`, and
  the app shows the later of the two), or `NotTrusted { why }` once it
  has refused this home's key (it is then tried no more): when a dial is
  refused, or at once when an open connection is closed with a refusal, as a
  machine closes one whose key it stops trusting, and kept by `home` from
  then on. A machine that is up with no daemon listening says so, and on
  Linux that is acted on at once (protocol.md, "Nothing listens there"): a
  dial to it fails as it is made, and a machine whose daemon stops while it
  stays up is `Offline` on the next datagram sent to it (a keepalive at the
  latest), never `NotAnswering`. On an open connection that word is a hint,
  since anyone can forge it: the machine is `Offline` at once (keys typed
  meanwhile bounded as while `NotAnswering`), and the client dials it afresh
  beside the connection. Refused again at every address: the connection ends
  and the machine is dialed again with the growing wait (`Connecting`,
  `Offline`). In, at the daemon the connection reaches (it answers the
  subscription `Resumed`): `Online` again, the connection kept and nothing
  attached again. In, at another daemon: the fresh connection takes the old
  one's place as it is (`Online`, the attachments attached again, no third
  dial). Anything else (silence, a daemon that takes none now, another key):
  the connection is left to its own timers, `Online` or `NotAnswering` as it
  is heard. On macOS, and whenever the network is cut, the timers decide as
  before. A machine whose daemon restarts says so as it closes the
  connection (protocol 31), and is `Connecting`, never `Offline`, while it
  is dialed again through the moment nothing takes a connection there, for a
  handshake's 10 s from when it closed; with no daemon back by then it is
  `Offline`, at that moment. It is heard only while the client is kept:
  nothing polls a machine nobody wants. How it is heard is asked at most
  every 2.5 s (half a keepalive), and until the 10 s of silence would be
  reached, so `NotAnswering` is said within 2.5 s of them and the round
  trip read again at that cadence; an idle client wakes about twice in
  5 s (the idle app's CPU).
  The silence is counted from the machine's last acknowledgement when
  that is the last thing heard. While it isn't answering each look sends
  it a small packet it must acknowledge, and the first acknowledgement
  after the silence wakes the client at once, so `NotAnswering` clears
  within a look and a round trip of the network coming back (protocol.md,
  After an outage).
  `yori attach` asks at the same cadence (both use the transport's
  `hearing_every`), so its "isn't answering" comes at the same time.
  Another machine has 10 s to greet a client and to start answering its
  subscription; a long snapshot is then waited for as long as its bytes
  keep coming, given up on only after 10 s with none.
- **Keys typed blind**: while a
  machine is `NotAnswering`, an attachment passes at most 64 KiB of keys
  to the connection from when it stopped answering (counted as `yori
  attach` counts them: the bytes of the `Input` messages put on the
  connection, a message that would go past 64 KiB refused whole, the count
  starting over once the machine is heard again); they go on that connection in order and arrive if
  it heals. More are refused, `Error::KeysNotSent` ("not connected: keys
  not sent"), for the pane to say. Keys typed for a connection that ended
  are never sent on the next one. The count is of the keys the app
  passes (`Attachment::input`), as before; while the machine isn't
  answering the attachment merges them into `Input` messages of at most
  8 KiB (`MERGED_INPUT`; one bigger goes whole, alone), in order, never
  across another call or past a signal key, and keeps the one still
  filling until it is heard again (`v17::attachment::Keys`).
- **Nearby and pairing**:
  `client.nearby()` lists the machines announcing on the LAN (`Nearby {
  name, fingerprint, addresses }`, found by this machine's daemon within
  3 s). `client.watch_nearby()` has that daemon watch them instead
  (`Feature::NearbyPushed`, protocol
  30): a `NearbyWatch` whose events (`next()`) are `Watching` (the
  daemon looks now: none known yet), `Found(Nearby)` (found, or what one
  announces changed: it replaces the one with its fingerprint),
  `Gone(fingerprint)`, `Away` and `Ended(why)` (the daemon refused:
  `lan = false`, or it is now an older build; or its looking ended by
  itself, `NearbyEnded`, in its words; nothing follows, and a fresh
  watch has it look afresh), each as
  the daemon tells it, with nothing asked again. The watch outlives a
  connection: when the one it was asked on ends it says `Away` (a fact
  of the transport, which the client crate knows: the daemon looks no
  longer for all this side knows, and nothing it found is known), and
  it is asked again on the next connection once the daemon answers
  (`Watching` again), as an invitation is waited on again. Dropping it
  closes its channel, and the daemon stops looking. A daemon that
  doesn't tell them is refused in the client crate, never asked
  (`can(Feature::NearbyPushed)` says which): `nearby()` asks it.
  `client.open_pairing()` opens a pairing window on the client's
  machine and `client.pair(address, PairWith { key, fingerprint, both, name
  })` pairs it with the machine at `address` (`fingerprint`: the one it
  announced nearby, any other key refused in the handshake); each gives a `Pairing` whose events
  (`next()`) are `Code { peer, both, code }` (the code's `Debug` prints
  `[secret]`; `code.shown()` is `482 · 913`; `peer.key` is the other
  machine's whole device key), `PeerConfirmed`, `Paired { name,
  fingerprint, let_in_by }` (`let_in_by`: the device that let this
  machine in there, as the other side named it, kept by the daemon
  already; none from a dialer without "both"; a machine paired that is an owner of this one now, by
  this window or a dial with "both", is first remembered in this home's
  chat folder as let into every chat of this machine's sessions; a `Notice`
  after it says when it couldn't be), `Refused(why)`, `Notice(why)` (a
  window's news of an attempt turned away or ended before its code) and
  `Closed(why)`, answered with `confirm(yes)`, which answers the code shown
  last (refused before any code has been shown: an answer is always to a
  code the person saw). Dropping it closes it (a window closes). The daemon
  does the pairing: it dials, runs the exchange and records what both people
  agreed to (`client.can(Feature::Pairing)`).
- **Sharing**. On a client of this machine's daemon:
  `client.invite(&session, role, expires)` (an Owner of the machine; a
  `Viewer` or an `Editor`, never an `Owner`; 1 s to an hour) gives an
  `Invitation`: its `code()` (`otter-lamp-49-river`, shown once: the
  daemon keeps only a salted verifier of it; whatever machine the joiner
  reaches can learn it, so the comparison is what protects), its
  `invite()`, and `next()`'s
  `InviteEvent`s: `JoinRequest { join, name, fingerprint, code, key }`
  (show the six digits and ask; nobody comes in unasked; `key`, the
  joiner's whole device key, from a daemon of protocol 39), answered with
  `confirm(join, yes)`, then `Joined { join }` (told once this home's
  chat folder remembers the joiner as let into the session's chat: keep
  the invitation until it says so) or `NotLetIn { join, why }`, `Notice(why)` (connections turned away before they said what they
  were for: someone joining may have to try again), and `Ended(how)` once
  the invite lets nobody in any more, an `InviteEnd` for the caller to
  word: `Used { by }`, `Expired`, `Revoked` (taken away),
  `Failed` (revoked after three failed joins), `SessionEnded`,
  `Disconnected` (the connection ended: nobody here waits on it now), or
  `Said(why)`, an older daemon's words. Dropping it stops waiting: nobody can join with the code then, and its channel is closed (a connection has at most 256 open; until 2026-11-12 one dropped before hearing its invite end stayed open, and 256 of them refused every invite after).
  `client.invites()` lists the live ones (never their codes),
  `client.revoke(&id)` takes one away. `client.join(code, at, name)`
  joins another machine's session with a code someone gave you: the
  `Joining` has the `code()` (six digits) to compare and the machine's
  `fingerprint()`; `confirm(yes)` waits for the inviter's answer and
  gives `Joined { machine, session, session_name, role }`, the machine
  then in this home's `machines()` (reach it with `connect_to`), or the
  reason it was refused (nothing recorded). `client.trust()` lists who may
  connect here (`Trusted { devices, members }`);
  `client.untrust_preview(who, session)` says what removing someone ends
  (their sessions, connections, what they watch and drive) without
  changing anything, and `client.untrust(&preview)` removes exactly that
  key, answered once their connections have lost it.
  An `Invitation` outlives the connection it was made on: when that ends, it
  waits on its invite again (`InviteWait`) once the machine answers, and
  says `InviteEvent::Ended` only when the machine says it ended (it expired,
  was used, was taken away) or the client was closed. Whether it expired is
  the machine's to say, never this machine's clock, which may run ahead of
  it. An `Invite`'s `expires` is the time left as the machine counted it
  when it answered (`InviteInfo::expires_in`, protocol 20) from this
  machine's now, so a countdown needs no other clock; from an older
  daemon, by that machine's clock.
  `client.access_changes()` (`Feature::AccessNews`, on a
  client of an Owner of the machine) gives `AccessChanges`, whose
  `next()` comes once who has access there changed (once however many
  times meanwhile; `None` once the client has shut down): each time the
  daemon says its trust store or its invites changed
  (`AccessChanged`, which takes no `seq`), by this client or any other,
  and after every fresh snapshot and resume, when it may have meanwhile. Nothing of it comes with it:
  read `trust()` and `invites()` again. Nothing is polled.
  **The latest release** (protocol 33,
  `Feature::Release`, on a client of an Owner of the machine):
  `client.latest_release()` gives `LatestRelease`, whose `now()` is the
  newest signed release that machine's daemon told last (`0.4.18`), and
  whose `next()` comes once that has changed (the latest, if it changed
  several times meanwhile; `None` once the client has shut down). It is
  `None` until the daemon tells one: before its first check has
  succeeded, with `check_for_updates = false` there, and for a member
  who isn't an owner. What was told is kept through a reconnect, until
  the daemon tells again as it welcomes the next connection (that it
  knows of none, perhaps). It may be older than, or the same
  as, what the machine runs (`client.version()`): compare the two as
  versions (`yori_proto::release::is_newer`). Nothing is asked or
  polled, and the crate never contacts the releases' host.
  **The daemon's build**: `client.build()` gives `BuildTold`, whose
  `now()` is the build the daemon's welcome said on the connection now,
  `Build { release, build, made }`,
  `made` one of `Made::Unsaid`, `Made::Released { commit }` and
  `Made::Local { commit }` (`build.shown()`: `0.1.3 (a1b2c3d)`, `0.1.3
  (a1b2c3d, local build)`, or the release alone for a daemon of 0.1.2,
  which doesn't say), nothing asked, and whose `next()` comes once that
  differs from the build it last gave (`None` once the client has shut
  down). Every change of build reconnects: a hand-over's daemon exits, a
  restart in place closes its clients' connections at the exec, and a
  stopped daemon's go with it; the next welcome says the new build. A
  daemon of 0.1.1's welcome says none: an Owner's client asks its
  `Status` once on each connection and gives the build it says (the
  commit read from its version's stamp) while that connection is the
  client's. It is `None` while there is no connection, and on a member's
  client of 0.1.1, which is refused `Status`; `client.version()` asks
  `Status` for the same.
  **The files not read** (on a client of an Owner of the machine):
  `client.files_not_read()` gives `FilesNotReadTold`, whose `now()` is
  what that machine's daemon said last on this connection,
  `FilesNotRead { left_alone, set_aside }` (each `FileLeftAlone { kind,
  why }` and `FileSetAside { kind, copy }`, as `Status` says them), and
  whose `next()` comes once that has changed (`None` once the client has
  shut down). A daemon of 0.1.3 or later tells them as they change
  (`files-not-read-news`, which this crate's hello lists); one of 0.1.2
  is asked `Status` once on each connection, so a change while it runs is
  seen at the next connect. It is `None`, not told, while there is no
  connection (what a lost one said goes with it), before the daemon has
  said them, from a daemon of 0.1.1, which can't, and for a member: never
  an empty list when it doesn't know. `yori_client::files_not_read_lines`
  says them, one line each, in the words `yori holders` and `yori
  restart` use, for every client to show alike.
  **The connection** (every client, of this machine's daemon too):
  `client.connection()` gives `ConnectionTold`, whose `now()` is
  `Connection::Serving { nth }` while connected and serving requests (its
  `nth` connection since the client was made, 1 the first) or
  `Connection::Lost` while there is none, and whose `next()` comes once
  that has changed (`None` once the client has shut down). The client
  makes each connection again by itself: after a restart, a hand-over, or
  a stop and a start, it is `Serving` with the next `nth` once the new
  connection's listing is in, so a request then is answered at once. A
  caller that sees a higher `nth` than it last saw knows the connection
  was made again, even if it never saw it lost. This machine's state
  stays `Local` throughout; nothing is polled.
  **The session history** (protocol 22,
  `Feature::SessionHistory`, on a client of an Owner of the machine):
  `client.session_history(&session, before, limit)` gives a
  `HistoryPage { entries, more }`, the newest `limit` (at most 500)
  entries before entry number `before` (or the newest of all), oldest
  first, each a `HistoryEntry { number, at, what: Happened }` in the
  crate's types (people as `Person`, `is_you` the machine's owners);
  `session` is the session's id or name, or the id of a removed one whose
  history is kept, `client.ended_sessions()` listing those
  (`EndedSession { id, name, ended, entries }`). A member is refused as
  for a session they may not see.
  `client.history_news()` gives `HistoryNewsList`, whose `next()` (or
  `try_next()`) is `HistoryNews::Entry { session, entry }` for each new
  entry of any of that machine's sessions as it is recorded
  (`HistoryAdded`, no event), and `HistoryNews::ReadAgain` after every
  snapshot or resume (entries aren't kept for resuming) or when a slow
  reader fell behind. Nothing is polled. **Their words**
  (`yori_client::history::words`): one
  line per entry (`line`: "kai took control of api/1 from laptop"), the
  people it shows, the one who did it first (`people`), and the reader's
  local time (`Local::of(at)`: `time()`, `day_heading()`, `stamp()`),
  which the app's history tab and `yori history` both print, so the two
  say the same.
  `client.set_role(who, &session, role)` (protocol 19,
  `Feature::Roles`) changes a member's role there, Viewer or Editor,
  answered once every connection of theirs has it; to a daemon without
  `"roles"` it is refused at once, saying that machine's `yori` is older,
  with nothing sent. Every one of these works on a client of another
  machine (`connect_to`) for an Owner of it, as on this one (the contract
  test `an_owner_at_another_machine_invites_changes_a_role_
  and_removes_over_the_network`).
- **`client.sessions()`** gives a
  `SessionList`: the sessions and their terminals now (`now()`: id, name,
  folder, command, title, size, state, driver, watchers, kept, and its
  foreground `program`: `Program { name, script }`, by name only, while
  its program runs and the daemon knows it; sessions.md,
  Terminals), then the
  list again each time it changes (`next()`). States are running, exited
  (with its code), unreachable and lost. A terminal started elsewhere (the
  command line, another client) shows at once; one whose program ended
  stays listed, exited, until it is removed; who drives and who watches is
  listed for every terminal. Each `Session` has `role`, the role this
  client's grant gives it there now, as its daemon says and keeps
  current (every daemon able to connect says it: a session sent without
  one is left out of the list and logged, never the whole list), and
  each `Member` `is_you`.
- **`client.machine_list()`** (on a client of this
  machine's daemon, an Owner of it) gives a `MachineList`: the machines
  this home dials as last read (`now()`, `None` before the first read),
  then the list again each time it changes (`next()`). It is read once,
  then again whenever the daemon says they changed (`Change::Machines`:
  one added, removed, renamed, its addresses or its SSH address changed,
  or a refusal kept or cleared, by any client of this home, the command
  line's included) and
  after every fresh snapshot (a reconnect, which says nothing of them);
  a read that finds no connection is made again on the next one. Nothing
  is polled. A client of another machine closes its connection when it is
  dropped (the last of it, its attachments and lists), waiting at most
  500 ms on a thread of its own for the close to go out, so that machine
  hears at once rather than at its idle timeout; **`client.close_now()`**
  does the same at once, whoever else still holds the client: it is never
  reached again, every request waiting on it and every one after is
  answered `Error::Closed`, and its attachments end (the app calls it when
  it stops keeping a machine).
- **A machine's relay** (protocol 38).
  Everything that dials a machine with the home's key goes through one
  rule, `yori_relay_client::Dialed`: its addresses, and its home relay
  at once when this home has the relay on for it, keeping the first
  path whose handshake finishes; only the machine's own key may answer.
  A client of another machine reads how its home lists that machine
  again before every dial after its first, so a client the app keeps
  for as long as it runs dials the machine as the home lists it now
  (its relay turned on or off by any client of the home, the machine
  at another relay) from its next dial; the connection it has goes on
  as it is. A client of another machine this home owns is told that
  machine's home relay as it connects (`client.home_relay()`: the
  relay and the machine's `y1:` address, or `None`), and passes it on
  to this home's daemon when it isn't what the home lists, so the home
  keeps where the machine is reached current; from a machine this home
  only joined as a member it is ignored (only an owner's home keeps it).
  `client.set_relay(on)`, on such a client, turns the relay on or off for
  the machine at both ends: the machine is asked to let this home in through
  its relay (it is at its relay from then on), then this home's daemon is
  told to dial it through the relay; a machine that uses no relay refuses on
  in its words, and off changes nothing there; a client that reaches the
  machine through its relay now is refused off (it would be cut off);
  and a client of this machine's own daemon has no machine to turn it on
  for. `client.join(code, at,
  …)` takes a `y1:` address for `at`, dialed by the one joining rule
  `yori join` uses too (`yori_client::reach::joining::JoinAt`), and
  `client.record_joined(joined, at)` records a machine a join made
  outside `client.join` reached (`yori join`'s, which also tries the
  machines nearby), as `Joining::confirm` does: in one ask (the relay's
  `MachineAdd`), dialed through its relay when joined at a `y1:`
  address, at its address with its relay kept off when joined at one.
  The listing (`Machine::relay`) carries each machine's
  `Ok(MachineRelay { shown, on, relay_only })`: its home relay as a
  person reads it (never its pin), whether this home dials it there, and
  whether only its relay reaches it from here (the home's fact); or
  `Err(NoRelay)`, why it has none, as it told (`Off`, or `Unnamed`: left
  at Yori's hosted relay while it has no name);
  `None` while it told nothing. `client.home_relay()` is the same
  (`Ok(HomeRelay)` or `Err(NoRelay)`). A client of this machine's own
  daemon is told this machine's home relay, or why none, too and keeps
  it, telling nothing, and is told
  whether this machine goes direct (`client.direct_paths()`, a
  `DirectPathsTold` with `now()` and `next()`: `DirectPaths::On` until
  its daemon says `OffNetworksUnreadable`). `client.invite(session,
  role, expires, JoinFrom::Anywhere)` makes an invite for someone
  outside its machine's networks (`Invite::anywhere`, the `y1:` address
  they join at; `JoinFrom::Networks` as before), and
  `client.open_pairing_anywhere()` a pairing window for anywhere
  (`Pairing::anywhere()`); a machine that uses no relay refuses both in
  its words. `yori_client::read_key_address(text)` reads a `y1:`
  address as `pair` does: the relay it names, or why it isn't one.
- **SSH addresses** (protocol 15): each `Machine`
  has `ssh`, its `SshAddress { address, port }` or `None`;
  `client.set_ssh(machine, Some(address))` sets one (on a client of this
  machine's daemon, an Owner of it; `None` takes it away), refusing one
  that can't be an address before asking (`SshAddress::problem`, the
  daemon's own rule), the daemon deciding; every client's `machine_list()`
  hears it.
- **Renaming a machine**: `client.name_machine(machine,
  name)` calls a machine this home dials `name` here (on a client of this
  machine's daemon, an Owner of it: `MachineName`, as `yori machines name`
  sends it). `machine` is its name or a fingerprint prefix of at least 8
  hex digits; the app gives its whole fingerprint, never its old name.
  The daemon's rules decide, and a refusal comes back in its words
  (`Error::Refused("another machine is already called \"studio\"")`),
  changing nothing; every client's `machine_list()` hears a rename.
- **Structure** (`client.can(Feature::Structure)`).
  Each `Session` has its `structure: Structure { tabs, read_only }`, as
  its machine's daemon keeps it: `Tab { id: TabId, root: Node }`, each
  `Node` a `Pane { id: PaneId, terminal: TerminalId }` or a `Split { id:
  SplitId, axis: Axis (Right, Down), ratio: Ratio, first, second }`
  (`Ratio::new(share)`, `None` for a share that isn't a number, and
  `share()`; kept in ten-thousandths so every device draws the same
  split), with `pane_of(terminal)` and `tab_of(pane)`. Since two homes
  (`Feature::Shared`) only a shared session has one:
  `Session::shared` is `true` while a person other than its
  machine's owners has a role in it, `false` while solo (no tabs
  there, and an edit refused: `api isn't shared: its tabs are each
  device's own`); every daemon able to connect says it. A shared
  session's first tabs come from an Owner's
  device (an Editor's edit is refused until then: `api's tabs come from
  its owner's device first`). A
  session no app has opened has no tabs: the app gives it its first with
  `Arrange::Begin` (its terminals side by side, or the tabs `layout.json`
  kept), refused if it has some already (the machine's are
  kept). `client.arrange(&session, edit)` makes one edit, `Arrange::Begin`,
  `AddTab { tab, pane, terminal, before }`, `CloseTab`, `MoveTab { tab,
  before }`, `Split { pane, axis, split, new, terminal }`, `ClosePane`,
  `SetRatio { split, ratio }` or `Show { pane, terminal }`, each naming
  ids, the new ones made by the app (`TabId::fresh()`, `PaneId::fresh()`,
  …) so it can draw the edit at once and know it in the daemon's change.
  A client must never use an id again in its session, even once what it
  named has gone: always `fresh()`. That is a rule for clients to keep;
  the daemon doesn't enforce it. It refuses only an id in use now, and an
  id used again after what it named went makes its refusals name the
  wrong thing (it says what took a gone id from the last 256 it
  remembers). It returns on the daemon's answer, which comes only after the
  change has reached this client's session list, so the list has it by
  then (even if another device has changed it again since: nothing waits
  for the list to show the edit). Or it returns with the daemon's reason
  (`Error::Refused`: `that pane was closed on desktop`, `only owners and
  editors change pair's layout`, a bound). While another machine isn't
  answering it is refused at once (`build isn't answering: …`), never
  queued. `client.pins()` gives a `PinList` (`now()`, `next()`) of the
  machine's `Pins { pinned: [Pinned (Pin { id, folder }, or Group { id,
  name, pins })], read_only }`, `None` where this home isn't an Owner of
  the machine (a member is never sent them); `client.edit_pins(edit)`
  makes one edit (`PinEdit::Pin { pin, folder, before }` (the daemon
  resolves the folder there and refuses what isn't one), `Unpin`, `Group {
  pin, onto, group }`, `Ungroup { pin, before }`, `Rename { group, name }`,
  `Move { item, before }`, items named as `PinItem::Pin` or
  `PinItem::Group`), returning on the daemon's answer, after `pins()` has
  the change. Ids read back what
  they print (`TabId::parse`), for this device's own files.
- **`client.start(StartTerminal { session, folder, command, size, keep, conversation })`**
  starts a terminal in `session` or a new folder-named session, returning `Started` once listed.
- **`client.fork_conversation(terminal, size, keep)`** takes a stable `TerminalId` and starts a
  native fork in a new private session in the same folder, returning exact `Started` IDs immediately.
  Its `ForkError` distinguishes refusal from uncertainty; without the capability it asks for an update.
- **`client.end(terminal)`** waits for the list to show it ended.
  **`client.remove(terminal)`** refuses a running terminal and waits for an exited one
  to leave the list. **`client.keep(terminal, keep)`** changes whether it is kept.
  **`client.leave(session)`** ends every attachment there and leaves the terminals running.
  While the daemon is away, requests fail at once with `Disconnected` or the last error reaching it.
  A fork is never retried after a lost answer.
- **`client.attach(terminal, size)`** gives an `Attachment`; a terminal is
  attached at most once per client at a time. Its events, in order: the
  terminal's `Size` and a `Redraw` first, then `Output`, `Driver` (who
  drives, `is_you` when it's this client; before the new `Size` when one
  change brings both), `Watchers` (who has it attached: its presence),
  `Looking` (who of them looks at it now, each connection on its own, as
  their clients said; protocol 16), `ControlRequested` (to the
  driver: someone asks to drive), `Asking` (who asks the driver now: from
  protocol 20 the window each asked from, in the order the daemon keeps the
  asks; before, every window of each asker), `ControlMoved(ControlMove {
  from, to, how })` (protocol 20, `Feature::ControlNews`: control moved,
  after the `Driver` that shows it; each `Person { name, fingerprint, is_you
  }`), `KeysGoNowhere { driver }` (this client's keys went
  nowhere, once a streak), `NotNow { by, seconds }` (an ask refused while
  a "Not now" holds; an older daemon's comes as `Error`),
  `Approximate`, `Unreachable` and `Reachable`,
  `InputTakenAgain(why)` (the daemon had refused this client's keys,
  too much waiting for the program, a notice said so, and takes them
  again: news, not a refusal, so the app cuts no paste and clears the
  refusal it showed), `InputRefused(why)` (one input wasn't delivered and
  nothing stays refused: the app cuts a paste going out and shows it
  until keys go again; both in the words they always had, whether the
  daemon said them in words or, from protocol 20, as a `Notice`),
  `Exited(code)` or `Lost` (nothing follows; the list already says so
  when it comes), `Detached(why)` (the attachment was closed because this
  client left the session, or the daemon took the session away, with its
  reason: `your access to pair was removed`; the terminal keeps running;
  nothing follows),
  `Reconnecting` (a `Size` and `Redraw` follow once it has; if attaching
  again is refused, an `Error` saying why and nothing more), and `Error`
  (what the daemon refused, in its words).
  **`client.attach_with_history(terminal, size)`** (`Feature::History`,
  protocol 12) is the same with the terminal's history first: between the
  `Size` and the first `Redraw` come `History(bytes)` pieces, in order (the
  last may be empty): fed to a screen made fresh at that size, then
  `yori_vt::Screen::end_history`, and the `Redraw` applied to that same
  screen, they make its scrollback. Fed bytes are granted back as output's
  are, so a slow link takes them at its own pace. Attaching again after a
  reconnect never asks for it. A redraw
  always comes after the size it is at: after catching up, the new
  driver and size, then the redraw. Who drives, who watches, who looks and the size
  are told as the latest when they change several times before the app
  reads them; a member's ask to drive waits once,
  and at most the latest 16 errors wait. Its calls never wait: `input`,
  `resize`, `take`, `hand_back` (`HandBack`, the daemon deciding to whom;
  `ReleaseControl` to a daemon without `Feature::ControlNews`),
  `give(member)` (hand it over to
  someone watching) and `look(looking)` (whether this
  client's person looks at it now, said to the daemon only once it has
  stayed 150 ms, a change back within that saying nothing, and said again
  by itself after a reconnect, since the daemon forgets it with the
  channel) queue for the daemon, at most 1024 waiting
  (`Attachment::QUEUE`); one more is refused with `Error::Busy` and
  nothing is queued (`Error::Closed` once the attachment has ended).
  Control is per terminal: one client may drive several terminals and
  watch others. `fed(bytes)` says what the pane fed its screen: credit
  for more. `detach` (or dropping it) leaves; attaching the same
  terminal again at once waits for its channel to close. `close()`
  leaves and waits until the daemon has closed the channel (2 s at most;
  at once while there is no connection), and `client.close()` waits until
  another machine has been told the client has gone (500 ms at most): for
  a process about to exit, `yori attach`: the close waits for room when
  too much is queued, so it is always sent, after every key queued
  before it, and is answered at once when the terminal has ended or its
  channel was closed meanwhile. `input_wait(bytes)` is `input` that waits
  for room instead of refusing (`Error::Busy`), for keys read from a
  stream: `yori attach` uses it, so a paste bigger than the queue over a
  slow link holds up its reading of your keys and none is lost (the app
  keeps `input`). A terminal is attached again after a reconnect
  by its id: from a daemon of 22, the id `Attached` named,
  whatever any list says at its address. From an older daemon, one attached
  by its id (the app's panes) keeps that id, and one attached by its address
  (`yori attach pair`) takes the id the list gives a running terminal at the
  address `Attached` names, else keeps the address (its known limit: a list
  that lags names a removed one). The
  daemon decides who drives and whose keys and size reach the terminal.
- **Who is at an attached terminal, for every client** (D27). `Presence`,
  fed each of an attachment's events (`presence.apply(&event)`), keeps who
  drives (`driver`; `told` once it has been said since attaching), whether
  this connection leads (`lead`), who watches, looks and asks (`watchers`,
  `looking`, `asking`), and answers what every client asks of them:
  `is_driving()`, `leads()`, `is_asking()`, `askers()` (who asks this
  person, the driver, one per person, the first first, in the daemon's order
  of asks from protocol 20), `others()` (who watches but isn't you),
  `role()` and `takes_typing(may_drive)` (D26's first key).
  `presence.news(&event)` says what of an event is news to this client's
  person (`ControlNews`): someone took control from them, handed it to them
  or back, made them a viewer, or stopped driving with nobody after them;
  their ask turned down (by whom, else whoever drives), unanswered or moved
  to a new driver; someone's ask of them unanswered. What they did
  themselves, from any window, is never news. The app's panes and `yori
  attach` keep one per attached terminal, so they can't disagree about any
  of it, and say it in words written once here (`news.words(person,
  terminal)`, `not_now_words`), each naming people and the terminal its own
  way. `Options::start_again` (default yes) says whether, once the
  connection to this machine's daemon has ended and none comes back, the
  client starts one again: `yori attach` says no (below, "Reconnecting").
- **A daemon a test plays** (the `test-hooks` feature):
  `yori_client::fake::client(version, me)` gives a real `Client` of a
  daemon the test plays on an in-memory connection, of any version from
  17 to this build's (it says that version's capabilities, each known by
  the version it came with), and `fake::attach` attaches it; the test reads what the
  client sends (`next`, `next_on`) and sends what it likes
  (`yori_client::fake::proto`'s messages). The `Status` an Owner's client
  asks once on each connection is answered as 0.1.1 does
  (`fake::as_0_1_1`) and passed over, never handed to the test. `yori
  attach`'s tests hear one such daemon as the app's pane does.
- It runs on a tokio runtime of its own, on its own thread. Its futures
  and channels need no runtime of the caller's, so the app awaits them on
  its own executor.

**On protocol version 4** the client keeps one
connection to the daemon. Channel 0 carries the requests, matched to
their answers by id, and a subscription to every session the connection
may see: a snapshot, then each change as an event, applied in order to
the daemon's own listing, which becomes the `SessionList`. The seq it
resumes from is the last event it applied: a resume's `Resumed` doesn't
move it, the events replayed after it do, so a connection that ends
during a replay resumes where it really got to. An event that isn't the
next seq (an Owner of the machine is sent every one) is a gap: the client
subscribes again for a fresh snapshot and ignores events until it comes. Each attached
terminal has a channel of its own; closing it detaches, and attaching the
same terminal again waits for it to close. The connection's reader never
waits: what comes on a terminal's channel goes to its attachment's task,
which always takes it, so one pane that can't keep up holds up no other
and no request. What the app hasn't read yet waits there, its bytes
bounded by the channel's credit. The client grants credit back, `Credit`
on the channel, only for bytes the app has fed (`fed`), each message's
bytes plus 64 once all of it has been fed; so a channel the app doesn't
feed takes at most its 1 MiB, falls behind, and is sent the latest
redraw once the app has fed what it had, never a backlog. A program's end
comes after the listing says so, so a pane that hears
`Exited` finds the list already saying it.

**`yori` inside a Yori terminal** is always the one that terminal's daemon
was installed as, whatever else is on `PATH` (sessions.md, the default
program). In a terminal of a scratch or preview home it is that home's.

**Starting the daemon**. When nothing answers on `daemon.sock` and
no daemon holds `daemon.lock`, the client runs `yori ls`, which starts
the daemon exactly as the command line does and waits for it to listen
(until the command line's start logic moves into the crate, after M3).
It looks for `yori` where the app says (`Options::yori`: the app passes
the one its launcher or bundle names in `YORI_APP_YORI`, else its
`YORI_BIN`), then in `YORI_BIN`, then
`~/.local/bin/yori`, then the login shell's `PATH` (`$SHELL -l -c
'command -v yori'`, with the environment `yori` would get, in a process group of its own, which is killed whole
if it takes over 5 s); not found, it says "`yori` isn't installed: run
`just install`". It never stops, signals or restarts a daemon or a
holder, and dropping the client leaves every terminal running.

**Reconnecting**. When the connection ends, each attachment says
`Reconnecting`, and the client tries again, at once and then after 100 ms
doubling to 2 s. Nothing is held for it meanwhile (D26): a terminal its
person drives with another window is still driven, and one nobody drives
any more is driven again by its pane's attach or first key. (Clients of
versions 13 to 17 said which client they were, `Instance`, so that
driving came back to them; this one doesn't.) Once it
reaches a daemon it subscribes again, resuming
after the last event it applied (the session list carries on as it was);
where the daemon can't resume it (a new epoch after a crash, or too many
changes since) it is sent `Missed` and a fresh snapshot, which replaces
the list whole, never mixed with the old. Then each attachment attaches
again at the size the pane last asked for and delivers its size and
redraw. While a daemon holds
`daemon.lock` (it is starting, or handing over) it only waits, however
long. A lock nobody holds is only a daemon that stopped for good once it
has been free for 2 s straight (between a daemon handing over and the
next taking the lock, nobody holds it for a moment): then the client
starts one, as on launch, in a task of its own that nothing cancels
half way; with `Options::start_again` off (`yori attach`) it never does,
and waits for one however long. Keys typed meanwhile go nowhere. A terminal whose program
ended during the restart is still listed, exited: attaching it again
shows its last screen, then `Exited` with its code. One that is gone
says `Lost`.


**Files**: `list_folder(path)` lists a folder of the
client's machine (absolute, or from its daemon's home, `""` for home)
and `read_file(path)` reads a file (all of it, or its first 8 MiB,
`cut`) with its `Stamp`, a transfer on a channel of its own whose bytes
are granted credit back as they come. Only an Owner of the machine may;
the daemon refuses anyone else in its words. Nothing at the path is
`Error::NotThere(path)`, where the daemon found nothing (absolute, a
relative path joined to its home), as a daemon that lists `not-there`
tells it (this crate's hello lists it); its words are the daemon's own,
`there is nothing at <path>`. A daemon of 0.1.3 or before says that in
words only, and the crate gives them as `Error::Refused`, never reading
them as nothing there. A caller marks missing what the request it sent
was about, never by comparing the path. These are the protocol's
`ListFolder` and `ReadFile`.

**Worktrees** (`yori_client::worktrees`):
`client.worktrees()` asks the machine's daemon for the git worktrees
that can be cleaned up (`Worktrees`, as protocol 35 answers it):
`ListedWorktrees { list, measured }`. `list` is the answer as it came at
once, a `Worktrees { searched_at, cut, now, generation, repositories
}`, each `Repository` (only one with a linked worktree is listed) with
its `path` (its main checkout's folder, or a
bare repository's own), `bare` (it has no main checkout), its `default_branch` (as the changes view's
"Branch vs main" picks it, or none) and its `worktrees`, the linked
ones only, never its main checkout; each `Worktree` with its `path`,
`head` (`Branch(name)` or `Detached(commit)`), `locked`, `gone`,
`made_at`, the `terminals` working there (their `TerminalId`s, as the
listing's), its `size` (a `DiskSize`: `Known(bytes)`, the disk
everything in its folder uses, as the daemon measured it; `Measuring`
in a first list while it hasn't yet; `Unknown` in a second list when it
couldn't: the app never reads a bare "no size"), and its `state`: `State::Read(Facts)`, what git read there
(`last_commit_at`; `compared_with`, what the daemon compared it with:
`ComparedWith::MergeBase { branch, commit, counts }`, the merge base with
the default branch and the counts against it (`ahead`, `behind`,
`files_changed`, `insertions`, `deletions`), `Head`, its own commit,
when there is no default branch or no shared history, or `Nothing`, on
a branch with no commit; `compared_with.counts()` is none for the last
two; and `uncommitted`), or `State::Unreadable { reason }`,
when git couldn't read it (a damaged index, a read past 30 s), with
git's reason. An unreadable worktree is still listed, with its
repository's others, and can still be asked to be removed;
`Worktree::facts()` gives what was read, if it was. The daemon found the
repositories and read every one of these itself: the app runs no git to
list worktrees and works none of them out (D27).
`Worktree::has_nothing_to_lose` is the mark's rule: nothing
uncommitted and no commit the default branch lacks, never so for a
worktree that couldn't be read or couldn't be compared.
**Sizes come when the daemon has them**:
`worktrees.is_measuring()` says the daemon is still measuring a
worktree in a list, and then, and only then, it sends the list once
more by itself: `listed.measured.list().await` gives that second list
(the same worktrees and facts, each with its size, or `Unknown` where
the daemon couldn't measure it: the last word on that list;
`second.is_again(&first)` says it is that list come again), or `None`
when none is coming (nothing in the first was being measured, or the
connection it was asked on ended first). The client crate keeps waiting on the request's id exactly
when the first list lacks a size (protocol.md, Version 35), asks nothing
again, and sets no timer; a caller that doesn't want it drops
`measured`. `worktrees::disk_size(bytes)` is the one place a size is
worded: "104 MB" (whole megabytes under a gigabyte), "19.2 GB" (one
decimal from a gigabyte), in powers of 1000, rounded to the nearest.
`searched_at` is
when the daemon last searched its home (it searches again behind an
answer once that is over 5 minutes old, so a repository made since shows
in a later answer), and `cut` that the search stopped at one of its
bounds. `now` is the daemon's clock as it answered: an age is
`worktrees.age(at)`, against that machine's clock and never this
device's, so a machine whose clock differs shows no wrong ages. A diff of a
worktree starts from what `compared_with` says (the merge base's `commit`;
its own commit for `Head`; nothing for `Nothing`), so it shows the lines the
counts count: the app never finds a base itself.
`client.remove_worktree(path, Removal { force, delete_branch })`
asks the daemon to remove a linked worktree it lists (`RemoveWorktree`):
`Ok(Removed { branch, generation })` with what became of its branch
(`BranchOutcome::NotAsked`, `Deleted { branch }` or `Kept { branch,
reason }`, git's reason), and `worktrees.is_after(&removed)` then says
whether a list was read by the daemon after that removal, whichever
arrived first and across the daemon's restarts; a `Generation` is never
compared any other way, or
`Error::Refused` with the daemon's words (and only ever the daemon's,
as everywhere in the crate: `Error::Refused` is a machine's own answer,
its daemon's `Error` reply or, for a git call, its git's reason; what
the crate finds wrong before it sends (a daemon too old for the
request, a path, folder or key it can't put on the wire, a role or a
name that can't be asked for, a machine that isn't answering), an
answer that isn't one to the request and an answer it can't read are
`Error::NotAnswered`, with the
same words; so nothing that follows a refusal, as forcing does, follows
those): git's own reason when git
refuses (uncommitted changes, a submodule, a lock), with nothing
changed, or, rarely, git's failure partway through deleting the folder,
after which a new `worktrees()` says what is left; `force` is git's
`--force`, once. A main checkout and a bare repository are always
refused. The removal goes on to its end in the daemon if the client
goes meanwhile. Only an Owner of the machine may do either, and the
daemon decides. `Feature::Worktrees` says the daemon can
(`"worktree-sizes"`), as every daemon of 0.1.1 and later does. A test's
daemon answers them as any request (`fake::client`:
`ClientMsg::Worktrees` with `ServerMsg::WorktreeList`, once or twice
under one id, `RemoveWorktree` with `WorktreeRemoved`).
**Forwards and ports** (protocol.md, Forwards and A terminal's ports; on
a client of this machine's daemon, an Owner of it: the daemon decides,
and says every refusal in its words, nothing checked first).
`client.forward(machine, port, local)` asks this device's daemon to
forward `port` on `machine` (a name, or a fingerprint prefix of at least
8 hex digits) and gives `Forwarded { forward, elsewhere }` once it
listens: `forward` a `forwards::Forward { machine, fingerprint, port,
local, listening }`, and `elsewhere` why it listens at another port than
the machine's when no `local` was asked for. `client.stop_forward(machine,
port)` stops one, `client.forwards()` asks for every one held, and
`client.forward_list()` gives `ForwardList`, the list the daemon tells
its owners after its welcome and each time it changes (`now()`, `None`
until told; `next()`). The forwards end with the daemon that holds
them, so the list is `None` while there is no connection, as
`client.build()` is, and the next daemon's own once one answers again;
nothing is polled. `yori forward` asks through these, as the app does.
Each listed `Terminal` has `ports`, the TCP ports its programs listen on
(`Port { port, address }`), kept current from the daemon's events and
empty for anyone who isn't an Owner of the machine;
`client.ports()` asks for every port the user's programs there listen
on, looked up as it is asked (`yori ports --all`).
**Chat's plumbing** (`yori_client::chat`): what a
client's chat is built on, with no cryptography (the chat itself,
below, does it with `crates/chat`). Everything is
the crate's own types, the bytes as `Vec<u8>` for the chat crate to make
and read, and the daemon decides who may (anyone with a role in the
session). `Client::watch_chat(session)` gives a `chat::Watch`, whose
`next()` tells `Watching(Status)` (`chat::Now`: `Open` with the
machine's relay identity and the chat's id, epoch, devices, the devices
waiting to be let in and where this device stands, once the session has
one; `None` with the relay identity and the id to open; `Waits`, naming
no relay; with `held`, the order of the newest item held for this device
untaken, 0 for none), then `Item` for each
thing held for this device (`Passed::ToChat`, `Welcome` or `History`,
with the order and time the machine gave it), `News(Status)` as the
status changes, and `Ended` (`End::NoRole`, `SessionEnded`, `NewKey`,
`NoSession` (the watch asked again by the session's id, or a request,
was refused: the role there is over), `CutOff { why }` (the machine lets this home in no
more), `Refused`
with the daemon's refusal as a value, or `Failed`), after which nothing
comes. The watch is kept across connections, as a watch of the machines
nearby is: `Away` when one ends, `Watching` again from the next, and
then every item the device hadn't said it took, again; when the machine
refuses this home's key as it is dialed again (it no longer trusts this
home), it ends `Failed(Error::NotTrusted)` with the words an attachment
ends with (`your access to studio was removed`), never waiting for a
connection that can't come. Dropping the
watch closes its channel. `open_chat`, `post_chat` (a `chat::Post`:
`ToChat`, `Add { commit, welcome }`, `History { to, piece }`, giving
`chat::Posted { order, at }`), `give_chat_key_packages`,
`chat_key_package` and `chat_taken` each give `Ok(Ok(..))`, the daemon's
refusal as a value (`Ok(Err(chat::Refusal))`: `StaleEpoch(epoch)` for a
commit another came before, `NoRole(device)`, `NotInChat(device)`,
`AlreadyOpen`, `NotYoursToRemove(device)`, `HoldingTooMuch(most)`,
`ProposalPosted`, `SealedChange`, `TooManyWaiting(most)`, `NotNext`
(an open whose id doesn't begin with the session's `next`), `NotKept`
(the machine's disk didn't write the change: it didn't happen),
`Waits(why)` (the chat waits on its machine), `NotStuck` (a drop of a
chat that isn't stuck), and the rest as protocol.md lists them), or an
`Error`. A watch refused as it was asked for ends
`Event::Ended(End::Refused(refusal))`.
Every daemon a client of this release reaches can (0.1.1 and later say
`"chat"`), so it is asked without a check. The contract tests
(`tests/chat.rs`) run it against a real daemon with a device that does
the cryptography itself, and against a daemon a test plays.

**Chat, end to end** (`yori_client::session_chat`, on
the plumbing above). The client crate does every step of a chat's
cryptography, for the app and `yori chat` alike; no daemon does any.
`Client::chat(session, backlog)` opens a session's chat on the client's
machine, which relays it, as this home, and gives a `SessionChat`. The
session is named by its name or id; the chat is kept by the id the
machine resolves it to (`ChatWatching`'s `session`), never by the
caller's spelling, and named by its id it is read before the machine
answers (one whose session ended, kept 30 days, or whose machine is
away).

- `next()` tells a `ChatEvent`: first `Kept(Entry)` for what this home
  kept of the chat before, as much as `backlog` asks (`Backlog::All`,
  `Last(n)`, or `Nothing` for a client that only sends), then `Status(ChatStatus)` (where this
  home stands, the devices in the chat and those that wait to be let
  in, by device key) whenever it changes, `Kept(Entry)` for each thing
  kept as it is, by this client or another of the home, `UpToDate` once
  everything the machine held for this home when it answered is taken,
  kept and told, and so is where it stands (again each time the machine
  answers after it was away, with what another client of the home kept
  meanwhile told first; at once when the machine says nothing more is
  held for this home: it fell behind, or the session has no chat; what
  comes after is new: `yori chat` prints the chat then), `AddGivenUp { device }` when it gave up adding one (it no
  longer waits, or its add couldn't be built again; one another device
  added first is that device's to pass the chat to, kept as joined,
  added by it), `Refused` for
  what the machine passed that this client refused (a welcome it didn't
  wait for, `WelcomeNotExpected`; a message, a piece of history or a
  change that didn't prove itself, `Item` with the chat crate's words;
  `More { count }` for those past the first 16 a caller left unread),
  `Replaced` when a step of this client's wrote an item of its own at
  the key of one a later release of the file major wrote, which this
  release kept whole without understanding it (`Items { file, items }`:
  the kind of file of the chat folder and each item, by its list and
  keys, told once the step is done; `More { writes, items }` for writes
  past the first 16 a caller left unread: how many writes, and how many
  items they replaced together, so one line says them all; what it says
  to a person isn't decided, and `yori chat` prints nothing of it yet),
  `Away` while the machine isn't answering, and last `Ended(End)` (the
  session ended, this home lost its role there, the machine refused) or
  `Failed(Failure)` (the home's chat folder, or the cryptography, in
  their words), after which nothing comes but one `Failed` should the
  kept chat fail to be read while the rest is told: the first end is
  always the chat's. **The client never waits on
  its caller**, and a caller that reads slowly, or not at all, makes
  nothing grow: at most 16 events wait unread, and past them the client
  holds what it has to say as little as it can: what was kept stays in
  the kept chat and is told from there as the caller reads, a few files
  at a time; only the latest `Status`; the first 16 refusals, then how
  many more; the first 16 writes' replacements, then how many more
  writes and the items they replaced; each
  `AddGivenUp` once; `UpToDate` and `Away` while they
  hold; the end last, after everything before it. So a caller that only
  sends is answered whatever it leaves unread. An `Entry` is `placed`
  `Ordered { order, at }` (the machine's order and time, which everyone
  shows), `PassedOn { by }` (history from before this home
  joined, passed on by the device that added it) or `NotOrdered {
  after }` (never placed by the machine: shown after the change at
  `after`), and `what`
  happened: `Message { number, sent_at, text, terminal }` (its
  `MessageNumber`, below, whose `sender` is the device that sent it; the
  sender's clock; the text as sent; the terminal it was sent from, by
  its title, else its address, as the sender's client marked it inside
  what it signed; neither text nor title safe to print as
  it is: `session_chat::shown` replaces every control character but line
  breaks), `Joined {
  device, added_by }` or `Left { device, by }` (`Remover::Machine` when
  the machine asked, `Device` the device that removed it, `Newcomer`
  for a request from outside the chat, which no chat's rules take), or
  `NotSent { number, sent_at, text, terminal }` (this home's own message
  that was never sent: below), `MaybeNotSent { number, sent_at, text,
  terminal }` (one that may not have been: below). An entry may come a
  little before one placed ahead of it (this home's own message is kept
  once the machine ordered it): place each by its order. **A message's
  number** (`Entry::number`, `MessageNumber { chat, sender, counter }`:
  its chat's id, the device that sent it, and the counter its sender
  signed with it, never signed twice in a chat) is the same whichever
  way the message came (the machine, the chat history, this home's own
  set aside), and an entry told with the number of one told before
  takes that one's place: only a message kept as `MaybeNotSent` is ever
  told again, once what became of it is known (below), as the message
  at its place, passed on, or `NotSent`.
- **Where this home stands** (`Standing`): `Inside`; `Waiting` (it gave
  key packages and waits for a device in the chat to add it);
  `Unopened` (the session has no chat, and the machine refused this
  home's as no owner's: it waits for an owner's device to open one);
  `Behind` (it missed what the machine held for it, or couldn't take a
  commit and said so, below; the machine asks the chat to remove it, and
  once it is out the client starts afresh and waits); `Joining` (the machine
  says a commit added this home and it hasn't taken its welcome: it takes
  it as it comes, or the one that came before the status said so, kept in
  the runner's memory meanwhile and never said taken); `NeedsUpdate` (a
  later release wrote this home's state of the chat: nothing is reported or
  asked, since a newer client of this home may be following it);
  `MachineWaits { why, waited }` (the machine keeps the chat and
  can't have it back now, or relays no chat now, `chat::WhyWaits`:
  `Unreadable`, `NewerBuild`, `Roles`, `RelayKeys`, and for how many
  milliseconds the machine has found it so; it names no relay identity
  then, and nothing is asked of it until its status changes). One stuck
  (`WhyWaits::is_stuck`: its files can't be read, or the relay keys
  can't be loaded) an owner's device may drop:
  `SessionChat::drop_stuck()`, asked once at a person's word and never
  again by the runner, whatever answers it (`NotStuck`, `OwnersOnly`,
  `NotKept`); the next owner's device to open chat starts a new one.
- **The continuity rule**. A home joins a welcome by
  itself only from a device it knows for the session: before it was ever in
  a chat there, the device its letter names (`MachineInfo::let_in`, as its
  daemon kept it, read by a client of another machine when it is made; none
  on the machine's own socket); once it was, a device it saw in the latest
  chat it was in (`known`: the members when it joined, every device an add
  it took put in, less every device a commit it took removed, written before
  the state); and a device a person here accepted for that chat. Any other
  welcome is offered: `Standing::Offered { by, the_machine }`, kept in the
  runner's memory, never said taken, and what the watch passes after it
  held, not said taken either (saying it would say the welcome was), taken
  once the welcome is joined, here or by another client of the home; the
  home stands offered while the offer waits, whatever else a status says of
  the chat meanwhile (another device added, a role or an unread count
  changed), and the offer goes once the status no longer says this home
  joins its chat. A
  welcome from the session's machine's own device is always offered,
  apart, whatever the home knows of it. `SessionChat::accept(device)`
  (`NotAccepted::NotOffered`) is a person's word: a device not the
  machine's own is known for that chat from then on; accepting the
  machine's own lets in that welcome alone. The chat's record marks a
  join so accepted (`Joined { accepted: true }`).
- **A restart, shown**. The kept reader
  tells a session's chats in the order of this home's own record of them
  (never the machine's times), and before the first entry of each chat
  after the first `Happened::Restarted { let_in_by }`, and before the
  first entry after each rejoin of a chat `Happened::LetInAgain { by }`,
  each placed as the entry it comes before; `LetInBy` is `ThisHome` (it
  opened it), `Device(key)` or `TheMachine` (the session's machine's own
  device). `ChatStatus::restarted` says whether the chat this home is in
  (`Restart::LetIn(by)`), or waits for (`Restart::Waiting`), isn't the
  first of the session's it had. A session keeps its last 64 chats; the
  record counts the older ones let go, and the reader's first entry is
  led by `Happened::OlderChatsLetGo { count }` when there are
  some. A hole in the chat history passed on is told as
  `Happened::NotPassedOn { sender, missing }`, placed `PassedOn` as the
  history, right after the passed-on message before it (or after the
  history's last, when this home kept that message before): the holes are
  found in all the adder passed, by the chat crate's rule
  (`yori_chat::holes`), so a message this home kept already fills none.
  `session_chat::in_order(&mut entries)` puts entries as told in the order
  they are shown, for the app and `yori chat` alike: chat by chat as this
  home's record has them, each chat's history first as passed on (holes and
  all), then by the machine's order, a message never sent right after the
  change that put it out of reach, the line that older chats were let go
  first. A welcome into an id this home had in the session is a rejoin only
  past the last epoch it held there; one not past it, or into an id it had
  under another machine or session, fails the step, recording and keeping
  nothing (the same welcome taken again after a join that died changes
  nothing).
- **An owner removes a device**:
  `SessionChat::remove(device) -> Result<Result<(), NotRemoved>, Error>`
  at a person's word. In a step: `NotInChat` (that device isn't in the
  chat, or this home isn't), `Yourself` (no commit removes its own
  committer), `Busy` (an add, a removal or a change waits); else the
  commit is built and kept, with the device being removed (`removing` in
  the chat's state, as an add's device is). Answered `Ok` once the
  machine ordered it; a commit that lost its epoch to another's is built
  again from there while the device is still in, and forgotten once it is
  out. The machine takes it from an owner's device alone (any other is
  refused `NotYoursToRemove`), withdrawn then as any commit refused for
  good, and a passing refusal withdraws it too: a person asks again. The
  device keeps its role and waits; every home taking the commit lets it
  in by its record no more (as for any device a device removed).
- **Can't follow, one rule**. A home
  the machine says is in the chat that can't follow it says so, naming
  the epoch it was told and why (`chat::CannotFollow`): `Commit` (a commit
  of its epoch doesn't open for it: what it set aside kept as not sent,
  shown after that commit), `Missed` (it was passed something of a later
  epoch than its state is in: kept as may not have been sent), `NoState`
  (it holds nothing of the chat: its folder lost, its state moved aside)
  or `Welcome` (its welcome can't be joined, or is to another chat than
  the status names). Its mark (`cannot-follow`: the chat, the epoch, why)
  is written before anything else, the chat given up, and nothing it
  couldn't take is said taken. Told again at every look while the status
  names that chat and says `Inside` or `Joining` (`NotKept`: at
  `ChatAgain(Kept)`); the mark goes once the status says `Behind`,
  `Outside` or another chat. A `Commit` report refused `CommitUnknown` is
  sent again at once as `Missed`, its mark rewritten so. Told `Joining`
  with a state from before that epoch, a home was re-added while away:
  its state is given up and it takes the welcome; with one at or past
  it, another client of the home joined already. The machine holds the
  device's re-add back after each report (a minute, doubling to an
  hour): `ChatStatus::held_back` names each held device with what was
  left of its hold, and an add of one is refused `HeldBack(remaining)`.
- **Refused as passing**: a request the
  machine refused `NotKept` (its disk didn't write it: nothing happened)
  is asked again only once the machine says a write is kept again
  (`chat::Event::Again(Again::Kept)`), or on the next connection, at
  most once a second after it, doubling to once a minute while each try
  of the same kind (a post, a commit, key packages, a report, an open) is
  refused again, and reset only when that kind is answered without such
  a refusal: a commit stays kept to be posted again, key packages and a
  report stay to be given; a message sent is answered
  `NotSent::Refused(NotKept)` and kept as not sent, and a person's add
  `NotAdded::Refused(NotKept)`, given up, for the person to ask again.
  `MachineFull` (no room on the machine) answers a send
  `NotSent::Refused(MachineFull)`, kept as not sent, and paces posts
  until the machine says it has room (`Again::Room`): a piece of history
  refused so goes on then. `Waits(why)` sets the standing to
  `MachineWaits`, as long as the status said, until the next status says
  it again. `CommitFirst(epoch)` (a message sealed while the machine's
  request to remove a device waits for its commit) is sealed again once
  this home's state is past `epoch`, as a `StaleEpoch` is
  (`Refusal::seal_again_in`). `EmptyCommit` is never earned by this
  client; a commit refused so is withdrawn, as any refused for good.
- `send(text)` seals the text for the devices in the chat, signed by
  this home's chat key with its next counter and this machine's clock
  and, from a client inside a terminal, marked as from that terminal (as
  its machine says which, `Client::caller`, asked once: its title as the
  list has it then, else its address, at most 256 bytes),
  and answers `Ok(Ok(Said { order, at }))` once the machine ordered it,
  or why not as a value (`NotSent`: over 4 KiB, `NotInChat(standing)`,
  `ChatBusy` when the chat moved on eight times before it was ordered,
  the machine's `Refused(refusal)`, `Failed`). A send while the chat
  must commit a change first, or after another's commit was ordered
  before it, waits and is sealed again; one sent before the first status
  waits for it. An `Error` (the connection ended) leaves it unknown
  whether it was ordered: if it was, it is kept when it comes back; if
  not, it is posted again (below). A message the machine refuses as made
  for an epoch it can no longer read in (`StaleEpoch`) is sealed again
  once this home has taken the change the machine ordered before it
  (below), unless another client of the home has kept it meanwhile, as
  not sent or as its chat was given up (it is kept as not sent then):
  then it answers `Refused`.
- `add(device)` lets a waiting device in at a person's word (a
  device this home's client didn't let in itself, such as one `yori
  connect` let in): a key package of exactly that device (one kept from
  before, or one the machine gives now, kept at once until it is used),
  and a commit that adds it. `Ok(Ok(()))` once the add is posted; the
  device is in the chat, and is passed the chat this home keeps, once
  the commit comes back. `NotAdded` says why not (`NotWaiting`,
  `NotInChat`, `Busy` while another add or change waits, asked before
  any key package is taken, a key package that isn't that device's or is
  outside its lifetime, the machine's refusal). Only a device of an
  owner of the session's machine adds: the
  machine refuses anyone else's `OwnersOnly`.
- **For the app**:
  `ChatStatus` also says `roles` (each device in `devices`, `waiting`
  and `held_back` with its role in the session as the session's machine
  says: `Role::Owner` for every device of an owner of that machine, one
  person, D26; a member's key their role), `unread` (what this home's
  person hasn't read, as the machine counts it: messages ordered after
  their read mark from devices not theirs) and `adding` (the waiting
  devices this home's client adds by itself, as its let-in record names
  them for the session; any other waits for a person's Add); a change of
  any is a new `Status`. `SessionChat::read(through)` says this home's
  person read the chat through the entry ordered `through` (`ChatRead`,
  asked once, a refusal changing nothing): the machine raises the mark
  and tells every client of the person the count. `Client::chats_held()`
  lists the sessions of the client's machine whose chat this home holds
  (it keeps files of them and hasn't learned they ended; never one
  no client of the home opened), so an app opens them as it starts.
  `SessionChat::requests()` gives a `ChatRequests`, a `Clone`, `Send`
  and `Sync` handle with the same requests (`send`, `add`, `accept`,
  `remove`, `drop_stuck`, `read`, `passing`) for a caller that reads
  `next()` meanwhile; the chat's own methods are its. Once the chat is
  dropped its work stops, whatever handles live, and each request
  answers `Error::Closed`.
- `passing(device)` answers, once this client is through with what it
  is doing (an item taken and all it called for), how passing the chat
  on to a device this home added went: `Passing::Here { whole }` (this
  client passed it), `ByAnotherClient` (another client of the home, the
  app say, is through with it) or `Unfinished` (not in the chat yet, or
  a pass cut short: the rest goes from the next status, or with the next
  client of the home). `yori chat --add` asks it once the device's join
  is kept.
- `DeviceNames::of(&client)`, on a client of this machine's daemon,
  names the devices of any chat as this home calls them, by their whole
  device keys: this machine's own name (`you`),
  the names its trust store gives the owners' devices and the members,
  and the names of the machines this home dials (from a terminal someone
  else started, which the daemon refuses those, none of them);
  `of_device(key)` gives `DeviceName { name, fingerprint, you }`, the
  name `None` for a device this home has no name for (shown by its
  fingerprint alone, as member lists show people), and `this_home()`
  this home's key. `picked::picked` is how a person names one of several
  (machines, members, the devices of a chat): its name, else a prefix of
  at least 8 hex digits of its fingerprint; `shortest_prefix` the fewest
  digits that name one alone.

**What the client does by itself** (the runner, one per `SessionChat`):

- **Opening.** The first owner's device to open a session's chat makes
  it, naming the machine's relay identity (checked to be signed by the
  device key this client reached the machine by), and asks the machine
  to open it; if another was opened first, it lets its own go. A
  member's is refused `OwnersOnly` and goes too: it stands `Unopened`
  until one is opened. Every other home gives 8 key packages and waits; when
  64 devices wait already, the chat is full: this home's gives up, ending
  `Ended(End::Refused(TooManyWaiting(64)))`, and `yori chat` says so
  (`pair's chat is full (64 devices wait to be let in already): open it
  again later`).
- **Adding**. A device a client of this
  home let in is added by any client of this home in the chat as soon as
  it waits there: an invite it confirmed (`Client::invite`'s
  `Invitation` remembers each joiner let in by the whole device key
  `JoinAsked` names, and so does `yori invite`), into that session; a
  machine paired by this client's window (`Client::open_pairing`), or
  by its dial with "both" (`Client::pair`), into every session of this
  machine, those started later too. One key package of exactly that
  device, a commit that adds it, then the chat this home keeps up to
  that commit (the newest 1 MiB of signed messages ordered before it:
  what comes after reaches the device itself) sealed to it alone in
  pieces, once,
  and kept until every piece is posted, so a pass cut off goes on with
  the same set. A device a device took out of a session's chat (an
  owner's removal) isn't added there again on the
  same record; one the machine asked out (it fell behind, or lost its
  role) is, once it waits again. A device `yori connect` let in waits
  for `add`.
- **Taking.** Each item the machine holds for this device is taken in
  order: a message is opened and kept, this home's own message (which no
  device can open) kept from what was set aside when it was sealed, a
  commit applied (an add or a removal kept as a join or a leave), a
  removal the machine asked for committed by the first client in the
  chat to take it, a piece of history added to what is gathered. A
  welcome is joined only when this home waits to be let into this
  session's chat and the welcome is to that chat; a welcome refused uses
  no key package. History is taken only from the device that added this
  home, until this home's first commit, and kept as far as it came. Only once a step has kept what it took does the
  client say it took it (`chat_taken`), so what a client that stopped
  took comes again to the next.
- **Changes.** A commit this home built is kept until the machine orders
  one for its epoch: posted again by whichever client of the home looks
  next, never built twice for one epoch; one another commit came before
  is built again from there (an add) or dropped (a renewal), one the
  machine refused for good given up.
- **A commit it can't take**. The machine
  passes only the commit of each epoch, so one this home refuses, for
  its epoch or a later one (`yori_chat::Chat::is_current_commit`), is a
  change it can never follow the chat past (a member's client sealed its
  parts badly, which the machine can't check). The home gives the chat
  up, keeping what it set aside as `NotSent` (it took everything ordered
  before that commit), so a send waiting on it is answered `NotInChat`,
  and tells the machine (`ChatCannotFollow`, naming the chat), again at each look until
  the machine reads it `Behind` or `Outside`. The commit is marked in the
  session's folder, with its chat, before anything else is written and
  nothing of how far the chat was taken is kept: a client that dies
  before takes the commit again, and one that dies after any write
  leaves the next to finish giving that chat up at its first look and
  tell the machine; once the machine tells of another chat or none, the
  mark goes. The machine
  asks the chat to remove it as one behind; once out, it gives key
  packages and waits, and the client that let it in (an invite, a
  pairing) adds it again and passes it the chat, else an owner's add.
  Should no owner's device be left in the chat to let anyone in, the
  machine ends it: every home gives it up as a
  chat that went (what was set aside kept as `MaybeNotSent`, what was
  kept staying), the next owner's client opens a new one, and the others
  give key packages there and are let in as usual. The machine tells the
  `next` the id of the chat to open begins with (`Now::None { next }`,
  16 random bytes it keeps in memory and chooses anew after every end);
  the client draws the other 16 itself, so no machine can make it open a
  chat under an id used before. Told the session has no chat, a home
  asks again to open the chat it holds if its id begins with `next` (its
  open may have gone unanswered); any other it holds is given up: one
  that was opened as a chat that went (what it set aside kept as
  `MaybeNotSent`), one that never was (its opening never answered `Done`
  nor shown to it by a status) as **stillborn**: deleted without a trace
  under its id, what it set aside kept at the session's level
  (`stillborn/`) and shown as `NotSent` at the place of the session's
  next chat, two stillborn chats' in the order they went, each's in the
  order of its messages' numbers. `Done` makes the chat opened, recorded
  in the session's own record of its chats (`chats`: each chat's
  sequence number, id and epoch, the epoch kept with every commit taken,
  before the state, so it outlives the state); `AlreadyOpen` deletes
  nothing, and the next status decides (its chat: marked opened as at
  `Done`; another: stillborn); `NotNext` does nothing until the next
  status. Until a home's own record orders its chats, the kept chat is
  told in the order the machine's times give.
  So a new chat is always new. What a client says it took
  names its chat (`ChatTaken`), so a client still
  finishing the one that ended lets go of nothing of the new.
- **Removed, out, or gone.** A home removed from the chat (its leaving
  kept first), told it is outside it while it holds it (by a status of
  the epoch its state is in or later: one from before, which a client
  of the home may still hold as another joins, says nothing), or told its role
  or the session is gone deletes its state of the chat, so it can be let
  in again (a welcome for a chat the home holds is refused); what it
  kept stays. After `yori key --new` (the machine's own socket:
  `End::NewKey`) every session of the old key is ended as this home
  keeps them, and the client watches again as the new device, with a new
  chat key: what the old one held (each chat's state, its pieces of
  history, its key packages) is deleted. A chat's state a later release
  wrote is left as it is (that chat's steps say so, `update yori to open
  it`), and every other chat goes on.
- **Membership over, one rule**. Every typed
  signal that this home's role in a session is over gives its chat up
  the same way: its state deleted (a chat never opened stillborn), what
  was set aside kept as may not have been sent, its `waiting` mark
  removed, and the session marked ended (`gone`, from which its kept
  chat goes 30 days on): `End::SessionEnded`, `End::NoRole`,
  `End::NoSession` (a watch asked by the session's id, as asked again
  or as the caller named it so, or any request, which names it by its
  id, refused `NoSession`), and `End::CutOff` (the machine let this home
  in no more, or refused its key as it dialed), which gives up every
  chat of that machine at once: the client that hears it does so as it
  says `Error::NotTrusted`, before it does, whether or not a chat of
  that machine is open there. A `NoSession` for the name a caller gave,
  before any id was known, ends the chat saying there is no such session
  (`End::Refused(NoSession)`), giving nothing up.
- **A handover**. A request refused `Restarting` (the machine's
  daemon is handing over: nothing happened) is told to the caller as
  `ChatEvent::Away`, the status told again once the machine answers;
  it is asked again on the next connection or at
  `Event::Again(Again::Unsealed)` (the handover failed), paced as
  `NotKept` is; a message sent then is answered `Error::Disconnected`
  and stays set aside, posted again as a message never answered is, so
  it is ordered once; the chat never ends for it.
- **A message sealed and never sent.** A message is set aside, sealed,
  in the chat's state before it leaves, and stays until it comes back
  ordered or the machine answers. One whose client died first, or never
  heard back, is posted again, the same bytes, by the next client of the
  home once it is up to date (every client, each time the machine
  answers it): by then whatever the machine took came back, so one it
  took is one it took moments ago, and it answers with the place it gave
  it (it remembers the last 256 messages a chat took): held once, kept
  once. `yori chat` sends only once up to date, so it posts such a
  message first. The machine takes a message only in the epoch it was
  sealed in, so once this home takes a change past that epoch, one still
  set aside was never sent and never will be: kept as `NotSent`, shown
  to this home's people (or, by a client up to date, after the last item
  it took). A message set aside is its client's while that client runs:
  each client holds a lock on a file of its own (`chat/clients/<id>`)
  that the system lets go of however it ends, and only the client that
  sealed a message, or any once that one has ended, posts it again or
  keeps it as not sent. **One the machine refused as stale**
  (`StaleEpoch`, its first post: so it never took it) stays set aside,
  marked to be sealed again with the epoch the machine said it was in
  (`StaleEpoch(epoch)`), never posted again as it was nor kept as not
  sent as its epoch passes, until a new seal of it, made once this
  home's state reaches that epoch (as it takes what the machine holds
  for it: a home's epoch never passes the machine's, and one that falls
  behind or is put out gives the chat up, the mark with it), is set
  aside in its place in one write: by its client while that one runs
  (its caller's send waits for it, waiting for this home to take those
  changes counting as no try, and is told `ChatBusy` once it was
  refused as stale or waited for a commit eight times, the mark then
  taken out), by whichever client of the home is in the chat
  once it has ended, which posts it (kept once the machine orders it,
  marked again if refused as stale; refused otherwise, left set aside as
  it is, since any client of the home may post those bytes too, and the
  machine may take them from another: its echo, its answer or a change
  past its epoch settles it). So a client that dies at any point loses nothing, and nothing
  is sent twice: the old seal was never taken and is never posted, and
  the new one is a message of its own, with its own counter, posted
  again only as any message set aside is. When the chat's state goes, what is still set aside is kept
  first, after the last item taken: removed from the chat (its removal
  taken, and everything ordered before it), or the machine never having
  had the chat (it refused this home's as no owner's), every message,
  whoever sealed it, as `NotSent` (so is one marked to be sealed
  again, however the chat is given up); told it is out of the chat, told its
  session ended or its role there is gone, or given a new device key
  (`yori key --new`), when the machine may have taken a message whose
  echo this home never took, as `MaybeNotSent` (`may not have been sent
  … say it again if nobody saw it`); every chat this home holds of a
  machine it reaches as it was no more (forgotten, `Client::forget` or
  `yori machines rm`, or with a new device key) the same, as
  `MaybeNotSent`. Every message is kept so, those of a client of the
  home still running too, each as one entry under its message id
  (`kept/<chat>/g<id>`). One kept already at its place, by sender and
  counter (a client died after keeping it and before writing the chat's
  state), is kept no more; one kept so already (a client that gave the
  chat up died before its state went) is left as it is, unless it is
  `MaybeNotSent` and this home is sure now that it wasn't sent: then it
  is settled as `NotSent`.
  **Whatever later shows what became of a message set aside settles
  that entry, in place, and nothing else keeps it**, the chat's state
  gone or not: its post answered with its place, or its echo taken (the
  message, at that place); the machine refusing its first post (it
  never took it: it had never been given those bytes), or a change past
  its epoch taken in order (`NotSent`); the chat history passed on to
  this home let in again holding it, by sender and counter, the sender
  perhaps this home's device key before a new one (the message, passed
  on). A refusal of a message posted again shows nothing: the machine
  answers a message it took with its place before it checks anything
  else, but remembers only the last 256, and refuses one taken before
  them as any post (its epoch past, its poster out of the chat); nor does
  a post that wasn't answered. One kept as `NotSent` for sure stays. What
  it became is written whole at its place (`<order>a<id>`: the order the
  machine gave it, or the item it is shown after), or in the history
  that holds it (`<order>h`), so every reader reads it and it is passed
  on in its place, before the first entry is written again empty, so
  that a lookup by its id alone finds it settled: the `a` file only
  ever holds what it became, and a client that dies between the two
  leaves both. One rule makes that whole: an entry saying
  `MaybeNotSent` whose message, by sender and counter, is kept
  elsewhere (as a message, in a history, or as not sent) is settled, so
  no reader is told it and the first client to look it up empties it.
  One that dies before leaves it `MaybeNotSent`, which is what it then
  is.
  So a message is never lost whichever client dies when, and never kept
  twice; a reader that told the entry before it changed is told what it
  became, with the same number.
- **Cut short.** Each step keeps what it took, then writes the chat's
  state, then lets go of the key packages it used, before it says
  anything to the machine, and a join marks the session's chat before
  its state and stops waiting after: a client that dies, or a write that
  fails, anywhere in a step leaves it to be taken again by the next. A
  temp file a dead write left is never read, and is deleted the next time
  a client looks at a chat.

**The home's chat folder** (`YORI_HOME/chat/`, 0700, every file 0600;
no daemon opens it): `key` (this home's chat key and its binding, made
the first time a client of the home opens a chat and bound by its
device key); `chats/<chat>/` (each chat's MLS state, with what must
survive between two steps, in `state`; the last counter this home
signed there, `sent`, kept when the state goes so no counter is signed
twice; the pieces of history while they are gathered); `key-packages/`
(the secrets of key packages not yet used, deleted once used or out of
their lifetime); `clients/` (a file for each client working the home's
chats, locked while it runs: deleted as the client ends, and those a
client that died left, by the next client to start); `let-in` (the devices this home's clients let in, by
machine, session (or every session, less those a device took them out
of) and device key); and `machines/<machine>/<session>/`
(the chat this home holds there, whether it waits to be let in, when
the session was first known to have ended, and `kept/<chat>/`, one file
for each step that kept something, named by the order of what it keeps,
and one for each message given up with the chat's state, `g<id>`, and
what it became, `<order>a<id>` (above);
no message is in two of them, as a history kept on joining again leaves
out what this home keeps already and settles what it gave up, so a
client tells each file's entries
as it reads it and remembers of each chat only how far it read: every
file up to what the chat's state took it through, and the few after it
by name). What is kept is plain text (whoever reads the home reads
`device.key` and the chat key too), kept until 30 days after the earlier of
when this home learned the session ended and when a client of this home last
reached its machine (its daemon's `seen_ago`, asked of the home's daemon on
a connection of its own before each look and as a chat begins, never kept
from before; a machine whose reach isn't known, or a daemon that can't be
asked, deletes nothing by that clock, and the session's own machine, reached
then, never counts): a session is known
to have ended only by the machine's typed signals (it says so on the
watch, refuses a watch or request by the session's id `NoSession`, cut
this home off, or has a new device key), and to live again when it
tells the session's chat's status; a listing of this home's sessions
without it says nothing (a session just granted, or kept while its
holders don't answer, may be missing from one); an end that can't be read
is written again as now. Whatever is due is deleted whenever a client of
the home looks at a chat: its kept chat, its record of chats, its known
devices, its stillborn messages, the devices let into it, and each
chat's state and counters that no session still kept holds. Forgetting
the machine (`Client::forget`, `yori machines rm`, `yori connect
--uninstall`) deletes its sessions' chats at once, what was set
aside in them among it, and so does a look that finds the home's daemon
no longer dials it (forgotten some other way); the machine is marked
forgotten then (`chat/forgotten/<machine>`, when), so a client still at
work on one of its chats takes no more steps there: it ends
`ChatEvent::Failed(Failure::MachineForgotten)`, never writing the
session's folder again. A client that begins after the machine is dialed
again works as any other, and the mark goes at its next look.

**One client at a time**. Every step a client takes locks the chat
folder (`chat/lock`, an exclusive `flock`), reads what it needs from the
files, writes what it changed (what it kept first, then the chat's
state), and lets go before anything it made leaves for the network. A
step is a few file reads and one MLS step, never the network, so a
second client of the home (the app and a `yori chat` at once) waits for
the lock, never refused, and then works from what the first wrote: no
two seal from one state, and each tells what the other kept. The tests
(`tests/session_chat/`) run homes in scratch homes of their own against
a real daemon that relays.

## The command line: `yori attach`

Status: **Built** (on the client crate). `yori
attach <session>/<terminal>` (by name or number, or `<session>` when it
has one terminal) and `yori new`, which attaches too, show
one terminal in the terminal they run in, on its own alternate screen,
and put everything back when they leave. There is no switching terminals
inside it: that is the app's.

It reaches the daemon through the client crate, as the app does (D27): the
connection and the protocol's versions, attaching and attaching again, the
channel's credit, who drives, who is here and who is you, the order of asks,
which control news is news to you, and every request (take, ask, cancel,
"Not now", hand over, hand back) are the crate's, so the command line and
the app can't disagree. What is `yori attach`'s own is the window: raw mode,
the `^]` keys, your look, the crop, and the title and its notes, in its own
words. Against a daemon of an older version it says less, as the app does: a
daemon of 19 says nothing of who moved control, and `^] r` only stops
driving; one of 17 shows nobody asking, and turning an ask down or
cancelling one is refused at once ("this machine's yori is too old to turn
down or cancel an ask: update it").

It **sees** the terminal's agent for its person while its window has the
focus: it turns the person's terminal's focus
reports on (mode 1004), again after a redraw and after the program turns
them off, and counts itself focused until a report says otherwise (a
terminal that never sends one is focused while attached); each turn of
the agent that has ended while it is, as its status says, is told to the
daemon once (`Attachment::seen`). The reports are the window's: one
reaches the program only when the program asked for them (its own mode
1004) and its person drives. Detaching turns them off.

When the terminal ends it says `[terminal ended]` (with `, exit code N`
when that isn't 0) and exits; `[terminal lost: its holder stopped]` when
it was lost; `[detached]` after Ctrl-] d (once the daemon has closed the
channel, 2 s at most), `[detached: your access to pair was removed]` when
the daemon closed it saying why, and `[detached: your access to studio was
removed]` (or `[detached: studio doesn't trust this machine]`) when
another machine refused this home's key. When the daemon restarts the
client crate reconnects by itself, never starting a daemon (this binary
may be older than the one the restart moves onto: `Options::start_again`
is off), to the same terminal by its id (never another that took its name
meanwhile); one that hasn't come back within 30 s is given up on (`[lost
the daemon: no daemon is listening; see …/daemon.log]`), and one that no
longer has the terminal says `[terminal ended]`, or `[couldn't attach
again: …]` with its reason. It says it looks at its terminal while
attached (`Looking`, said by the client crate on every
attach, a reconnect's too). The terminal is on a channel of its own whose
credit it grants back as it writes what it was sent to your terminal, so a
window that can't keep up (a slow link) is sent the screen as it is when
it catches up, never a backlog.

**Keys.** Ctrl-] then: `t` drive (or ask; while asking, `t` again
cancels), `r` hand back (`HandBack`: the daemon gives it to whoever drove
before, if they still watch and may drive, else to nobody; to a
daemon of 19 it only stops driving), `y` hand over to the first who asks,
`n` "Not now" to them, `d` detach, `?` the keys, Ctrl-] sends Ctrl-] itself.
Everything else goes to the program while your person drives (D26: every
window of yours types), or, while nobody drives, as the first key that takes
it, exactly as typed and in order (even while your terminal's answers below
are still coming; a paste the link can't take yet holds up reading your
keys, so your terminal backs up and none is lost, as before the client
crate); typed while someone else drives, it goes nowhere, and the title's
note says so (`kai drives: your keys go nowhere · ^] t ask`, or `· ^] t
cancels` while your person asks); the daemon's word that your keys went
nowhere (protocol 20) says the same. What the client crate counts as news to
you (`ControlNews`, worded by `ControlNews::words` for the app's panes
too) is the note: how control moved (`kai took control`, `matt handed you
control: your keys go here`, `kai handed back: you drive`, `an owner made
you a viewer: you watch pair`, `nobody drives pair now`; nothing for what
your own person did), how your ask ended when nothing else
shows it (`kai said not now`, `kai didn't answer`, `kai drives now: you
asked them instead`; your ask handed, cancelled or ended as nobody drives
says nothing more, the title shows it), and an ask of yours, the driver,
that ended unanswered (`mia asked to drive: no answer, so the ask
ended`); whoever isn't known is `someone`, as the app says
(`yori_client::called`). So is an ask refused while a "Not now" holds (`kai said not now:
ask again in 7 s`), a terminal that is unreachable (`pair is
unreachable: its holder isn't answering; the daemon keeps trying to reach
it`), and the input notices, which name the terminal by its address
(`pair/1 takes input again: …`). What this process's dials of other
machines say while the window holds the terminal (a place at a relay with
no socket on this network, the machine's networks that can't be heard
changing), which `yori` writes to stderr
at any other time, is the note too, but only while no other note is up
(it never replaces who is here, keys or input, as `studio isn't
answering: keys typed now may arrive late`), since in raw mode a line on
stderr would land in the middle of the window; every such line, the
latest 64, is written to stderr once the window lets go of the terminal.
The note stays until the title has
something new to say of who is here: a change in who drives, who else
watches, the ask it shows, or your role (what your keys may do, which a
note words) clears it. Nothing else of the presence does, since the
title doesn't show it and it comes with the very move a note tells: not
the terminal's size, which of the driver's windows leads (the same
person still drives), another window of yours coming or going, nor who
looks at the terminal (S-068 saw "kai handed back: you
drive" replaced 80 ms later by the size that followed, and then, in
some runs, within 30 ms by a change in who looked at it).

**Clipboard reads never pass** (product.md, UX rules). The daemon takes
a program's OSC 52 queries (`ESC ] 52 ; c ; ? ST`) out of what it sends
every client, live and in redraws (sessions.md, Screens), and `yori attach`
takes them out again as a second line, with the same filter
(`yori_vt::clipboard`): out of what reaches your terminal, cropped or not,
however reads split it. Clipboard writes pass.

**The window title is yori's status, with the program's own title in it**.
In order, joined by ` · `: `yori <terminal>`, as you named it (`yori pair`
after `yori new pair` or `yori attach pair`, `yori pair/tests` after `yori
attach pair/tests`); the title the program set (OSC 0 or 2), if any, tidied
and cut to 60 characters; its agent's state for you while its program
reports (`Needs you`, `Finished`, `Working`, `Idle`, as the client crate's
`agents::State` words it for the app's agents section too, from the seen
turn its machine keeps for you, which this window raises while it has
the focus); who
drives (`you drive`, `alice drives`, `nobody drives · type to drive`);
`with` everyone else watching it (members of the session who don't have
it attached aren't named); `screen is 120×40` when you watch in a window
of another size (`, cropped` when yours is smaller); who asks you to
drive (`kai asks to drive: ^] y`, `kai (and 2 more) asks to drive: ^] y`;
the first in the order the daemon keeps the asks, `ask_order`, from
protocol 20, else in the order its presence lists them),
or whom you asked (`asked kai: ^] t cancels`); and a note, or `^] ? keys`. For example `yori pair · make ·
alice drives · with alice · ^] ? keys`. When the program sets its title,
the status is shown again at once with the new one in it. Another window
of your own person is you, never someone `with` you, as the client crate
says (the daemon's `you` from protocol 20, else as the crate can tell).
Two watchers of one name are told apart by their keys' whole fingerprints
(`with kai (4f2c 91d0 77ab a91e), kai (77ab 0000 0000 c013)`).

**A smaller window is cropped**. `yori attach` keeps its own copy of
the terminal's screen (`crates/vt`), at the terminal's size as its
attachment says it. While your window fits it, the program's bytes pass straight
through. While it is smaller (someone else drives at a bigger size), it
shows the part of the copy that fits: it stays put while the cursor is in
view, moves just enough to show the cursor when it leaves, and goes back to
the left or top when the cursor is that close to it. Of the program's
output only what isn't drawing still reaches your terminal: your look's
changes (below), the modes that change what your keys and mouse send, the
bell and clipboard writes. Not the program's queries (device attributes,
status and mode reports, colour queries): a cropped window is a
watcher's, so your terminal's answers would never reach the program. The
window is drawn once for every batch of output that is ready, not once
per message. It switches either way at once when your window or the terminal changes size;
a driver is never cropped (their terminal follows their window). Mouse
reports from a cropped window aren't moved by the crop yet.

**Preparing its window for a redraw**. Before it applies a redraw
(on attaching, after falling behind, after the daemon restarted, or when it
stops cropping) it puts your own look back and clears its alternate
screen; the redraw never switches your screen or clears your scrollback.

**Your look is yours**. Your palette, default colours (OSC 10/11/12),
cursor shape and blinking, and alternate scroll (mode 1007) are never
changed by attaching; only the program's own changes are sent. Before it
shows anything of the session, `yori attach` asks your terminal for them
(OSC 4 for each palette entry, OSC 10/11/12, DECRQM for 12 and 1007,
DECRQSS for the cursor shape, then the device attributes, which say every
answer is in). It waits at most 100 ms, so a terminal that doesn't answer
attaches at once; answers that come later still count, and none of them
ever reaches your screen or the program. If your terminal has answered
nothing within 2 s, it isn't going to: from then on anything shaped like
an answer is your keys. Once it has answered anything, answers are looked
for until the device attributes' answer, however slow the link, for at
most 30 s. Leaving before then, it first takes in those
still on their way (1 s at most, 100 ms if none came), so none is echoed
once raw mode is off. A terminal that doesn't exist, or an address that
names one of several, is refused before any of this. It notes which of
these settings the program's output changes, and when it detaches puts
back only those: to your own value where your terminal answered,
otherwise to your terminal's default (OSC 104 for that entry, OSC
110–112, DECSCUSR 0, mode 1007 reset). So a colour theme set by escape
sequences survives attaching.

## The command line: sessions

Status: **Built**. Unknown or ambiguous input never
falls back to the current thing: each refusal says why and changes nothing.

- `yori new [name] [-- cmd…]`: a new session with one terminal running
  `cmd` (your shell by default), and attach. The session is named after
  the folder you're in (its repository's name, else the folder's; `api`,
  then `api-2`); `name` names its terminal (`api/build`), which is
  otherwise only numbered (`api/1`, attached as `api`).
- `yori new --in <session> [name] [-- cmd…]`: another terminal in that
  session, called `name` (not a number, not starting with `#`) or only
  numbered, and attach.
- `yori new --keep …` (either form): the terminal is kept: if its program
  is gone without ending by itself (a reboot, or its holder died), it
  returns as a shell or [resumed chat](kept-chats.md) when the daemon
  next starts. `--no-keep`: it isn't. With neither,
  `keep_by_default` in the daemon's `config.toml` says (false unless set;
  sessions.md, Settings).
- `yori attach <session>/<terminal>` (or `<session>` when it has one, or
  an id).
- `yori ls`: each session (how many terminals, who is in it with their
  roles, its id), then each of its terminals indented under it (address,
  command, size, who drives and how many are attached, unreachable,
  exited with its code or lost if so, `lost (kept): comes back
  when the daemon next starts` for a kept one lost, `kept`
  if kept, what runs in its foreground (`vim`, a script with its
  interpreter `agent.py (python3.12)`, or `-` when that isn't known, as
  for a pipeline whose first program had ended when it was read, or its
  program has ended), its agent's state for you
  (the client crate's `agents::State`, worded as the app's agents section
  heads it, from your seen turn), with its reported state and turns, when
  it reports (`agent Working (working, turn 3)`, `agent Needs you
  (blocked (permission), turn 2)`, `agent Finished (done, turn 4)`), and
  `helper of api/1` for a helper, its id).
- `yori ports [--on <machine>] [--all]`: the TCP ports each terminal's
  programs listen on, one a line: the terminal's address, a tab, and the
  address and port (`127.0.0.1:5173`, `[::]:8080`), as the daemon tells
  an owner of the machine (protocol.md, A terminal's ports); with `--on
  <machine>` on another machine this home dials. With none it says so,
  and that only an owner of the machine is told them: a member is told
  none. `--all`: every TCP port your programs there listen on, in a
  terminal or not, one a line (`0.0.0.0:5432`), looked up when asked;
  refused to a member.
- `yori kill <session>/<terminal>`: end one; `yori kill <session>` when it
  has one. With several it is refused, listing them; `yori kill <session>
  --all` ends every running one and says how many (`ended 3 terminals in
  pair`). It says `ended` only once each is listed as exited (or has
  gone). One that has already ended is refused.
- There is no renaming: names are set once. Every
  session and terminal has an id that never
  changes, shown last on each line of `yori ls` (`#9e3779b97f4a7c15`);
  it works wherever an address does (a terminal's alone, a session's in
  place of its name: `#5f0e2a9c41d3b7e6/2`). Quote it in a shell, where `#`
  starts a comment.
- `yori rm <session>/<terminal>`: remove an exited terminal from the list
  (`removed pair/2`); one still running is refused.
  An exited terminal stays listed until then, with its last screen:
  `yori attach` shows it and says how it ended. A `lost (kept)` one is
  removed the same way, and then never comes back.
- `yori keep <session>/<terminal>` marks a running terminal kept, `yori
  keep --off …` unmarks it; a `lost (kept)` one
  unmarked leaves the list and never comes back.

## Agent tools

- `yori open <path[:line[-end_line][:col]]>` asks for a file viewer.
  The longest existing filename wins. Positions start at 1.
- `yori diff [path]` asks for Changes in a folder (default `.`) or for
  a file in its nearest existing parent, even after deletion. Both commands
  resolve relative paths in the current folder and accept `--split` or
  `--tab`, `--focus` or `--background`, and `--json`. Zero listeners is
  success. `delivered_to` counts apps told, without confirmation of opening.
- `yori mcp [--orchestrate]` serves [agent tools](agents.md#agent-tools)
  over stdio without starting a daemon. Tools require a live terminal.
  Only the flag enables helper execution, screen reads, typing and waiting.
- `yori browser tools [--get [--from <file|->]]` checks, unpacks, or fetches
  the pinned, signed browser tools package into `$YORI_HOME/browser-tools/`
  so `yori browser mcp` runs without system Node.js (Linux requires glibc
  >= 2.28; musl/Alpine is not supported).
- `yori setup-agents [--dry-run] [--remove] [--json]` has this machine's
  daemon set up the agents installed for you to use Yori, and keep them up
  to date from then on. `--dry-run` shows the exact text it would write to each
  file, and what it would leave alone, and writes nothing. `--remove` takes out all Yori wrote. Exit 1 when some of it
  couldn't be done, saying which file and why (agents.md, Setup). Where this
  command's own environment moves an agent's settings (`CLAUDE_CONFIG_DIR=/work`)
  and the login shell has them elsewhere, both places are set up: `--dry-run`
  and the set up itself then say `Your login shell has these elsewhere, so Yori
  sets them up there too, by itself, soon after:` and name the files, and
  `--remove` cleans both. With `--json` those are rows with `"also": true`.
  `yori connect` also runs `yori setup-agents` and ensures browser tools under
  its install confirmation (`--no-agents` opts out); `yori connect --uninstall`
  runs `yori setup-agents --remove` before stopping the daemon.

## The command line: orchestration

Status: **Built** (agents.md, Orchestration).
`yori run`, `send`, `keys`, `read` and `wait`, for an agent in a terminal
(or a person's own script), and `yori agents`. They are built on the
client crate (D27): its `Client::run`, `send`, `keys`, `read`, `caller`,
`wait` and `until_ready`, its key names (`orchestrate::Keys`), its
refusals as values (`orchestrate::Refusal`), when a wait is over
(`orchestrate::settled`), and the agents' words and order
(`agents::rows`, `by_urgency`), so the app can't disagree. From inside a
terminal each acts as that terminal's starter, as the daemon finds it.

- `yori run [--name N] [--cwd F] [--outlive] [--task TEXT]
  [--ready-timeout S] [--json] -- cmd…`: a helper of this terminal, in
  the folder you're in unless `--cwd`; prints `started api/t, a helper of
  api/1` once it runs.
- `yori send <terminal> <text|-> [--no-enter] [--json] [--on M]`.
- `yori keys <terminal> <key>… [--json] [--on M]`.
- `yori read <terminal> [--history N] [--json] [--on M]`: the history
  lines, then the screen's.
- `yori wait <terminal>… [--timeout S] [--json] [--on M]`, or `yori wait
  --helpers`: one line per terminal (`api/1 finished its turn`, `api/2
  needs you: permission`).
- `yori agents [--all | --on M] [--mine] [--json]`: one line per agent,
  most urgent first: its state word (`Needs you (needs permission)`,
  `Finished`, `Working`, `Idle`, `Exited`), its line (what it needs while
  it needs you, else its title, else the terminal's title, else its
  program), where (`api/1 on studio`), who (`started by you`, `kai's
  agent`, `helper of api/1`) and how long (`2m`). `--mine`: those started
  by your person, helpers included. The state is the client crate's
  `agents::State` for your person (Finished only for a turn you haven't
  seen on any of your devices, as each machine keeps it; every turn of a
  machine that keeps no seen counts as seen), worded as the app's agents
  section heads its groups.

**Exit codes**:

| Outcome | Exit | `--json`'s `outcome` |
|---|---|---|
| Done as asked: started (`run`), delivered (`send`, `keys`), printed (`read`, `agents`); `wait`: the turn ended `done` or `idle` | 0 | `"ok"`, or `"finished"` for `wait` |
| Refused or couldn't ask | 1 | `"refused"`, with `why` (`not_found`, `not_allowed`, `driven_by`, `busy`, `ended`, `input_stopped`, `too_many`, `no_daemon`, `not_trusted` (another machine no longer trusts this home), `refused`) and `message` (the words printed) |
| Bad usage: a flag, an unknown key, `run` or `wait --helpers` outside a terminal, `--on` inside one | 2 | none |
| `wait`: needs you | 3 | `"needs_you"`, with `needs` |
| `wait`: failed | 4 | `"failed"` |
| `wait`: exited | 5 | `"exited"`, with `code` (`null` when a signal ended it) |
| `wait` timed out; `run --task` not ready in time | 124 | `"timed_out"` |

`--json` prints one object on stdout when the command ends; words for
people go to stderr then. Every object has `outcome`, `address` and `id`
(`null` where there is none). `run` adds `parent` (`{address, id}`);
`read` adds `lines`, `history`, `cursor` (`[col, row]`), `cols`, `rows`,
`title`, `folder`, `alternate` and `agent`; `wait` on one terminal adds
`state`, `turn` and `waited_secs` (and `needs` or `code`); on several, or
`--helpers`, `outcome` is the most urgent of theirs (needs you, failed,
timed out, exited, finished), with `waited_secs` and `terminals`, one
object each; `agents` has `agents`, one object per row (`state`,
`line`, `address`, `id`, `machine`, `started_by`, `parent`, `since`,
`needs`). Field names are snake case; later changes only add fields.

## The command line: this machine's key and who may connect

Status: **Built** (protocol.md, This machine's key and
who may connect). Someone is named by their name here, or by at least 8
hex digits of their fingerprint (spaces allowed, as `yori key` shows it);
an ambiguous prefix is refused, listing what it matches. Each refusal
says why and changes nothing; each destructive command says what will
happen and asks `[y/N]` first (only `y` is yes; `--yes` for scripts).

- `yori key [--json]`: this machine's name, the fingerprint of its device
  key (`4f2c 91d0 77ab a91e`) and the key itself (52 characters, to paste
  on another machine). `--json`: `{name, fingerprint, key}`.
- `yori key --new [--yes]`: a new key in place of this one (or of one
  that can't be read, which is what turns networking off). It says first
  that every machine that trusts this one must pair with it again. Only
  on this machine, never over the network.
- Wherever you decide something about someone (a removal's preview, two
  members of one name in `yori attach`'s title, `yori net`), they are
  shown with the whole fingerprint (`4f2c 91d0 77ab a91e`).
- `yori net [--json]`: whether this machine listens on the network, and
  where (`listening on [::]:4710`), or why not (`not listening: nothing to
  let in: no device or member is trusted, no invite is live and no pairing
  window is open`, `UDP
  port 4710 on 0.0.0.0 is in use`); what it couldn't use of its settings,
  key or trust store; whether direct paths are off (`direct paths are
  off: this machine's networks can't be read; a move is noticed only when
  the relay stops answering`: it then reaches other machines through
  relays alone); and each network
  connection (name, fingerprint, where from, round trip, what it may do).
  `--json` has `direct_paths`: `"on"` or `"off_networks_unreadable"`.
- `yori trust ls [--json]`: who may connect here: devices (owners of this
  machine; how each was added, when, when last seen) and members (their
  roles in sessions).
- `yori trust rm <who> [--session S] [--yes]`: stop trusting them,
  entirely or only in one session, saying first what ends: the sessions
  they lose, the connections closed when nothing is left of their trust
  here, and what their connections there watch and drive (`kai
  (4f2c…a91e) will be disconnected from pair now: 1 connection, watching
  pair/1, driving pair/1`; only in one session, `… will be disconnected
  from pair now: watching pair/1, driving pair/1`, since their connection
  stays; a device, `desk (…) will no longer be trusted here now: 1
  connection`). Their connections lose it at once, and it says what ended
  (with `--yes` too): `kai (…) is no longer trusted here; disconnected
  from pair: 1 connection, watching pair/1, driving pair/1`.
- `yori trust name <who> <name>`: call them something else here (a name
  another has is refused).
- `yori trust role <who> --session <s> viewer|editor` (protocol 19): a
  member's role in one session where they have one, never owner. Every
  connection of theirs takes it at once (lowered while driving, they stop),
  and it says so only then (`kai is a viewer (they watch) in api on studio
  now`). A machine whose `yori` is older says it can't, and to update it or
  remove them and invite them again.
- `--on <machine>`: `yori trust ls`, `rm`, `name` and `role` go
  to another machine this home is an Owner of (`add` is refused there:
  only on that machine).
- `yori trust add --device <key> --name <name>`: trust a device as an
  owner of this machine (what `yori connect` runs on a server over SSH); on
  this machine only, never over the network. Its name is made unique here
  (`studio-2`). Answered once this machine listens for it. `-` for the key
  or the name reads it from stdin, a line each, the key first; `--json`
  prints this machine's name, fingerprint, key and the port it listens on
  (or why it doesn't), and the device as it is trusted here.

## The command line: invites and joining

Status: **Built**. Sharing a session
with someone by a key code; the daemons decide everything.

- `yori invite <session> [--role viewer|editor] [--expires 10m]`: an
  invite to the session (Viewer by default; `--expires` 1 s to 1 h, as
  `90s`, `10m`, `1h`), one join. It prints the key code and what the
  other person runs (`yori join otter-lamp-49-river --at studio`), then
  waits: each person who joins with it is shown with their fingerprint
  and the code their screen shows (`kai (4f2c…a91e) wants to join pair as
  an editor: does their screen show 482 · 913? [y/N]`), and comes in only
  on `y` (anything else, `Y` and `yes` included, is a no); what was typed
  before a question was shown answers nothing, so a `y` meant for one join
  never lets in the next. Connections turned away before they said what
  they were for are said too (`attempts from 4 addresses were turned away
  …`), at most once each 10 s, so a machine kept busy shows. Pass the code to
  the person joining alone, and treat it as known to whatever machine
  their `yori join` reaches: the code you both compare is what lets only
  them in. It ends once the invite is used,
  expires, or is taken away, saying so in its own words from how the
  daemon says it ended (`InviteOver`, protocol 20): `the
  key code lets nobody in any more: it was used: kai joined` (an older
  daemon's own words, as they come). Ctrl-C stops waiting: nobody can
  join with the code then. If the daemon restarts meanwhile it waits on
  the invite again. Only an owner of the machine invites. **Before it
  ends, it lets whoever it let in into the session's chat** (an invite lets
  one person in), so nothing is left to the next client of this home: it
  looks first, opening nothing, and when this home is in the chat it waits
  for them to open it (`waiting for kai (4f2c…a91e) to open pair's chat,
  to let them into it (Ctrl-C leaves letting kai (4f2c…a91e) in to this
  home's next client)`),
  adds them, passes them the chat this home keeps, and says so as
  `yori chat --add` does (`let kai (4f2c…a91e) into pair's chat, and
  passed it the chat this home keeps`; or that another client of this
  home, or another owner's device, did). When the session has a chat
  this home isn't in, it says who lets them in (`kai (4f2c…a91e) waits to
  be let into pair's chat: this home isn't in it, so a device of an
  owner of pair's machine that is lets them in …`); with no chat, it says
  nothing (whoever opens it lets them in).
- `yori invite <session> --on <machine>`: the same, for a
  session on another machine this home is an Owner of: the code is that
  machine's, joins are asked about here, and the line names the address
  this home dials it at first (`yori join <code> --at 203.0.113.7:4710`,
  "or another address of studio they can reach"). If the connection to it
  ends, it waits on the invite again once it answers.
- `yori invite ls [--json] [--on <machine>]`: the live invites: id,
  session, role, time left, and whether someone waits to confirm joins
  (never the code).
- `yori invite rm <id> [--on <machine>]`: take an invite away: its code
  lets nobody in.
- `yori join <key code> --at <address> [--name <name>]`: join the session
  a key code was made for, on the machine at that address (a host name or
  an IP address, with a port if it isn't 4710). It says the key that
  machine proved, shows six digits to compare with the inviter's screen
  (`does the screen of whoever invited you show 482 · 913? [y/N]`; only
  `y` is yes), and
  once both of you said yes, records the machine in this home (`yori
  machines` lists it, giving you a role in that session) and attaches to
  the session's terminal (or lists its terminals). `--name` is the name
  you are shown by there (this machine's name otherwise). A wrong,
  expired, used-up or taken-away code is refused in one set of words
  (`that key code doesn't open anything here: it is mistyped, it expired
  (…), it was used already or taken away: ask whoever invited you for a
  new one`), and after one your address waits 10 s before trying
  again. So is any code at a machine with no live invite, which takes the
  join for a pairing and refuses it as one: `yori join` says it in those
  words, never as a pairing. Without `--at` it finds
  the machine on this network by the code's tag, which a machine
  announces while someone waits at `yori invite` (with `lan = true`; it
  looks for at most 3 s). Each machine announcing it is tried in turn,
  held to the key it announced: several are listed first, and one that
  refuses the code passes to the next (`studio (4f2c…a91e) doesn't have
  that key code: trying the next`), for at most 2 minutes in all, after
  which it says to ask for the machine's address and give `--at`. It records the machine at the address
  that answered. Anyone on the network can announce the tag and answer as the
  inviter: the code is then theirs, and comparing the six digits is what
  keeps them out. If the machine stops answering after both of you said
  yes, `yori join` can't know whether you joined, and says so: ask the
  inviter whether you are listed in their `yori trust ls`; if you are, add
  the machine with `yori machines add`, or ask for a new invite.
- `yori invite <session> --anywhere`: the
  invite is for someone outside this machine's networks. The machine is
  at its home relay while the invite lives, and the line printed for
  them names its `y1:` address (`yori join otter-lamp-49-river --at
  y1:<key>@relay.example.org`), which `yori join --at` dials through
  the relay, expecting that key; the machine joined is then dialed
  through its relay, with no address. Everything else is as above: the
  six digits both people compare still decide.
- A member who joined with a code uses `--on <machine>` like anyone
  (`yori new --in pair --on studio`, `yori kill pair/2 --on studio`), and
  their role there decides what the daemon lets them do.

## The command line: the session history

Built (`crates/yori/src/history.rs`, on the client
crate). `yori history <session> [--on <machine>] [--json]` prints a
session's history as its machine keeps it, oldest first, one line per
entry, its local time then the line the app's history tab shows
(`2026-11-11 14:02:07  kai took control of api/1 from laptop`), every
entry read in pages of 500; with `--json`, one object per entry, which is
the export: `number`, `at` (milliseconds since 1970), `session`, `kind`
(`joined`, `left`, `role`, `invite-made`, `invite-used`, `invite-ended`,
`control`, `terminal-started`, `terminal-ended`, `terminal-lost`,
`terminal-removed`, `terminal-kept`, `helper-started`, `typed-into`,
`typing-dropped`, `dropped`, `session-ended`), that
kind's values (people as `{name, fingerprint, you}`, roles as words, a
join's `invite` when they came with a key code, a `terminal-ended`'s
`by`, who ended it, none when its program ended by itself,
`how` for control and invite endings, terminals by id and address) and
`text`, the line. `yori history --ended` lists the sessions removed
whose history is kept (`#id  name  ended <time>  N entries`, or `--json`);
`yori history <name or #id> --ended` reads one of them (a name naming
several is refused, listing their ids). Only an owner of that machine
reads it, the daemon deciding: anyone else is told `no session called
"api"`.

## The command line: chat

Status: **Built** (`crates/yori/src/chat/`,
on the client crate's `Client::chat`, as the app is). Each command opens
the session's chat as this home, on the session's machine (this one, or
`--on <machine>`): the client crate does every step of its cryptography
here and keeps it in this home's chat folder, never a daemon. The first
`yori chat` of a session on an owner's device opens its chat; any other
home's first gives key packages and waits to be let in. The session
is named by its name or its id (`#9e3779b97f4a7c15`; an ended session's
kept chat is read by its id, 30 days).

- `yori chat <session> [--json]`: the chat as this home keeps it, and
  what waited for it at the session's machine, once the client crate
  says it is up to date: one line an entry, by the time the machine took
  it (the chat from before this home joined first, by its sender's
  clock, `(passed on by …)`), each device by the name this home gives
  it and its fingerprint (`kai 4f2c…a91e`; `studio 1a2b…9f0e (you)`;
  its fingerprint alone when this home has no name for it), a message's
  words with every unsafe character shown as `�` (control and format
  characters, bidirectional marks, zero-width and tag characters, line
  and paragraph separators: the rule names and what peers say follow
  too) and its later lines indented, and one sent from a terminal marked
  `from terminal "<title>"` (the title's words one space apart, at most
  64 characters). On a terminal each line is wrapped at its width before
  the terminal would, every row after the first indented, so nothing
  anyone wrote can pass for a line of its own: `2026-11-17 14:02:07  kai 4f2c…a91e: hello`, `… bo
  77aa…0c1d joined the chat, added by studio 1a2b…9f0e (you)`, `… kai
  4f2c…a91e left the chat: its machine asked (no role there, or
  behind)`. Where this home stands, when it isn't in the chat, goes to
  stderr (`this home isn't in pair's chat yet: it waits to be let in by
  a device of an owner of pair's machine …`, `pair has no chat yet: only
  a device of an owner of its machine opens one …`, `… fell behind …`,
  `… holds nothing of pair's chat any more …`), and it ends 1 then.
  `--json`: one object an entry, as data, its words as they were sent:
  `kind` (`message`, `joined`, `left`, `not_sent`: this home's own
  message that was never sent, `not sent (its machine never took it;
  say it again): …`, `maybe_not_sent`: one that may
  not have been, `may not have been sent (this home lost the chat
  before it heard back; say it again if nobody saw it): …`), `number`
  (a message's, `{chat, sender, counter}`: its chat's id and its
  sender's device key in hex, and its sender's counter; `null` for a
  join or a leave),
  `order` and `at` (the machine's;
  `null` for the chat passed on) or `passed_on_by`, or `after` (the
  order a message never sent is shown after), the devices as
  `{name, fingerprint, you}` (`sender`, `device`, `added_by`, `by`),
  `sent_at`, `text` and `terminal` (a message's), `removed_by`
  (`machine`, `device`, `newcomer`), and `line`, the line above. A
  message kept as maybe not sent and then as what it became is printed
  once, as what it became.
- `yori chat <session> --follow`: the same, then each entry as it is
  kept, until the chat ends or Ctrl-C; where this home stands, and the
  machine not answering, on stderr as they change. A message printed as
  maybe not sent is printed again once what became of it is known, the
  line ending `(in place of the line of <its time> that said it may not
  have been sent)`; `--json`'s object has the same `number`, and takes the
  first one's place. While it runs, this
  home's client works the chat as the app does: lets in the devices an
  invite or a pairing of this home let in, passes them the chat it
  keeps, commits what the machine asks.
- `yori chat <session> <text>` (or `-` for stdin's, one line break at
  its end dropped): sent once the chat is up to date (so a message a
  client of this home sealed and never saw sent goes first), and said
  sent once the machine ordered it (`sent to pair's
  chat`; `--json`: `{outcome, session, order, at}`). At most 4 KiB, and
  not empty: else bad usage.
- `yori chat <session> --devices [--json]`: the devices in the chat, each
  with its role there as the session's machine says (`kai 4f2c…a91e,
  editor`), and those waiting to be let in, each with the `--add` that
  lets it in (`--json`: `{outcome, session, standing, unread, devices,
  waiting, held_back}`, each device with its `role`, `unread` what this
  home's person hasn't read; `yori chat` never says anything read),
  with the fewest digits of its fingerprint that name it alone among
  those waiting; and each device held back from being let in again with
  `held back until 14:05` (this machine's clock, from the time left the
  machine said; `--json`: `held_back: [{device, remaining_ms}]`). `--add`
  of one held back is refused (`held_back`: `desk (77aa 0c1d …) can be
  let in again from 14:05: it said it couldn't follow pair's chat`).
- `yori chat <session> --add <device> [--yes]`: lets a waiting device in
  by hand (one no client of this home let in, as `yori
  connect` lets a device in), named by its name here or at least 8 hex
  digits of its fingerprint (an ambiguous prefix is refused, listing
  those waiting; two of one name are told apart by fingerprint). It
  shows the device with its whole fingerprint and asks `[y/N]` first, on
  stderr (only `y`; `--yes` for scripts), and ends once the device is in
  the chat and passed the chat this home keeps; while the machine isn't
  answering it waits for it, saying so on stderr (`pair's machine isn't
  answering: waiting for it, to let desk (77aa 0c1d …) in and pass it the
  chat (Ctrl-C leaves letting desk (77aa 0c1d …) in to this home's next
  client)`), and a pass cut
  short goes on once it answers: 0 when this
  client, or another client of this home, passed it all (`let desk (77aa
  0c1d …) into pair's chat, and passed it the chat this home keeps`), or
  when another owner's device let it in first (`… studio-2 1a2b…9f0e let
  it in first, and passes it the chat`, `--json`'s `added_by`); 1 when it
  was given up (`given_up`: it no longer waits), or the machine took only
  part of the chat (`partly_passed`). Only a device of an owner of the session's machine
  adds (`only a device of an owner of pair's machine opens its chat or
  lets a device in`).
- A restart is printed at its place: `— the session's chat started
  over: studio 1a2b…9f0e let this home into the new one; what is above
  is from the one before —` (or `… this home opened the new one …`, `…
  the machine itself let this home in …`), and a rejoin `— let in again
  by studio 1a2b…9f0e —`; chats print one after the other, never mixed
  by the machine's order; `--json` gives `{"kind": "restarted",
  "let_in_by": …}` and `{"kind": "let_in_again", "by": …}` (a device, or
  `"this_home"`, `"the_machine"`). Older chats let go are said first:
  `— 3 older chats of this session were let go —`, in `--json`
  `{"kind": "older_chats_let_go", "count": 3}`. A hole in the chat
  history passed on: `2 of bo 77aa…000c's earlier messages weren't
  passed on`, in `--json` `{"kind": "not_passed_on", "sender": …,
  "missing": 2}`.
- A welcome offered is said on stderr (`1a2b…9f0e wants to let this
  home into pair's chat: accept it with yori chat pair --accept 1a2b9f0e`;
  from the machine's own device `the machine that relays pair's chat
  (1a2b…9f0e) wants to let this home in: accepting lets it read; …`,
  `why`: `offered`), and the command ends 1. `yori chat <session>
  --accept <device>` accepts it, named as `--add` names one, and runs the
  chat until this home is in (0, `--json`: `{outcome, session, device,
  accepted}`; 1 `not_offered` when no welcome from it waits).
- `yori chat <session> --remove <device> [--yes]`: at a device of an
  owner of the session's machine, takes the device out of the chat,
  named as `--add` names one, among the devices in the chat, and shown
  with its whole fingerprint before it asks `[y/N]` on stderr (`take kai
  (4f2c 91d0 77ab a91e) out of pair's chat? It reads nothing said there
  from then on; it keeps its role, and waits to be let in again.`). 0 once
  the removal is ordered (`took kai (…) out of pair's chat`; `--json`:
  `{outcome, session, device, removed}`); 1 when it isn't (`not_in_chat`,
  `yourself`, `busy`, `not_confirmed`, or the machine's refusal:
  `owners_only`, `only a device of an owner of pair's machine removes a
  device from its chat`).
- `yori chat <session> --drop [--yes]`: at a device of an owner of the
  session's machine, drops the session's chat that is stuck there (its
  files can't be read, or its relay keys can't be loaded), saying why
  and for how long, and that it is kept there as it was, never read
  again, and the next owner's device to open chat starts a new one; it
  asks `[y/N]` on stderr (only `y`; `--yes` for scripts). 0 once dropped
  (`--json`: `{outcome, session, dropped}`); 1 when the chat isn't stuck
  (`not_stuck`: `pair's chat isn't stuck on its machine: nothing healthy
  is dropped, and nothing was`), the person said no, or the machine
  refused (`owners_only`, `not_kept`).
- **From inside a terminal**: it acts as the
  terminal's starter, and the session's machine takes it only from a
  terminal its own user started: a message sent from one is marked as
  from it, by its title (else its address), inside what the sender signs;
  from any other it is refused, `chat from inside a terminal is only for
  terminals this machine's own user started: this one's starter keeps
  their chat keys on their own machine, not here`. `--on` isn't taken
  there (bad usage). The daemon never types a
  message into a terminal: an agent reads chat by running `yori chat
  --json`, as data.

**Exit codes**, as the orchestration commands': 0 done
(printed while in the chat, sent, listed, let in); 1 refused or
couldn't, `--json`'s object `{outcome: "refused", why, message, session}`
(`why`: `waiting`, `unopened`, `behind`, `joining`, `needs_update`,
`not_this_home`, `owners_only`, `not_in_chat`, `no_role`,
`no_key_package`, `held_back`, `commit_unknown`, `holding_too_much`,
`too_big`, `too_long`, `busy`, `not_waiting`, `key_package`, `given_up`,
`partly_passed`, `too_many_waiting`, `proposal_posted`, `sealed_change`, `yourself`,
`empty_commit`, `not_kept` (the machine couldn't write it down: say it
again), `machine_full` (the machine holds too much chat: say it again
later), `waits` (the machine can't have its chat back now, and why in
words), `not_stuck`, `no_session`, `restarting`, `cut_off`,
`not_confirmed`, `ended`, `new_key`, `away`, `closed`, `not_trusted`, `no_daemon`,
`failed`, `refused`); 2 bad usage, no object.

## The command line: other machines

Status: **Built**. Another
machine is reached by its key, with this home's key, at the addresses this
home keeps for it; its daemon decides everything by the key it proved.

- `yori machines relay <machine> on|off`: dial
  the machine through its home relay as well as at its addresses, so it
  is reached from anywhere, or only at its addresses. The machine is
  asked first, and must be reachable now: it lets this device in
  through its relay and is at its relay from then on (`studio is dialed
  through its relay relay.example.org as well from now on`); off undoes
  both (`studio is dialed only at its addresses from now on`). Only an
  owner of the machine; one that uses no relay refuses on, saying so,
  and off changes nothing (`studio uses no relay: it is dialed only at
  its addresses, as it was`); off is refused from a device that reaches
  the machine through its relay now, which it would cut off, and for a
  machine with no address, which only its relay reaches; one added with
  a `y1:` address has it on already. It goes through the client crate
  (`Client::set_relay`), as the app's toggle will; a machine from before
  relays is said to be.
- `yori machines [--json] [--no-check]`: each machine this home dials:
  name, fingerprint, addresses, what it gives this machine there, its
  relay (`relay relay.example.org` when this home dials it through it,
  `relay off (relay.example.org)` when it only keeps it, `no relay`;
  `--json`'s `relay`: `{relay, on}` or null) (`owner
  of that machine`, or roles in sessions: the role each session gives
  this home now, as a machine it reaches says in its listing, protocol
  20, else the one recorded when this home joined; `--json`'s `gives` too),
  and whether it answers now, dialed and said hello to for at most 3 s each,
  all at once (`online (direct, 0.4 ms)`, or `offline:` and why, with when a
  client of this home last reached it as its daemon keeps it, in the app's
  words: `offline · seen 2 days ago: no answer within 3 s`; one whose machine says nothing listens there is said
  at once, on Linux: `offline · seen 2 days ago: can't reach build at
  dev:4710 (nothing listens there); …`). Each one that answers is told to this home's daemon
  as reached, as every command that dials one with `--on` is, and, for
  as long as such a command's connection lasts, again once a minute while
  it answers and as it ends (the client crate's rule, `reach`); unchecked
  (`--no-check`), `not checked · seen 2 days ago`. One that refuses this home's
  key says so, never `offline`: `doesn't
  trust this machine: it said "this machine no longer trusts your key
  4f2c…a91e"`, and so does one this home was told that of before (by any
  client of this home: the app, `yori attach`, another `yori machines`)
  that doesn't let it in now (`… when it was last reached`): it may not
  even listen any more, and this home goes by what it said. Unchecked
  (`--no-check`) it says the same, from what this home keeps. A check that
  gets in again forgets it. Each line also says its SSH address (`ssh
  alice@build`, `ssh alice@build, port 2222`, or `no ssh address`), before
  whether it answers. `--json` adds `refused` (its words, or null), `ssh`
  (`{"address", "port"}`, or null) and `seen_ago_s`: how many seconds ago a
  client of this home last reached it, by its daemon's clock, after this
  check told it of those that answered (null if none has, or from a daemon
  before protocol 28). After the list, `direct paths are off: this machine's
  networks can't be read; a move is noticed only when the relay stops
  answering` while this machine's daemon says so (`yori net`).
- `yori machines add <name> <address>… --key <key>`: dial a machine from
  now on, by its key (as `yori key` prints it there), at those addresses
  (a host name or an IP address, with a port if it isn't 4710): one that
  already trusts this machine as a device (`yori trust add` there). On
  this machine only, never over the network; pairing and the SSH bootstrap
  record machines the same way.
- `yori machines rm <who> [--yes]` (asks first, saying this home's
  chats of its sessions are deleted at once), `yori
  machines name <who> <name>`.
- `yori machines ssh <who> <address> [--port <n>]`, `yori machines ssh
  <who> --clear`: give a machine the SSH address this home
  opens its folders in an editor over (`user@host`, or a `Host` of your
  ssh config, and its port if ssh's config doesn't say it), or take it
  away. On this machine only, never over the network (`MachineSsh`): `this
  home opens build in an editor over ssh as alice@build, port 2222 from
  now on`, `build has no SSH address here now`. One with whitespace or a
  control character, past 255 bytes, starting with `-` (`yori machines
  ssh build -- -oProxyCommand=…`), or port 0 is refused saying why,
  changing nothing. `yori connect` sets it too, and so does the app's SSH
  address card.
- **`--on <machine>`** on `new`, `attach`, `ls`, `ports`, `kill`, `rm`,
  `keep`, `exec`, `file` and `put` and `holders`: the same command on
  another machine (by its name here, or a fingerprint prefix; an unknown
  one is refused, listing the machines there are). Without it, this
  machine, as before. `yori ls --all` lists this machine's sessions and
  then each machine's, under its name (one that can't be reached says
  why). On another machine the folder you're in means nothing: `yori new
  --on` starts in that machine's home, `yori exec --on` runs there unless
  `--cwd`, and a relative path in `yori file … --on` is from there.
  A dropped connection ends an exec once the idle timeout has passed:
  `the connection to studio was lost; the command was ended`.
- `yori pair`: open a pairing window here
  (5 minutes, or one pairing), saying this machine's name and fingerprint,
  and wait; each machine that dials in is shown with what pairing lets in
  and its code: `laptop (9c0b…3619) at 10.0.0.4:52011 wants to pair: it
  will be let in as an owner of this machine, and can run anything here as
  matt. Does the other screen show 482 · 913? [y/N]`. Only `y` is a yes.
  A refused attempt leaves the window open; three close it. Attempts turned
  away, and ones that end before a code, are said as they happen (`an
  attempt from 10.0.0.9 was turned away: …`).
- `yori pair --anywhere`: the same window,
  for a machine outside this one's networks. This machine goes to its
  home relay while the window lasts, and the window says what the other
  machine's owner runs, wherever it is: `` On the other machine, wherever
  it is, run `yori pair y1:<key>@relay.example.org`. `` One that comes
  through the relay is shown with no address (`laptop (9c0b…3619)
  through this machine's relay wants to pair: …`). Refused when this
  machine uses no relay (`network.relay = "off"`).
- `yori pair <address> [--key K] [--both] [--name N]`: pair with the
  machine at `address` (an address, or the `y1:` address it showed,
  which is dialed through its relay and must answer with the key in
  it), which must be waiting: it says first what will
  happen, then `studio (4f2c…a91e) will let this machine in as its owner:
  it can run anything there as matt. Does the other screen show 482 ·
  913? [y/N]`, and once both said yes, `paired with studio (4f2c 91d0 77ab
  a91e): this machine is an owner of it now (`yori ls --on studio`)`; a
  no on either side, or nobody answering in 2 minutes: `the codes didn't
  match: nothing was paired` (or `… weren't confirmed in time …`), exit
  code 1. If this side said yes and the other never said how it ended:
  `the other machine never said whether it paired (…): check `yori trust
  ls` on it`. A line typed before a code was shown (typed ahead, pasted)
  never answers it: it is thrown away before the question is shown, so
  one typed the moment the question shows always counts, and a question
  answered is never asked again. With no terminal on stdin (a pipe, a script)
  nobody can compare the codes, so the answer is always no (`stdin isn't a
  terminal`). `--key` refuses any other key at the address; `--both` makes it
  both ways; `--name` is what to call it here.
- `yori pair --nearby`: the machines announcing on the LAN, numbered
  (name, fingerprint, address), and `Pair with which? (its number or
  name)`; the one picked is paired with as above, its daemon refusing it
  in the TLS handshake if it answers with another fingerprint than it
  announced. None nearby says
  so: a machine announces only while it listens (`yori pair` there).
- `yori attach --on studio …` shows `on studio` in its title. When its
  connection ends it dials again, at once and then after 250 ms doubling
  to 30 s, until the machine answers (then it attaches again and is
  redrawn, and drives again if it drove: studio holds a terminal it
  drove for it, however long it took and even though the app's pane on
  it attached again first, unless someone took it or another person
  attached it first meanwhile), refuses
  this machine's key (it stops, saying why), or you
  detach (`^] d`). A connection the machine closes refusing this home's
  key (its access was removed) isn't dialed again at all: the window ends
  saying so (`[your access to kai-box was removed]` for a session shared
  with you, `[studio refused this machine: …]` for a machine you own),
  and this home keeps what it said.
  A machine this home stops dialing meanwhile (`yori machines rm`, `yori
  connect --uninstall`) leaves the window as it is: it was asked for by
  name, and goes on until it ends or its connection does.
  Keys typed meanwhile, while it dials and while it
  attaches again, are never sent on the next connection, and the title
  says so (`not connected to studio: keys not sent`). A
  machine that turns the connection away for now is dialed again. When
  nothing has come from it for 10 s on a connection that hasn't ended, the
  title says `studio isn't answering: keys typed now may arrive late`:
  keys typed then go on that connection, in order, up to 64 KiB from when
  it stopped answering, and the rest are dropped (`not connected to studio:
  keys not sent`); once it is heard again the note goes.
- A machine that doesn't trust this one says so (`studio refused this
  machine: this machine doesn't trust your key 4f2c…a91e`), and this home
  keeps it; one that said so before and doesn't answer now says that
  (`studio refused this machine when it was last reached: …`); an address
  answering with another key is refused (`studio at 10.0.0.4:4710
  answered with another key (9c0b…3619)`); one
  that doesn't answer says what was tried and that its UDP port must be
  reachable. Before it exits, `yori` closes each connection to
  another machine, so that machine knows at once.

## The command line: forwards

Status: **Built** (protocol.md, Forwards). A forward opens one of a
machine's ports on this device: this device's daemon listens on its own
loopback and carries each TCP connection to the machine's loopback, so a
dev server an agent started on `build` opens here in a browser at
`localhost:3000`. Only an Owner of the machine; the daemon holds each
forward, so it lasts after the command returns, until it is stopped or
the daemon stops (a restart in place keeps it). Each command asks this
device's daemon on its socket (starting it if none runs) and says the
daemon's words when refused, exit 1.

- `yori forward <machine>:<port> [--local <port>]`: forward `port` on
  `machine` (as `yori machines` names it), and return once it listens:
  `build:3000 is forwarded here at localhost:3000`. Without `--local` it
  listens at the machine's port when that is free here, else at one the
  system picks, and says why (`build:3000 is forwarded here at
  localhost:49152 (port 3000 is taken here: Address already in use (os
  error 98))`); with it, at exactly that port, refused when taken (`port
  8080 is taken here: …`). Refused too: `nothing listens on
  build:3000`, `build isn't answering: …`, `build refused the forward:
  only an owner of this machine can open its ports`, `no machine is
  called "bulid" (…)`. One held already is said as it is.
- `yori forward --list [--json]`: each forward this daemon holds,
  `build:3000 at localhost:3000`, with `(nothing listened there when last
  tried)` for one whose port refused its last TCP connection (it stays,
  and each connection to it is refused at once until something listens
  again), or `no forwards`. With `--json`, an array of `{ machine, port,
  local, listening }`.
- `yori forward --stop <machine>:<port>`: `machine` as `--list` names
  it. It listens here no more, and its TCP connections are reset, so a
  download it cuts short fails rather than looking complete: `build:3000
  is forwarded no more`; refused `build:3000 isn't forwarded here`.
  `yori machines remove` stops the machine's forwards too.

What the port here opens to is said in sharing-and-security.md (A
forwarded port).

## The command line: servers by SSH

Status: **Built**. Installing Yori on a server you can reach by SSH, for
your user there, and pairing it in the same step.

- `yori connect <user@host> [--name N] [--port P] [--events FILE] [--yes] [--accept-new-host-key]`: runs your own `ssh`
  (as `ssh <user@host>` would: your ssh config and known hosts decide
  how it gets there and which host keys it accepts, and it asks you, in
  this terminal, anything it needs: a host key it doesn't know, a
  password, a security key; nothing is stored). `--port` is the SSH port,
  if it isn't the one ssh would use; `--name` what to call the server here
  (what it calls itself otherwise). One connection is opened and shared by
  every step (in a private folder under this machine's home, removed at
  the end); nothing is forwarded. `YORI_SSH` names another ssh to run.
- First it looks, changing nothing: the server's system (`uname`), home,
  any `yori` there and whether its daemon runs, with how many terminals
  (`alice@studio: Linux x86_64, home /home/alice; no yori there yet`).
  Then it says what it will do, as whom and where, and asks:

  ```text
  This will, on alice@studio, as alice (in its home only; no root, never sudo):
    1. copy yori 0.1.0 (build 07c51a99a422) (24.2 MB, SHA-256 0a5d101d0dc6e64f…)
       over ssh to ~/.local/bin/yori, and check it there before it is used
    2. start its daemon with a user unit, ~/.config/systemd/user/yori-daemon.service, enabled for every login
    3. run `yori trust add` there: studio will let this machine, laptop (ffce…9366),
       in as its owner, so it can run anything there as alice
    4. record it here as studio, at 127.0.0.1 and the port its daemon says, open it in an editor over
       ssh as alice@studio, and dial it over QUIC
  Its daemon makes its own home, ~/.yori. Nothing outside alice's home is changed.
  Go on? [y/N]
  ```

  Only `y` goes on, typed at a terminal after the question: anything else
  changes nothing, what was typed ahead is thrown away first, and with no
  terminal on stdin (a pipe, a script) every question is a no, as pairing's
  are. The name is the one it will be recorded under (`--name`, else what
  its daemon or its `config.toml` calls it, else its host name). Everything
  the server says is shown with its control characters replaced. It
  refuses, changing nothing, a server whose `~/.local/bin/yori` is a
  symbolic link or not a file, and one where a Yori daemon already runs for
  `~/.yori` from somewhere else (installing would end its terminals).
- **What it sends**: a Linux server (x86_64 or aarch64) gets the
  static build for its architecture from
  `~/.local/share/yori/servers/linux-<arch>/yori` (`$XDG_DATA_HOME`
  honoured), which `just server-builds` makes; a missing one says to run
  that. A Mac of this Mac's architecture gets this `yori`; any other Mac
  is refused ("build it there with `just install`"), and so are other
  systems. The binary goes over the connection's stdin into a private file
  beside `~/.local/bin/yori`, is checked against its SHA-256 there (a
  mismatch removes it and changes nothing), and only then renamed over
  `~/.local/bin/yori`. The check uses the server's own `sha256sum` (or
  `shasum`), so it catches a copy damaged on the way; it can't catch a
  server that lies about it.
- **Its daemon**: with a systemd user manager, a user unit
  (`~/.config/systemd/user/yori-daemon.service`: `yori daemon --service`,
  restarted if it fails, `KillMode=process` so the holders and their
  terminals never go with it), enabled and started. `--service` says its
  manager started it, so it restarts in place (below). If lingering is off it says what that
  means (terminals end when you log out) and asks `Run \`loginctl
  enable-linger alice\` there? [y/N]`; only `y` runs it (no root; if the
  server refuses, it says to ask its admin), never `sudo`. On macOS, a
  launch agent (`~/Library/LaunchAgents/yori-daemon.plist`, running `yori
  daemon --service` too). With neither
  (a container), it starts the daemon detached and says it won't survive a
  reboot. It then waits up to 10 s for the daemon's socket. A start
  command that fails there (`systemctl`, `launchctl` or `yori net`) ends
  the start at once, without that wait:
  `starting its daemon on alice@studio failed:`, what the command said,
  and which command failed with its exit status (`` `yori net` failed
  (exit 1)``); then what it did is taken back, as below.
- **Pairing**: `yori trust add --device - --name - --json` there,
  with this machine's key and name on its stdin (so neither is on a
  command line), lets this machine in as an owner, recorded as added by
  `ssh`; it answers with the server's key, name and port, and this home
  records the server (`yori machines` lists it) at the SSH host's address
  (as `ssh -G` resolves it) and that port, and, right after, its **SSH
  address**: the destination this was run with, as typed (`alice@studio`,
  or a `Host` name; an `ssh://alice@studio:2222` destination as
  `alice@studio` and port 2222), and `--port` only if it was given, which
  goes first (`MachineSsh`), which the app opens its folders in an editor
  over: `this home dials studio at 127.0.0.1:4710 from now on, and opens it
  in an editor over ssh as alice@studio` (`…, port 2222` with one). A fresh
  install and an update alike set it, so running this again with another
  destination changes it. If recording it fails, it says so (`; its SSH
  address wasn't recorded (…): \`yori machines ssh studio alice@studio\`
  records it`) and the machine stays recorded. SSH has authenticated both
  ends, so no code is compared. One way: the server gets nothing that
  reaches this machine.
- Last, it dials the server over QUIC: `installed and connected: studio
  (6cf2…d7c8), direct, 2.2 ms`, or `installed, but UDP port 4710 on
  studio isn't reachable from here (…): open it in the server's firewall`.
- **Again**: with Yori there, the plan says so (`yori 0.1.0 (build
  …) is there, its daemon running with 1 terminal`). A different build is
  copied and checked, its daemon is asked first whether it would hand over
  to it (one that can't take over is refused, naming what blocks it, and
  nothing changes), then it replaces the old one and `yori restart` runs there,
  keeping every terminal (`studio: restarted onto 0.1.0 (build …); 1
  terminal kept`, then a line for each file the new daemon left as it is
  or set aside, as `yori holders` says them: `studio: trust file left as
  it is: a later release wrote it (file major 2)`), and it
  ends `updated and connected: …`. A daemon its
  user unit or launch agent started restarts **in place**: the new build
  replaces it in the same process, so the unit keeps it as its main process
  (and restarts it if it fails), every terminal kept exactly: `studio:
  restarted onto 0.1.0 (build …) in place (pid 812); 1 terminal kept`. The
  daemon copies the new build from `~/.local/bin/yori`, the binary its unit
  or agent starts (so the update installs it there first), never from a path
  a client names. Before that, the unit or agent is brought to this
  build's, so one from before `--service` gets it: one exactly as an
  earlier bootstrap wrote it, before `--service` or after, is written
  again as this build writes it (a unit's first line counts as the
  bootstrap's when it begins ``# Written by `yori connect` ``, whatever
  wording follows), one edited since has only its `ExecStart` (or
  `ProgramArguments`) line changed, if that line is still the
  bootstrap's, and anyone else's is left alone. The user manager is
  reloaded (`daemon-reload`, which restarts nothing); launchd reads the
  agent again at the next login, as reloading it now would stop the
  daemon it runs without a handover. The running daemon is never
  restarted through its manager. The same
  build is left as it is. No automatic updates.
- **If it fails part way**, a fresh install takes back what this run did,
  and only that: it untrusts this machine there if it was trusted, stops
  the daemon only if this run started it (and a process only once that
  home's own daemon named it, or its command line says it is that home's
  holder: never a pid read from a file), removes the unit, the binary, the
  folders it made, and `~/.yori` if it made it (if `~/.yori` was there
  before, only what wasn't), and says so (`nothing of Yori was left on
  alice@studio`), or says exactly what it couldn't take back. Ctrl-C does
  the same. An update that fails leaves the old build running.
- `yori connect <user@host> --uninstall`: takes Yori off the server. It
  says first which terminals end (`end every terminal there (1 running:
  alice/1) and stop its daemon`), that `~/.local/bin/yori`, the unit or
  agent and `~/.yori` (its key, trust store, sessions and logs) go, and
  that this machine stops dialing it and this home's chats of its
  sessions are deleted at once, and asks. Then it ends each
  session's terminals, stops the daemon and waits for its holders, removes
  all of that and the folders the bootstrap made (if they're empty), and
  forgets the machine here, by the key its daemon said (as a key, never a
  name), or, when its daemon wasn't running, the one machine this home
  dials only at that host: `removed Yori from studio: nothing of it is
  left there, and this machine no longer dials it`.
- What it says of the server names it as this home knows it: the name it
  dials it by here (which running it again keeps), else `--name`, else what
  the server calls itself, and the SSH host only before there is any name.
  So `yori connect alice@dev --name testserver`, run again, says
  `testserver: restarted onto …`, and its `--uninstall` `removed Yori from
  testserver: …`. What ssh reaches (`This will, on alice@dev, …`, `nothing
  was changed on alice@dev`) names the destination.
- A server that answers with the key of a machine this home already dials
  at other addresses is refused (`… answered with the key of studio,
  which this home dials at …: nothing was recorded`), and a fresh install
  is taken back: it can't attach itself to a machine you know.
- With a user unit, the daemon is the unit's main process, and stays so
  through every update (above). What outlives logging out of SSH is
  lingering's: off, the user manager stops once the user's last session
  has ended (`UserStopDelaySec`, 10 s by default), taking the unit, the
  daemon and the holders' scopes with their terminals (as the bootstrap
  warns); on, they all keep running, whatever logind's
  `KillUserProcesses` says (it kills only the login session's scope). A
  server whose daemon predates restarting in place can't restart in
  place: its first update hands over as before,
  so the new daemon runs outside the unit, in a scope of its own in
  `yori.slice` where it can get one, until the unit next starts it (at
  boot, or with lingering off at the next login), with `--service` from
  then on.
- **`--events FILE`** (Built): alongside everything it
  prints and asks, which is unchanged (its questions are still answered
  in its terminal), `yori connect` (and `--uninstall`) appends one JSON
  object a line to `FILE`, made `0600` if it is missing and never
  truncated, each line written whole and flushed as it goes, for the
  app's add-a-machine card to follow. The events and their fields:
  `reaching`, `looked`, `plan` (`kind` `install`, `update`, `same` or
  `uninstall`; its `items` are the numbered lines as printed, without
  their numbers), `question` and `answer` (`go-on`, `linger`), `step`
  (`begin` and `done` around `copy`, `start` or `restart`, `trust`,
  `record` and `dial`, `text` the line it printed then or null; for
  `restart` every line it printed then, joined by newlines: the summary,
  then each file the new daemon left as it is or set aside), and last
  exactly one of `done` and `failed`. `failed` ends every run that ends
  with an error, refusals included: `why` is the error as printed, and
  `undone` what a failed fresh install took back (`nothing of Yori was
  left on alice@studio`), or, for a failed update, that the server keeps
  the build it had. With `--events`, Ctrl-C ends it with `failed` at any
  point (without, Ctrl-C before the first question ends `yori` at once,
  as before). A file it can't open is an error before anything is run;
  a write that fails later is said once, and the run goes on.
- **`--yes`**: its own questions (the plan's "Go on?",
  turning lingering on) answered yes as if typed, each printed with `yes
  (--yes)`; ssh's own are still ssh's. **`--accept-new-host-key`**:
  its ssh gets `StrictHostKeyChecking=accept-new`, so a host key seen the
  first time is recorded without asking and one that changed is still
  refused. The app's Add a machine passes both.

## The command line: updating

Status: **Built**. Each build
says its version and commit, `yori update` installs a published release
in place of itself, and `yori --version` says when a newer one is out.

- `yori --version` (and `yori-app --version`) says the release version
  and the commit it was built from: `yori 0.2.0 (a1b2c3d)` for the
  release pipeline's build of tag `v0.2.0`, `yori 0.2.0 (a1b2c3d, local
  build)` for any other (`just install`, a branch, uncommitted work, even
  the tagged commit built here). Daemons and holders carry it as their
  version (`0.2.0+a1b2c3d`, `0.2.0+a1b2c3d.local`: semver build
  metadata, which a hand-over compares without, so builds before M9a
  read it as they read `0.1.0`); `yori holders` and `yori restart` say it.
  **Its build:** the second line (from 0.1.3) says which build this binary
  is, its build id, as `yori holders` says a running daemon's (`daemon
  0.1.3 (build 1a2b3c4d5e6f) (pid 7)`), so a binary and the daemon running
  it can be told to be the same build: `build 1a2b3c4d5e6f`. When the
  binary can't be read to work it out, the line says why: `build unknown:
  <why>`. It is worked out only when the version is asked for (it reads
  the whole binary), never for any other command.
  **When a newer release is out**
  `yori --version` (and `-V`) adds a line after it, as this machine's
  daemon told it (`Release`):

  ```
  yori 0.4.17 (a1b2c3d)
  build 1a2b3c4d5e6f
  Yori 0.4.18 is out (this machine runs 0.4.17): yori update
  ```

  The line is there only when this machine's daemon is running and the
  newest signed release it knows of is newer than the one it runs,
  compared as versions (`0.4.10` is newer than `0.4.9`). `yori
  --version` never starts a daemon or makes a home for this, and never
  asks the releases' host itself: with no daemon running, one that
  doesn't answer within a second, `check_for_updates = false`
  (sessions.md, Settings), a daemon whose first check hasn't succeeded,
  or one from before protocol 33, it prints the version and the build
  only. The version is always the first line, which is all a script
  should read for it (`yori --version | head -n 1`).
- `yori update --on <machine> [<version>]`: that machine's daemon is asked
  to update it (`Update`), then how it went (`LastUpdate`) until it has
  ended, through the restart it makes: "studio is updating to release
  0.2.0", then "studio runs yori 0.2.0 (a1b2c3d)" or its daemon's reason,
  exit 1. No SSH.
- `yori update [<version>] [--force] [--real]`: the latest release, or that
  version (`0.2.0` or `v0.2.0`). In order, changing nothing until the new
  build is checked and the running daemon would hand over to it:
  0. it checks its own folder (where this `yori` is) and home as every
     install does (`yori check-install`, below), before anything is
     fetched: a `yori` outside `~/.local/bin` must have `YORI_HOME` set,
     neither at a real default folder, unless `--real` (not with `--on`):
     "The folders given are your real setup, not a trial install: install
     there even outside the defaults (a relative or empty folder is still
     refused)". The `yori` inside `Yori.app` (below) is checked by the
     folder the app is in instead: `/Applications` or `~/Applications`;
  1. it fetches the release's `SHA256SUMS` and `SHA256SUMS.minisig`
     (with `curl`, else `wget`, from
     <https://github.com/yori-project/yori/releases>; see
     docs/engineering/releases.md) into a folder beside this `yori`, and
     checks the signature with the key built into it
     (`crates/release/release.pub`; minisign's prehashed Ed25519 only),
     that its trusted comment names the version asked for ("asked for
     0.2.0, but the release fetched is signed as 0.1.9"), and that the
     list holds all four of a release's files: a half release is refused,
     naming what it lacks ("yori: release 0.1.0 lacks
     Yori-macos-aarch64.zip and yori-macos-aarch64: nothing was
     installed");
  2. it fetches this system's build and checks its SHA-256 against the
     signed list (a mismatch is refused and removed), and that it runs
     and says that version;
  3. `yori restart --check` with it: refused, `--force` or not, when it
     can't take over (protocol.md, the successor check); the same release
     is "nothing to do" unless `--force`, but a daemon still running
     another build is restarted onto this one;
  4. on macOS, where `Yori.app` is installed (`YORI_APPS_DIR`, else
     `~/Applications`), the release's app is installed by its own
     installer, as `just install` does;
  5. the build is renamed over this `yori` and `yori restart` run with
     it: the daemon restarts onto it, every terminal kept.

  **Inside `Yori.app`:** the app people download as a disk image holds its
  own `yori` (`Yori.app/Contents/MacOS/yori`), and is signed and notarized
  as one. That `yori` replaces the whole app: step 2 fetches the release's
  `Yori-macos-aarch64.dmg` into a folder beside the app, checks it against
  the signed list and copies `Yori.app` out of it (`hdiutil`, `ditto`), and
  in place of steps 4 and 5's rename the new app and the old change places
  in one rename. An app anywhere but an Applications folder, with your own
  homes, is refused before anything is fetched: "yori: nothing installed:
  Yori.app is in /Users/sam/Downloads, not in an Applications folder; quit
  Yori, move Yori.app to /Applications and open it from there".

  Any refusal leaves the old binary exactly as it was and the folder
  removed. `YORI_RELEASES` fetches from elsewhere (a `file://` folder laid
  out as the repository's downloads: the scenarios' stand-in); the
  signature is what's trusted, never the place. A debug build also takes
  `YORI_RELEASE_KEY` (a public key) and `YORI_RELEASE_AS` (a version it
  pretends to be, for `yori connect`), for tests; a release build never
  does.
- `yori update --check`: only the latest release's
  version, alone on a line (`0.4.18`), printed once its `SHA256SUMS` and
  `SHA256SUMS.minisig` are fetched (into a folder in the temporary
  directory, removed after) and the signature checked as step 1 does.
  Nothing is installed and no daemon is asked anything; a release that
  can't be fetched or isn't signed by the key says why and exits 1, and
  so does a half release ("yori: release 0.1.0 lacks
  Yori-macos-aarch64.zip and yori-macos-aarch64, so it isn't offered"). It
  is what this machine's daemon runs, at start and every 5 minutes, to
  learn of a new release (protocol.md, New releases), so fetching and
  the key are in one place. Not with a version, `--force` or `--on`.
- `yori check-install [--real] [--] <install folder>`: whether
  installing this `yori` into that folder may go ahead with this
  environment's `YORI_HOME` and `HOME`. Hidden from `yori --help`: the
  install scripts run it first, before `yori --version` or `yori restart
  --check` (so before any daemon is asked or any home made), and again
  before the binary is copied. Exit 0, saying nothing: it may. Exit 1, one
  line on stderr (`yori: nothing installed: …`) naming the folder, why and
  what to do: it may not. A **trial install** (`HOME` other than your home
  in the user database, an install folder other than `~/.local/bin`, or
  `YORI_HOME` other than `~/.yori`) must set `YORI_HOME`, and neither it
  nor the install folder may be at or inside `~/.local/bin` or `~/.yori`
  (of the real home, or of `HOME`, which may be someone's real home), nor
  be or hold the real home, nor hold `HOME` (nor be it, unless you own
  it). Folders are compared by what they are (device and inode), so a link,
  a bind mount or a macOS firmlink to a real folder is that folder; a link
  to a folder not there yet is followed as far as its target exists, and
  parts that don't exist yet compare as written. A relative folder, or
  `YORI_HOME` set but empty, is refused even in a real install. `--real`:
  "The folders given are your real setup, not a trial install: install
  there even outside the defaults (a relative or empty folder is still
  refused)", for a `YORI_HOME` you keep elsewhere or `yori` in
  `/usr/local/bin`; with `YORI_HOME` left to its default, `HOME` must
  still be an absolute folder. It reads the
  environment, the user database and the file system, and writes nothing
  and asks no daemon. The rule is the published crate
  `yori-install-folders`, which the app's installer follows for its own
  folders. A debug build takes `YORI_TEST_REAL_HOME` in place of the user
  database's home, for tests; a release build never does.
- `yori connect` on a machine running a release: the
  server gets that release. This machine fetches and checks the signed
  list, and refuses a release lacking any of its files before anything
  is planned, as `yori update` does ("yori: nothing was changed on
  alice@studio: release 0.1.0 lacks Yori-macos-aarch64.zip and
  yori-macos-aarch64: nothing was installed"); the server fetches its
  build itself with its `curl` or `wget`
  (the plan says "fetch yori 0.2.0 (a1b2c3d) there from its release
  (curl), SHA-256 … as the release's signed list says"), and the
  install step checks its SHA-256 there before anything is replaced.
  With neither there, this machine fetches and checks it (kept in
  `…/yori/servers/release-<version>/`) and copies it over as before. On a
  local build, the static Linux build `just server-builds` made is sent
  as before, but only if it is a build of this same version: one left
  from another checkout is refused ("… is another version than this
  yori (…). `just server-builds` makes one of this version"), which is
  what put a protocol the app couldn't speak on a server.

## The command line: stopping the daemon

Status: **Built**. `yori stop` stops this machine's daemon, whatever its
version, and leaves every terminal running in its holder
(architecture.md, Stopping). It is for what needs no daemon running for
a moment (a clean reinstall, moving a home), never for ending work:
nothing a terminal runs is touched.

- It finds the daemon by what the home holds, never by a message: the
  process holding `daemon.lock` that the kernel says listens on
  `daemon.sock`, once it has taken a connection there (only a daemon
  serving does). It holds on to that process (a pidfd on Linux, a kqueue
  watch with its start time on macOS), so a pid reused meanwhile is never
  signalled, checks once more that it is the daemon serving, sends it one
  SIGINT, which every release handles as a clean stop (one of 0.1.1 and
  older signalled just as it took its first connections, or as it
  restarted in place, could be ended by the signal itself instead, its
  socket left behind), and waits for it
  to exit and for the lock to be free. It writes nothing, makes no home
  and never starts a daemon. Each wait is at most 20 s. The home is said
  as an absolute path, whatever `YORI_HOME` gives.
- **Stopped**, exit 0, on stdout: `stopped the daemon (pid 812); its
  terminals keep running in their holders, and the next yori command
  starts a daemon again (an open Yori app does too)`. The next daemon
  adopts the terminals; their screens are rebuilt from what each holder
  kept, marked approximate, as after a crash.
- **None running**, exit 0: `no daemon running in <home>` (no home, no
  lock, or a free lock; a stale `daemon.sock` is left where it is: removing
  it without the lock could remove a starting daemon's).
- **Refused, nothing signalled**, exit 1, on stderr: a daemon that holds
  the lock but hasn't taken a connection within the wait (starting,
  handing over or stuck; see `daemon.log`); a listener the lock doesn't
  name; a listener with nothing holding the lock; a daemon of another
  user. Each says the pids involved (`pid unknown` for a lock naming
  none) and that nothing was signalled.
- **Signalled but not stopped**, exit 1: still holding the home at the
  end of the wait (the message gives `kill -KILL <pid>`, which ends it
  with its terminals still running in their holders); let go of the home
  but still running (another daemon may hold the home by then); stopped,
  with another daemon already holding the home (an open app or a service
  manager started it again); exited with the lock still held.
- **What starts it again.** The next `yori` command run here, an open
  Yori app (about 2 s after the lock is free), or a service manager that
  restarts on any exit. The unit and agent `yori connect` writes don't
  restart a daemon that exited cleanly, so for a daemon one of them
  started a second line says how to start it again under it:
  `it was started by its service manager: systemctl --user start
  yori-daemon.service starts it again under that manager` (macOS:
  `launchctl kickstart gui/501/yori-daemon …`; a manager whose unit or
  agent isn't found: `start it again through that manager`). It is the
  daemon's own word where it wrote one: a daemon says how it was started
  in `daemon.started` in its home as it takes the home (architecture.md,
  Persistence). For an older daemon, which writes none, it is advice read
  from the process: `--service` among its arguments, then its unit from
  its cgroup (Linux: only a unit of the user's own manager, which
  `systemctl --user` starts; any other gets the generic line) or the
  agent's domain from launchd (macOS).
- Only this machine's daemon: there is no `--on`.

## The command line: exec, files and put

Status: **Built** (pending the owner), on this machine. The daemon decides
each; a refusal says why, exits with 1 and changes nothing.

- `yori exec [--timeout SECONDS] [--cwd FOLDER] [--env NAME=VALUE]…
  [--stdin] [--json] -- cmd…`: run `cmd` without a terminal, through your
  login shell, in the folder you're in (or `--cwd`). Its stdout and
  stderr are written out as they come, each cut at 1 MiB (it says so on
  stderr). Its input is empty unless `--stdin`, which sends what `yori`
  reads from its own stdin (at most 1 MiB), so a script's open stdin never
  makes it wait. It is ended after `--timeout` seconds (60 by default, at
  most 3600). Its exit code is passed on: the command's own, 128 plus the
  signal that ended it, or 124 if it ran past its timeout (saying so).
  `--json` prints one object when it ends instead: `code`, `signal`,
  `timed_out`, `stdout`, `stderr`, `stdout_cut`, `stderr_cut` (output that
  isn't UTF-8 is shown with U+FFFD). Pressing Ctrl-C ends `yori`, and with
  it the command. A daemon restart ends it too: `yori exec` says `the
  daemon restarted; the command was ended` (or, if the daemon went before
  it could say, that it went away). A fish user's command runs through
  `fish -l`; a shell that takes no `"$@"` (nushell, csh) gives way to
  `/bin/sh -l`.
- `yori file read <path> [--json]`: the file's bytes on stdout (at most 8
  MiB; it says on stderr when it was cut). `--json`: its `path` (symlinks
  followed), `size`, `modified`, `mode`, `stamp`, `cut` and `text`.
- `yori file write <path> [--from FILE] [--if-unchanged STAMP] [--json]`:
  replace the file (or make it) with what stdin (or `--from`) holds, at
  most 8 MiB, atomically, keeping its mode: `wrote <path> (<n> bytes)`.
  With `--if-unchanged` and the `stamp` a read gave, it is refused if the
  file has changed since (`… changed since it was read`).
- `yori file edit <path> --old TEXT --new TEXT [--old … --new …]
  [--if-unchanged STAMP] [--json]`: each old text, which must be there
  exactly once, becomes the new text after it, in order: all, or none.
- `yori file ls [path] [--json]`: a folder's entries (this one by
  default), hidden ones too: kind, size and name, one a line.
- `yori put <file> --to <terminal> [--name NAME]` (`-` reads stdin, and
  then needs `--name`): send the file (at most 64 MiB) to a private folder
  for that running terminal, removed with it (`yori rm`), and print its
  path, for the program there. A name already there is kept; this file takes the next free name.
  An owner, or the terminal's driver (when it begins, and still as it
  ends). The name may hold no control character; names and paths are
  printed with control characters escaped, here and in `yori file ls`.
- A relative path is from the folder you're in (the daemon is on this
  machine; over the protocol a relative path is from home). With `--on`,
  every one of these goes to another machine, as the command line's other
  machines say (above).

## Microphone pass-through (CLI boundary)

Microphone pass-through is initiated only by human-controlled desktop app
connections over the client protocol (never by an in-terminal program or
CLI start command). `yori mic --home <YORI_HOME>` is a hidden internal
helper subcommand launched automatically by `yori-daemon` on Linux, just
like `yori holder`. `yori history` exports coalesced `mic_used` metadata
entries (`kind: "mic_used"`) in `--json` and human output.

## Sandbox (local VM)

Local owners on a supported host manage the daemon-owned Linux sandbox VM
through `yori sandbox`:

- `yori sandbox status [--json]`: live phase, generation, verified key
  fingerprint, effective vs configured network and resource policy, mounted
  folders, and active problems.
- `yori sandbox start | stop | restart | repair | reset --yes`: lifecycle
  controls. `reset --yes` wipes the mutable VM disk back to a fresh base
  image while `repair` re-verifies or re-downloads the signed base image
  without touching `disk.img`.
- `yori sandbox config [--name NAME] [--network internet|offline|full]
  [--resources auto|manual] [--cpus N] [--memory-mib N] [--disk-gib N]
  [--rosetta true|false] [--json]`: update persisted sandbox policy.
- `yori sandbox mount add <path> [--json]` / `yori sandbox mount rm <name>`:
  mount a host folder read-write at `/workspace/<name>` inside the guest
  (edits inside `/workspace/<name>` modify host files directly; restart
  the sandbox to apply mount changes).
- `yori sandbox clone <path> [--name NAME]`: package and copy a host folder
  into `/home/yori/projects/<name>` on the guest's isolated disk (edits
  there never touch host files).
