# Architecture

Status: **Draft**. The first milestone (crates `proto`, `daemon`, `yori`) is **Built**, and so are
the terminal core (`crates/vt`, built in M2), the holders, and
sessions of terminals with transport grants, and protocol
version 4's channels and credit.
The rest of sessions, protocol version 4 and persistence are settled
(2026-11-04), and so is the app's foundation, `crates/client` and
the app, on macOS and Linux; what of them
isn't built stays Draft.
`crates/client` is **Built** (Client, below).

## Components

```
┌──────────────────────── a machine ────────────────────────┐
│                                                            │
│  yori app (native UI) ─┐                                   │
│  yori CLI ─────────────┼── Unix socket (Owner) ──┐         │
│  agents (via CLI) ─────┘                         ▼         │
│                                          ┌─────────────┐   │
│                                          │   daemon    │   │
│                                          │  sessions,  │   │
│                                          │  members,   │   │
│                                          │  screens    │   │
│                                          └──────┬──────┘   │
│                                                 │ holder   │
│                                          ┌──────▼──────┐   │
│                                          │ PTY holders │   │
│                                          │ (programs)  │   │
│                                          └─────────────┘   │
└──────────────────────────────┬─────────────────────────────┘
                               │ QUIC, end-to-end encrypted, dialed by device key
             direct (LAN, VPS) │ or via relay (hosted, optional)
┌──────────────────────────────▼─────────────────────────────┐
│ another machine / a collaborator's app                     │
└────────────────────────────────────────────────────────────┘

hosted service (optional): accounts, teams, device certificates,
invite links, machine directory, relay
```

| Component | Crate / binary | Owns |
|---|---|---|
| Protocol | `crates/proto` (`yori-proto`) | Message types, framing (the handshake, then a channel and a message in every frame), versioning, settling a connection's protocol major (`major`, `settle`: the local socket's preamble and its answer, the `yori-majors` frame, a client's settling with a daemon of 0.1.1 read by its first bytes or none), major 1's envelopes and first frames (`m1`), and the keeping helpers every kind of file Yori keeps is read and rewritten through, so a release keeps what it doesn't understand of a file a later one wrote (`keeping`; engineering/schemas.md). Its `legacy` module: 0.1.1's protocol types, frozen (engineering/daemon-testing.md, "Golden bytes"). No I/O policy. |
| Daemon | `crates/daemon` (`yori-daemon`), run by `yori daemon` | Sessions, terminals, screens, members, roles, control, persistence, transports, and the holders (run by `yori holder`; Built) that keep programs running across daemon restarts. It logs through `yori_daemon::Log` (`Config::log`): stderr by default, which `yori daemon` sends to `daemon.log`; the scenario harness gives an in-process daemon a log in its machine's home. |
| CLI | `crates/yori` (`yori`) | Command line for people and agents; minimal terminal client (`yori attach`), built on the client crate as the app is (D27): only its window (raw mode, the `^]` keys, the person's look, the crop, the title's words) is its own. Its own connection, for the requests the client crate doesn't carry (`yori restart`, `yori holders`), settles the protocol major as the client crate does. |
| Client | `crates/client` (`yori-client`), **Built** on protocol version 26 | The app's only way to a daemon, and `yori attach`'s: sessions, terminals, attach, input, resize, control and events, who is at an attached terminal and what of control is news (`Presence`, `ControlNews`: one model both clients keep, and the words that say the news, `ControlNews::words`, each client naming people and the terminal its own way), in its own types, never `yori-proto`'s or `yori-net`'s, so a protocol change stays inside it (everything of the protocol is in its `v17` module). Pairing, nearby machines and each machine's live state; invites and joining with a key code; each session's structure and the machine's pins; each terminal's foreground program; leaving a session for good; a terminal's history before attaching; the machines this home dials kept current, read again whenever the daemon says they changed, and another machine's connection closed as its client goes; each machine's SSH address and setting it (`Machine::ssh`, `Client::set_ssh`); renaming a machine by its fingerprint (`Client::name_machine`); each session's history, its new entries as they are recorded, and their words, which the app's history tab and `yori history` both print (`Client::session_history`, `ended_sessions`, `history_news`, `history::words`; protocol 22), and a terminal attached again by the id its daemon named. The forwards this device's daemon holds: opened, stopped, listed and kept current as it tells them (`Client::forward`, `stop_forward`, `forwards`, `forward_list`; `yori forward` asks through them), and each terminal's ports in the listing (`Terminal::ports`) and every port of the user's programs (`Client::ports`). Find over the lines a client holds, plain or a regular expression, so every client finds alike (`find`; the app's terminal panes and viewer). This machine's daemon through its socket, an in-process daemonless home (`Client::connect_home`, holding `daemon.lock`, `device.key`, `trust.json`, outgoing pairing, LAN mDNS discovery, invite joining and local loopback forwards for platforms without a local daemon such as Windows in M9e; remote clients pass `here.remote_options(options)`), or another machine's over QUIC (`Client::connect_to`), dialed with the home's key, with the same API and the same reconnecting. Each connection offers protocol major 1 (the socket's preamble; the names `yori/1`, then `yori`, over QUIC) and speaks whichever major settles: major 1 with a daemon of this build, legacy with one of 0.1.1 (protocol.md, "The protocol major"); its major-1 hello lists the capabilities it reads (`CAPABILITIES_READ`). With `test-hooks`, a client offers legacy alone, as 0.1.1's does (`Options::offering_legacy_alone`), and `fake::in_major_one` plays a daemon of this build for tests. One connection per daemon: channel 0 for requests and the subscription's events, a channel per attached terminal with its own credit, granted back as the app feeds its screens. Passes terminal bytes through unparsed. Reconnects after a daemon restart itself, resuming its subscription. Finds `yori` and starts the daemon when none runs, through `yori ls` until the CLI's start logic moves into it after M3; never stops, signals or restarts a daemon or a holder. Runs on its own tokio runtime thread and hands the app events through channels. Chat end to end (`Client::chat`, `yori_client::session_chat`): every MLS step through `crates/chat`, for the app and `yori chat` alike, the home's chat folder (`chat/`, below) worked one step at a time under its lock, the devices this home's invites let in added and passed the chat it keeps, and the system clock passed in as the chat's clock. Its contract tests (`crates/client/tests/contract.rs`) run against a real daemon; protocol 3's implementation is gone. command-line.md, "The client crate". Its `legacy` module: 0.1.1's chat file types, frozen (engineering/daemon-testing.md, "Golden bytes"). |
| Terminal core | `crates/vt` (`yori-vt`), **Built** | Our safe wrapper over libghostty-vt (D14): parse, resize and reflow, screen text, scrollback, program-set title and directory, redraw (D16), a screen's history for a pane that attaches, and snapshots that save and restore a whole screen, scrollback included (D17). Its build script builds libghostty-vt from Ghostty's source at the commit `crates/vt/pins.env` pins (here the `vendor/ghostty` submodule; for a crate user, GitHub's archive of the commit, checked against the pinned tree's SHA-256) with the pinned Zig, installing it if none is found, and links it statically. Used by the daemon, `yori attach` (its own copy of the screen: the program's title, cropping a smaller window) and the scenario harness; later by the app (its render state and the key, mouse, paste and focus encoders). |
| Network | `crates/net` (`yori-net`) | A machine's identity (**Built**): its device key (`device.key`), fingerprints, the trust store (`trust.json`: devices, members, the machines a home dials, each with what it said when it refused this home and its SSH address, `ssh`, and invites) and the names in them, their formats and how they are read and written (private, atomic, capped; `trust.json` keeps when a client of this home last reached each machine, `last_seen`). And the QUIC transport between machines (**Built**; D22): `tls` (raw-public-key TLS 1.3 on rustls and *ring*, no tickets or early data), `quic` (quinn: a `Listener` on one UDP socket with the handshake and connection limits, a `Dialer` that tries every address of a machine and keeps the first with the right key, one stream per connection; a forward connection's congestion control yields, `quic::Yields`, holding the queue it adds at the bottleneck near 5 ms so a forward never fills a buffer a keystroke waits in: protocol.md, "A forward connection yields"), `address` (what a machine is dialed at). Pairing's exchange (**Built**): `pair` (the messages on a `yori-pair` stream, the commit-then-reveal exchange bound to each TLS session's exported keying material, the six-digit code and the confirmation, which key codes reuse) and `nearby` (announcing and browsing: mDNS by mdns-sd for `yori daemon`, the harness's LAN in tests, or nowhere). It decides nothing: the daemon is the one writer of both files and decides every connection by them, by the key the transport proved; its `pairing` module holds the window, its limits, and both sides of a pairing. Key codes and joining with one (**Built**: `code`, the word list in `words.txt`, the salted verifier kept and the proof a joiner sends; `join`, the joiner's side on `yori-pair`, which runs `pair`'s exchange too) come here too. And the relay path (**Built**; D34): `relay`, the sockets beneath quinn that send each packet to a direct address or through a relay (a listener's one UDP socket, shared with its connection to its relay, which it comes back to when lost; a dialer's one place at each relay, with a socket for each connection dialed there), and the trait a relay is asked for through (`relay::Relay`), so this crate needs no relay code; `quic` races a relay with the direct addresses (`Dialer::dial_through`) and says which way a connection goes (`Via`); going direct (**Built**; D30): `relay::direct`, a connection through a relay that its daemon let in (`Connection::go_direct`) telling its addresses inside itself, probing the other end's with challenges only the two ends can answer, and moving to the first path that answers and back when it goes quiet or stops carrying the connection; and `quic::moving`, each move a new connection on the new path (ALPN `yori-move`, let in by the daemon by its key as any dial) that carries the one stream on from where the old one left off, beneath the client protocol, so its holder sees one connection; a connection dialed straight to a machine with a relay can move too, where both ends speak `yori-movable` (`quic::movable`). The daemon's `invites` module holds the invites waited on, the joins under way and the guessing limits, and routes each `yori-pair` connection to pairing or joining by what its `Hello` says. Its `legacy` module: 0.1.1's pairing, moving and direct-path messages, frozen (engineering/daemon-testing.md, "Golden bytes"). |
| Chat | `crates/chat` (`yori-chat`), **Built** | A chat: an end-to-end encrypted group of devices by MLS (RFC 9420, through `mls-rs` and its RustCrypto provider, pinned exactly), deciding only: no sessions, daemons, network or files. The chat key and the relay key, each signed once by its home's device key (the **binding**), carried in MLS as a basic credential; the identity check that refuses a key its device didn't sign, when adding and when taking another's commit; the rules (only a device in the chat adds one, the relay may only ask for a removal, no commit from outside, the chat's relay never changes); a device's side (`Home`, `Chat`: key packages, create, join, add exactly the device let in, remove, send, receive, commit what waits, a newcomer's history sealed to it alone in bounded pieces, each signed by the device that seals it, and gathered only from the device that added the newcomer; a welcome never replacing a chat the home's store holds; a `Chat` whose store refused a write doing nothing more until it is loaded again) and the relay's (`ChatRelay`, on the library's external client: one commit to an epoch, the rest refused with a reason, a removal asked for with the relay key, its public state as bytes, handed back with every step that changes it; no key that opens a message); a message (text of at most 4 KiB, signed inside by its sender's chat key with a per-sender counter and the sender's time, so it proves itself live, kept and in history). State goes to stores given in (`yori_chat::store`: the library's two and the sent counters; in-memory ones for tests) and nothing sealed is returned before its state is stored; time comes from a clock given in. It uses `crates/net` only for the device key and `Secret`. The daemon links it for relaying (the relay's side only) and the client crate for everything else (`yori_client::session_chat`). `crates/chat/README.md`. |
| Scenario harness | `crates/scenario` (`yori-scenario`; the published core since M9c), with `crates/scenario-macros` for `#[scenario]` | The core both ends build on, knowing neither: the `World` of a run and what an end adds to it, isolated process `Machine`s (the real daemon binary) or a kind an end adds, `Person`s with a protocol client (offering major 1 and speaking whichever major settles, as the client crate does), at the real `yori` command line in a PTY (read through `crates/vt`), or with a client of a kind an end adds, condition waits, the transcript and `story.md`, the watchdog, servers reached by SSH (a Docker container running sshd with no `curl` or `wget`; `fixtures/sshd`, compiled in), the run's release host every process of a run fetches releases from (`YORI_RELEASES`, serving the releases a runner fetched and checked), and the runner each end's binary is, which takes each program as a variable names it, or builds it, or fetches it from a release. It reaches a machine only through the daemon's interface for tests (engineering/testing.md), never `yori-daemon`, the app, `yori-relay` or `yori-relay-client` (`just check` fails if it does, as it does for each end beyond its own list, `scenario-ends-apart`). Test-only: nothing in the shipped binaries depends on it. See engineering/scenarios.md. |
| The daemon's scenarios | `crates/daemon-scenarios` (`yori-daemon-scenarios`) | The daemon's end of the harness: in-process machines (the daemon in the harness's process, for exact roles), the run's relay (the relay program, through `crates/test-relay`), the meddling relay, strangers, a published release's relay, the daemon's own checks of its files and its shared build, the relay program (`YORI_RELAY_BIN`, else a release's, fetched), and the source builds of `yori` and of the static Linux `yori` servers get (which it also makes for the app's end's runs, `yori-scenario build server`); every scenario without app people, run by the `yori-scenario` binary. Holds the One build lines for the daemon's crates and the workspace's One build check. Reaches neither an app crate nor `yori-relay`. Test-only. |
| A machine's end of the relay | `crates/relay-client` (`yori-relay-client`), **Built** (a crate of its own since M9c) | Connect to a relay, prove a key, listen, dial, send and receive packets, follow the machine's networks and take a connection over. It offers both protocol majors of the relay protocol (`yori-relay-protocol`, from crates.io) and speaks the one the relay settles: major 1 with a relay that speaks it (`yori-relay` 0.2.0 and later), legacy, byte for byte, with the deployed relay (0.1.0) (protocol.md, "Through a relay"). It implements `crates/net`'s trait for a relay (`yori_net::relay::Relay`, which a `RelayAt` is), and holds the one rule for dialing a machine this home dials, at its addresses and through its home relay while this home has the relay on for it (`Dialed`), for the client crate, `yori` and the daemon's forwards alike. `crates/net`'s tests, the daemon, the client crate, `yori` and the daemon's scenarios depend on it. |
| Releases | `crates/release` (`yori-release`), **Built** (a crate of its own since M9c) | Where Yori's releases are published, the key they are signed with, fetching one and checking its signed list and each build. `yori` (`yori update`, `yori connect`) and the scenarios depend on it; where to fetch from and which key to check with are theirs to say. |
| Schemas | `crates/schema` (`yori-schema`), **Built**; published from the first release that holds it | Protocol Buffers tooling for every Yori repository, which installs it at a pinned version: from `schemas.toml`, it generates each crate's Rust and descriptors from its schemas (protox and prost-build, so no `protoc`) and the capability registry's constants, and checks every change against the last release's baseline: within a protocol major, only additions (engineering/schemas.md). It owns `yori/options.proto`, which it gives every schema. No shipped crate depends on it. |
| The pins | `crates/pins` (`yori-pins`), **Built** | This repository's tooling for `crates/vt/pins.env`, never published: checks the Ghostty submodule against Ghostty's pins and that `yori-vt` packages for crates.io (`just check`). It compiles `crates/vt`'s build modules in place, and the `crates/zig` modules they use, and depends on no Yori crate. |
| Zig | `crates/zig` (`yori-zig`), **Built** | The pinned Zig, never published: `crates/zig/zig.env` pins its version and each system's tarball SHA-256; installs it (`just zig`, the static builds) and makes those pins from Zig's signed tarballs. Its fetching modules are `yori-vt`'s build script's, linked into `crates/vt/build/` with `zig.env`, so `yori-vt`'s package holds them. Depends on no Yori crate. |
| The relay for tests | `crates/test-relay` (`yori-test-relay`), tests only | The relay program, `yori-relay` (the one `YORI_RELAY_BIN` names), started for a test on loopback and reached only through the relay's interface for tests: its settings for tests, listening line, counts socket and stop. The daemon side's tests reach a relay through it as machines do, as a program of another repository; it depends on nothing of the relay's library and on no daemon crate, and `just check` fails if it reaches `yori-relay`. |
| Golden bytes | `crates/golden` (`yori-golden`), tests only | What a released build encoded, kept as files a test compares with (or writes, with `YORI_GOLDEN=write`); samples of a serde type made from its shape, every enum inside taking each of its variants and numbers near their limits, so a frozen copy of a type and the release's own are filled alike; and the tests that hold a frozen copy to both (engineering/daemon-testing.md, "Golden bytes"). |
| Hosted service | separate repo (planned) | Accounts, teams, device certificates, invite links, directory. Yori's hosted relay runs `yori-relay`. |

## Rules of ownership

- **The daemon is the authority** for everything about its machine: which
  terminals exist, what they show, who is in each session and with which
  role, who drives. Clients never decide these; they ask.
- **Roles come from a grant the transport attaches to the connection**
  when it is accepted (D3, D18; Built): `yori_daemon::Grant`
  is either *Owner of this machine* (`Grant::Machine`: Owner in every
  session, and the only grant that may start new sessions, see the
  daemon's status or restart it) or *a role in these sessions*
  (`Grant::Sessions`, by session id). The local Unix socket (mode 0600, in
  a 0700 home) grants Owner of this machine. Network connections will get
  what their key, invite or account certificate grants (M4); the scenario
  harness's in-process machines grant viewers and editors their exact role
  in each session they join, adding it to the grant (`SessionGrants`) as
  an invite accepted later would. A connection joins a session (`Join`,
  or by attaching to, starting or creating a terminal in it) and is a
  member with the role its grant gives there until it leaves (`Leave`, or
  hanging up); a session it has no grant
  for is refused exactly as one that doesn't exist, so nothing about it
  is sent. The daemon decides every request by the grant, at the time of
  the request. `Hello` carries a display name only.
- **Clients hold only views**: what is focused, scrolled, zoomed, open,
  selected, and typing predicted ahead of the echo. Each client keeps its
  own copy of a terminal's screen (libghostty-vt, fed the daemon's bytes)
  to draw these from. A client that disappears takes nothing with it.
- **Terminal bytes and shared structure travel separately.** Terminal output
  is an ordered byte stream per terminal, with the daemon in charge. Shared
  structure (a session's tabs and splits, a machine's pins) is a document
  the daemon keeps and orders edits to, told as events (see "Shared
  structure").

## Daemon internals

- **Terminals** run in PTYs. Output feeds a screen model (`crates/vt`) under
  the same lock that broadcasts it, so "screen now + live bytes after" is
  always consistent for a joiner. A member who falls behind is redrawn from
  the screen, not replayed.
- **Screens: one model for every client**. Every client (the CLI, the app,
  later mobile) runs libghostty-vt itself and is sent bytes: a redraw, then
  live output. There is no per-cell diff protocol and no per-client
  rendering in the daemon.
  - **One redraw per screen state.** The terminal keeps the redraw of its
    screen's current state (`Terminal`'s state, keyed by the output offset
    it reflects, the size and a count of resizes), built the first time a
    joiner or a member who fell behind needs it, under the terminal's lock,
    and shared as `bytes::Bytes` by everyone who needs it at that state
    (output too: one copy, however many channels it is queued for).
    Two guards: any output (modes change only through output) or resize
    drops it, and its key is checked against the screen's on every use, so
    it is never sent for another state. The
    frame budget is cached the same way: the redraw within one message,
    else without the primary screen behind an alternate one, else why it
    can't be sent. A daemon test counts the builds (`Daemon::redraws_built`,
    for tests only, in no protocol).
  - **The terminal has its driver's size.** Every other member fits it on
    their own device (the app scales or pans, and crops in part 1; `yori
    attach` crops); a watcher's window never resizes it. A new
    driver's size is announced under the terminal's lock, before any output
    at that size.
  - **A member who falls behind gets the latest redraw**, never a backlog
    of what they missed, and a `Presence` with it (`Terminal::resync`, one
    lock), since the presences they missed were dropped too. Falling
    behind is per channel (protocol version 4): each attached
    terminal's channel has 1 MiB of byte credit that its client grants
    back; a forwarder task per channel sends the terminal's events within
    it, and once the client has caught up sends the latest redraw. The
    program never waits: the terminal applies every byte, and a channel
    only decides what it is sent.
  - **Each client's own:** scroll position, selection, zoom and typing
    prediction. None reaches the daemon or another member. Typing stays
    one driver per terminal.
  - **Later:** if mobile bandwidth needs it, compression per channel
    first (protocol.md).
- **Exec, files and put, Built:** `yori_daemon::transfer`
  decides each request by the grant and runs each exec, read, write and
  put as a **transfer** on a channel of its own (a `Lane` of the
  connection's channels, beside its attached terminals), its bytes within
  the channel's credit both ways; `yori_daemon::files` resolves, checks
  and writes paths (atomically, off the async threads). An exec runs in
  the current holder (`holder::exec`), so it
  gets a terminal's cgroup, cap and token sweep; the holder ends the execs
  of a daemon connection that ends, and the daemon ends an exec whose
  channel closes. A holder left with nothing to run, terminals or execs,
  exits.
- **A machine's worktrees, Built:**
  `yori_daemon::worktrees` finds the git repositories under the user's
  home, tells each worktree's facts and size on disk, and removes a
  linked one, for an Owner of the machine only (protocol.md, A
  machine's worktrees).
  - **The search** (`worktrees::search`) walks folders only, nearest
    first, on a thread of its own (`worktree-search`), so it holds up no
    terminal and no request but the one that waits for it: it stops at a
    folder holding `.git`, passes over hidden folders, symbolic links,
    `node_modules`, `target` and any folder on another file system than
    the home's (by device id: a mount that no longer answers isn't
    walked), and is bounded by 100,000 folders and 500 repositories,
    never by depth. It runs no git.
  - **What is kept** (`worktrees::repositories`): the folders the last
    search found, in memory and in `state/worktrees.json`. An ask is
    answered from them at once, and starts the next search behind its
    answer when the last is over 5 minutes old (`worktree_search_age`);
    nothing searches on a timer, and nothing watches the file system.
    Only an ask with no search to answer from waits for one. The file
    is written under a lock of its own, each time what is known then.
  - **The reads** (`worktrees::listed`, `worktrees::read`): each answer
    asks git for every known repository's worktrees and each one's facts
    afresh, every repository and worktree side by side but at most four
    git processes at once, one folder asked about for each repository
    (`worktrees::found` follows each found folder's `.git` to its
    repository first), as child processes of the
    daemon (`worktrees::git`: 30 s each, ended with the request), every
    one with optional locks off and the repository's own monitor, diff
    program and text converter never run, so nothing is written under a
    program working there and nothing a repository names is started. A
    worktree whose read fails is told as unreadable with git's reason,
    never left out; a bare repository's worktrees are read from the bare
    repository. Which terminals work in a worktree
    (`worktrees::terminals`) comes from the daemon's own listing: the
    innermost worktree holding each running terminal's folder. Each
    list says the daemon's clock as it answered, what each worktree was
    compared with, and a generation (`worktrees::generations`), as each
    removal does: a number counted on from the daemon's clock at its
    start, or from past the last one a removal took, kept in
    `state/worktree-generation`, by which a client tells a list read after a removal, across
    restarts too.
  - **What is told** (`worktrees::cleanable`): only what can be cleaned
    up, each repository's linked worktrees, never a main checkout nor a
    repository without a linked worktree: the daemon reads everything,
    and leaves the rest out as it answers.
  - **Sizes** (`worktrees::size`, `worktrees::sizes`): a worktree's size
    is the disk blocks everything in its folder uses, build output too,
    symbolic links not followed, nothing on another file system, a file
    with several names once (`size::on_disk`, a plain walk: 24 GB in
    40,000 files took 0.37 s on the dev machine, 0.07 s cached). It is
    never measured in an answer: an ask takes the sizes known at once
    and queues each linked worktree with none, or one as old as a search
    may be (`worktree_search_age`), for a thread of its own
    (`worktree-sizes`, `sizes::measuring`), which measures them one at a
    time and ends when none waits. Each walk runs on a fresh thread
    (`worktree-size`) and is waited for at most 60 s (`WALK_LIMIT`): one
    that doesn't end is left to itself, its worktree kept as not
    measured for the usual 5 minutes and not walked again while that
    walk goes on, so a folder that never answers holds up no other
    worktree and nobody waiting; a thread that can't be started means no
    size, never a refused ask. A size is kept by its worktree's folder
    with when git made it and its repository, in memory and in
    `state/worktree-sizes.json`, and forgotten (in the file too) when
    the worktree is removed or git lists its repository without it,
    never because a repository was left out of one answer; what a walk
    measured of a worktree forgotten or made again meanwhile is thrown
    away. An answer that lacked a size is
    followed, once and always, by the same list with the sizes measured
    since (none for one that couldn't be), sent
    to that connection by a task `Sizes` owns (it waits on a count of
    worktrees that stopped waiting, never on a time, and ends by itself): the app
    asks nothing for it (D27).
  - **Removing** (`worktrees::remove`) is git's own `worktree remove`
    and `branch -d`, run in the main checkout (or the bare repository),
    only for a path git lists now as a linked worktree of a repository
    the daemon found (git is asked at the path; every repository found
    only when it lists nothing there, its folder gone). It runs on a task of its own with no time limit, which nothing
    ends but git's own end: not the request's connection going, since a
    removal stopped halfway leaves a worktree half removed.
- **A terminal's ports, Built:** `yori_daemon::ports` finds the TCP
  ports each terminal's processes listen on and tells them to an Owner of
  the machine (protocol.md, A terminal's ports).
  - **Which processes** (`ports::processes`): the terminal's cgroup's
    `cgroup.procs`, else its program's process tree, walked from its pid
    down (`/proc/<pid>/task/<tid>/children` on Linux, each process's
    parent from libproc on macOS), else, while its program isn't known,
    the processes carrying its terminal token (`holder::sweep`); a lookup
    fails past 4096. A lookup by the tree walk costs under half a
    millisecond where reading every process of the user's costs from ten
    to over a hundred (gates/M8f.md, open row 8), so a terminal writing
    output keeps the machine idle.
  - **The lookup** (`ports::os`, one interface, one file for each system):
    on Linux the user's listening TCP sockets from netlink `sock_diag`
    (`ports::sock_diag` parses its answers) matched by inode to the
    processes' `/proc/<pid>/fd` links (`ports::inodes`); on macOS libproc's
    descriptors and socket facts (`ports::socket_info` parses them).
    `ports::listening` turns what was found into the ports told, and which
    processes to watch. Each lookup runs off the async threads, and is
    counted (`Lookups`); one that fails tells nothing and is said in the
    log, the same failure at most once a minute.
  - **When** (`ports::watch`, `ports::due`): a task for each running
    terminal, which the terminal ends with its program. It waits, with no
    timer, on its output (a lookup a quarter second after it), on the end
    of a process holding one of its ports (a pidfd in an epoll set on
    Linux, a kqueue on macOS: `ports::exits`) and on a lookup that is due,
    and looks at most once a quarter second: a quarter second after its
    program starts, at once when the daemon takes a running one over.
  - **Who is told** (`events`): the terminal's facts carry its ports;
    `events::personal` fills them into an Owner of the machine's listing
    alone, and `Change::Ports` goes only to an Owner's subscription whose
    client listed `"ports"`; another Owner's is sent the terminal's
    listing under that seq instead, so its numbering has no gap.
- **The chat relay, Built:** `yori_daemon::chat_relay`
  relays each session's chat (protocol.md, Chat in a session; never the
  network relay). It links `crates/chat` for the relay's
  side only (`ChatRelay`: the chat's public state, no key that opens a
  message) and holds the machine's relay key. `session_chat` decides
  what a post becomes (the first commit of an epoch ordered, the rest
  refused; a commit that adds a device with no role, or without its
  welcome, undone by going back to the relay's kept state) and when to
  ask for a removal; `held` says what is held for which device and how
  far each got; `changing` builds each change on a copy of the chat and
  swaps it in only once `store` wrote it to `state/chat-relay/` (through
  `disk`, the one file interface), before it is answered or passed on,
  writing a chat only when it changed and refusing `NotKept` when it
  couldn't; `retrying` tries a write again after that and tells
  `ChatAgain(Kept)`; `keeping` reads the chats back at start; `looking`
  says a chat's status, `Waits` among it (for missing relay keys too);
  `requests` and `watch` are the protocol's side, where the connection's
  grant and proved key decide; `upkeep` is what the daemon
  tells the relay (the trust store changed, a session ended, a new
  device key, a start, a handover that failed). Its work runs off the
  async threads (MLS checks and synced writes), one change at a time.
  Who has a role is read from the trust store under the relay's lock as
  each change is decided; while it can't be read nothing is changed. A
  session's watches are woken only by a change to that session's chat. The
  session history is never written from here.
- **Holders, Built:** PTYs live in holder processes separate
  from the daemon, one holder per daemon version: it owns every terminal
  started while that version was current. After an update the old holder
  keeps its terminals until they end (it drains) and new terminals go to
  the new version's holder, so a daemon restart or update doesn't end
  programs. Details below.

### Holders

```
yori daemon (build B)                    its own session (setsid)
 ├─ talks to ─> yori holder (build A)    own session; started by the old daemon,
 │                └─ PTY ─> programs      now draining: exits after its last terminal
 └─ starts ──> yori holder (build B)     own session; current: new terminals start here
                  └─ PTY ─> programs      (each program in its own session, as before)
```

- **A daemon version is a build**: the release version plus a 12-hex-digit
  hash of the `yori` binary (`yori_daemon::version`), because every local
  `just install` build is the same release version. `yori holders` and
  `yori restart` show it: `0.1.0 (build 3fa9c2e1b0d4)`. A daemon works its
  build out once, when it starts: replacing the binary on disk afterwards
  never changes the build it reports, or its holders'.
- **Each build keeps a private copy of its binary**,
  `builds/<build>/yori` (`yori_daemon::holder::builds`), the same way on
  every OS. A daemon hashes its own binary when it starts (on Linux through
  `/proc/self/exe`, the file it runs, even if `just install` has just
  renamed another over its path), and that hash is its build; unless that
  build's copy is already there and checks out, it copies the binary there
  from the same open file and hashes the copy, which goes in place only if
  it is that build (written atomically: a new temp file, fsync, rename; in
  0700 directories), so a binary changed while it was read is never put in
  place under the wrong build. A daemon starting again on the same build
  writes nothing, and pruning leaves the temp file of a daemon still
  copying. Holders always start from their build's copy, so after `just
  install` renames a new binary over `~/.local/bin/yori` an old holder keeps
  running from a file nobody replaces, and a daemon still starts holders of
  its own build. Before starting a holder the daemon checks the copy against
  the build: a missing or damaged copy is made again from the daemon's
  binary if that is still the same build, and otherwise starting the
  terminal fails and says why ("… run `yori restart` to move onto the new
  build"). A build's copy is removed once that build's holders have drained
  and no daemon of it runs. A copy is never signed again on macOS: it is
  byte for byte the binary the daemon runs, so it runs wherever that one
  does, and signing would change its hash so it no longer checks out as its
  build (untested on macOS). Windows (later) uses the same path.
- **The holder is `yori holder`**, a hidden subcommand of the same binary;
  its logic is `yori_daemon::holder`. The daemon starts it from its build's
  copy in its own session (so neither the daemon's exit nor a terminal's
  hangup reaches it), with stdin closed, stderr in `holders/<build>.log`
  and no terminal's token in its environment (see below), and waits for it
  to print `ready`: until it does, or ends (seen at once), for at most 60 s
  (`HOLDER_START_WAIT`; it was the hello's 5 s until M7, which
  a loaded machine paging in a debug build went past), a holder that
  never said it was ready being killed.
- **Each holder listens on `holders/<pid>.sock`** (0600, in a 0700
  directory), named by its pid so a draining holder and the next one of the
  same build never share a path, and first writes `holders/<pid>.major`
  beside it: the protocol major it speaks (1). It speaks the holder
  protocol's major 1 alone (protocol.md, Holder protocol): output out,
  input, sizes and kills in, and how much of
  each terminal's input it has written to the PTY (`Wrote`),
  by which the daemon keeps what waits for a program to 16 MiB, and for a holder's programs together to 64 MiB past 64 KiB each (sessions.md,
  Limits), and each terminal's foreground program (`Program`)
  and the folder that program is in (`Folder`), and with each
  start the folder the program started in (`Started`): the
  holder owns the PTYs, so it alone can ask each one which process group is
  in its foreground. Two threads per holder (`holder::program`, never a
  PTY's own: the prober, and its thread for reads that may wait on a file
  system, 200 ms each at most) read each terminal's at most once a second,
  only after output, by name only (sessions.md, Terminals); the daemon lists
  it and tells subscribers when it changes. It keeps the last 1 MiB of each
  terminal's output, numbered by byte offset (while a daemon watches, a
  program can't run more than that ahead of it: no live output is ever
  lost), and exits once its last terminal has ended and the daemon has told
  it (`Forget`).
- **Starting**, the daemon first takes `daemon.lock` (one daemon per
  home: a second refuses to start), and checks the file it holds is
  still the one at that path, device and inode (a home removed, or
  removed and made again, while it waited has another, perhaps held by a
  daemon of its own: it refuses to start, saying the home was replaced
  while it waited); then binds its socket (connections
  wait in the backlog), removing a socket file left there only if
  connecting to it fails (one that answers is another daemon's: it
  refuses to start, saying another daemon answers there), then connects to every socket in `holders/`, in
  the major its `.major` file says, else its terminals' records, else in
  legacy (a holder of 0.1.1 or older, spoken to in `yori_proto::legacy` at
  its revision): a socket nobody listens on is a dead holder's and is
  removed, with its `.major` file unless a newer holder of that pid wrote
  it, and a `.major` file with no socket beside it is removed; a holder of another generation or of a
  major this daemon doesn't speak, one busy with another daemon, or one
  that hangs up or says something unreadable is reported (`yori holders`)
  and left running, never signalled, and the daemon carries on with the
  rest.
  It adopts each terminal of the others and restores its screen:
  *exactly*, from the screen a handing-over daemon saved
  (`state/restart.state`) replayed with everything the holder received
  after that screen's output position; or *approximately*, after a crash,
  from all the output the holder kept, and the screen is marked approximate
  (`ScreenApproximate`, with the reason in `Status`). Right after restoring
  an approximate screen the daemon *nudges* the terminal: it resizes it one
  row smaller and, 100 ms later, back to its size (its driver's, if one
  came meanwhile), so a full-screen program redraws itself and the screen
  is usually exact again. A terminal one
  row high isn't nudged. The holder does both resizes itself (`Nudge`),
  so a daemon that crashes or hands over
  meanwhile can't leave the terminal one row smaller; a holder of legacy's
  revision 1 is sent the two resizes. The mark stays: the daemon can't know the redraw
  made the screen exact. Saved screens are
  matched by the holder's instance id and the terminal id. A program that
  ended while no daemon was running is reported as ended, with its exit
  code; a saved screen whose holder is gone is a **lost** terminal, and
  one whose holder listens but isn't answering is kept, its terminal
  **unreachable** until the holder answers (see below). If a
  saved screen can't be restored, the screen is rebuilt instead: a
  program is never ended for it. Only then does it say it's listening.
- **Handing over** (`yori restart`, which `just install` runs): the new
  build asks the running daemon (`Handover`, owner only, so only over the
  local socket, in major 1, naming what the new build speaks and reads);
  the running daemon decides by the successor check (protocol.md), saves every screen with its output position atomically,
  lets go of its holders, stops listening on the network (closing every
  connection from another machine and waiting, at most 500 ms, for the
  closes to go out, so no other machine is left to its idle timeout
  seeing it "isn't answering"; an exit does the same), removes its
  socket, answers, and exits once the asking connection closes, letting
  go of its lock last. `yori restart`
  then starts the new build's daemon (`yori daemon --after-handover`),
  which waits for that lock, adopts everything, and prints what happened ("restarted
  onto 0.1.0 (build …); 7 terminals kept; 1 old holder draining"), then
  each file the new daemon left as it is or set aside, in the lines
  `yori holders` says them.
  Attached `yori attach` clients see the connection end, wait for the new
  daemon and attach again by themselves. A daemon older than 0.1.1 isn't
  asked: it is left running, and `yori restart` says to stop it
  (protocol.md, A daemon older than 0.1.1).
- **Restarting in place**: a
  daemon its service manager started (`yori daemon --service`: the user
  unit and the launch agent `yori connect` writes say so; nothing else
  does, so `just install` on your own machine hands over as above)
  replaces itself with the new build in its own process, so the manager
  keeps tracking the same pid and the daemon stays in whatever unit or
  scope it was in. `yori restart` asks every daemon whose `Welcome` lists
  `in-place` with `HandoverInPlace` (its successor's build); the daemon
  decides. One not started by its manager hands over exactly as above and
  answers `HandoverOk`. One that was:
  1. claims the handover (a second request meanwhile is refused and
     changes nothing), then makes the successor's private copy,
     `builds/<build>/yori`, from **the binary it was started from**
     (`Launch::Process`'s `exe`: the unit's `~/.local/bin/yori`; never a
     path a client names), hashed before it is put in place, and refuses,
     changing nothing, unless it is the build asked for (`… (the binary
     this daemon starts from) is build …: install that build there
     first`); from then on pruning spares it. Every copy's temp file has a
     name of its own (`.yori.<pid>.<n>.tmp`), so two copies at once never
     write the same file;
  2. hands over as above (the successor checked, every screen saved with
     its position in `restart.state`, its events and sessions sealed, its
     holders let go, the network stopped and every other machine told),
     but keeps its socket file and
     its lock, stops accepting (those who connect wait in the socket's
     backlog), and answers `HandingOverInPlace`. A client whose connection
     was accepted just before that (it connected before the answer) is a
     client of this image: its connection ends at the exec, as any
     connection ends at a handover, and it connects again;
  3. once the asking connection closes, or `in_place_wait` (5 s) after the
     answer if it doesn't, opens the copy and hashes it again, marks every
     descriptor close-on-exec but two, the lock's and the listening
     socket's, and runs it as `yori daemon --service --in-place
     lock=<fd>,socket=<fd>,core=<limit> --installed <exe>` with its
     environment unchanged (`platform::reexec`); the next image needs the
     lock, the socket and the core limit, and passes over any key it
     doesn't know, so a later release can restart in place onto it. On Linux it executes that
     open file itself (`execveat` with `AT_EMPTY_PATH`), so the bytes run
     are the bytes hashed; where `execveat` is missing or refused (`ENOSYS`,
     `EPERM`), and on macOS, it executes the path right after hashing it
     (again) (only this user can write the 0700 `builds/` meanwhile). It is
     the system call itself, not the standard library's `Command::exec`,
     which resets the signal mask and `SIGPIPE` before it tries. Nothing
     else crosses: the device key is only ever in memory, which the exec
     replaces, and its file, the holders', clients' and the network's
     sockets close. What crosses goes in the arguments, never the
     environment, which holders and their programs inherit. The core limit
     is the one the first image had before it made itself dump no core, so
     holders still give it back to programs; `--installed` keeps the
     binary the first image was started from. Holders are started with
     every descriptor past the standard three close-on-exec, so one started
     in the moment before the exec can't inherit the lock or the socket;
  4. the new image, first thing (before its async runtime opens anything),
     puts away every descriptor past the standard three but those two,
     saying so for any it finds (a leak): on Linux it closes it; on macOS,
     whose system libraries keep (and guard) descriptors of their own, it
     marks it close-on-exec. It checks the two are this home's lock and
     socket, and starts as `--after-handover` does: it works out its build
     (the copy checks out: nothing is written), adopts every holder and
     restores each saved screen exactly, then takes the connections that
     waited. It logs `restarted in place as pid …: across the exec it kept
     only descriptor 3 (…/daemon.lock) and descriptor 4 (the socket
     …/daemon.sock)`. The UDP port is bound again. It is still the parent
     of every process the images before it started and nobody has waited
     for yet (holders, a running `yori update`, a release check killed on
     the way out, a git command still finishing), whose handles went with
     them. So, first thing, before it starts a process of its own, it
     lists its children (`platform::inherited_children`: `/proc` on
     Linux, libproc on macOS), each of them an earlier image's, logs
     `waiting for each process the images before started as it exits:
     pids …`, and waits for exactly those pids: each is looked at once
     and again on every `SIGCHLD`, without blocking (`waitpid` on that
     pid alone, never on whichever child exits). None is left a zombie,
     and a process this image starts itself is still waited for only by
     what started it (a pid can't be reused while it is an unwaited
     child, and is never waited for again once it was). A holder's end
     still reaches the daemon as always, by its connection closing. An
     updater that outlived a restart is reaped as it ends, so
     `LastUpdate` says at once that it failed if it ended without saying
     how it went (a zombie would still look alive), and the next update
     isn't refused meanwhile.

  `yori restart` waits on the same socket and checks the pid and build:
  "restarted onto 0.1.0 (build …) in place (pid 812); 1 terminal kept; 1
  old holder draining". Every client gives up on a daemon that doesn't
  answer its hello within 5 minutes, far longer than any start (a debug
  build on a busy machine copies and hashes a 100 MB binary first), as a
  backstop: no daemon stays sealed past `in_place_wait` anyway. **If the
  exec fails** (the old image is still there), the daemon carries on as the
  build it was, as after a handover that failed once its state was
  written: its events go on in a new epoch (subscribers are sent `Missed`
  and a snapshot), its sessions are written again, `restart.state` keeps
  only unreachable terminals' screens (else it goes), it reaches every
  holder it let go of again (`Daemon::reach`: their terminals carry on
  from the output each had applied, exactly; until each is reached,
  ending one is refused and keys typed are held, as while any holder's
  connection is mended),
  listens on the network again
  and takes the connections that waited; `yori restart` says it couldn't
  and exits 1. The asker of that handover hanging up later changes
  nothing: a connection that asked for a handover in place ends the daemon
  only while that handover (its round) is still the one in progress.
  **A service daemon whose home is taken** (its manager started it, at
  login or after a failure, while another daemon of the home runs) logs
  `a daemon is already running for this home (…), so this one, started by
  its service manager, isn't needed: exiting` and exits 0, so systemd
  (`Restart=on-failure`) and launchd (`KeepAlive` on failure) don't start
  it again and again; without `--service` it is still an error. If the new image fails after the exec, the process exits,
  and its manager starts the daemon again (`Restart=on-failure`,
  `KeepAlive`), which adopts the holders from the saved screens. Holders
  are as after any handover: the old build's drains, new terminals go to
  the new build's, started from its copy, and a copy goes once its build
  has no holder and no daemon (the daemon now runs from its own build's
  copy). On macOS the same, untested.
- **Stopping** (`yori stop`; command-line.md, "The command line: stopping
  the daemon"): the daemon of any release is stopped by what its home
  holds, never by a message. `yori stop` finds the process holding
  `daemon.lock` that the kernel says listens on `daemon.sock` (the
  listening socket's peer credentials) and that has taken a connection
  there (a half-closed one, never said hello on, which a daemon closes
  once it has accepted it; a daemon accepts only once it serves). A
  daemon sets SIGINT back to its default action (whatever started it may
  have ignored it) and blocks it in every thread from its start, and
  takes it only where it acts on it, so the signal never takes its
  default action:
  before the daemon holds its home it stops at once; while it starts, its
  start is dropped and its socket removed; once it serves, it stops
  cleanly. One thread takes each SIGINT with `sigwait`, on every
  platform. A SIGINT that comes as the daemon restarts in place stops the
  next image: the thread is parked before the exec, one it took that the
  daemon hadn't acted on is handed over in what the exec carries
  (`--in-place …,sigint=taken`, which a release that doesn't know it
  passes over), and one that comes meanwhile stays pending across the
  exec, which runs on the thread that started watching (it is checked).
  macOS keeps a pending signal across an exec only on the thread that
  execs; that path is untested there until a Mac run confirms it. A child
  would inherit the mask, so every program the daemon's crate or `yori`'s
  starts (a holder, the programs in its terminals, git and its hooks, an
  update) begins with no signal blocked (below, Platform policy). A
  daemon of 0.1.1 and older listened for it only as it began to serve, so
  one signalled just as it took its first connections, or as it restarted
  in place, could be ended by the signal itself, its socket left behind.
  A listener that goes away as it is connected to, or before it takes the
  connection, is nothing listening: a daemon stopping. A listener the
  lock doesn't name, a listener with nothing holding the lock, or one of
  another user is refused, nothing signalled. A daemon binds its socket
  only after writing its pid into the lock, and one handing over removes its socket
  before the next binds, so the lock and the listener disagree only when
  one daemon replaced another between a look's reading of the lock and
  its connecting: a disagreement is looked at once more before it is
  refused. It reads how the daemon was started (for the advisory line),
  then holds on to the process (a pidfd, from the connection itself with
  `SO_PEERPIDFD` on Linux 6.5 and later, else by pid; on macOS a kqueue
  watch for its exit and its start time, compared again just before the
  signal) and checks once more that it is the daemon serving, with a wait
  of its own, so nothing slow sits between that last proof and the
  signal. It sends one SIGINT, and waits for
  the process to exit and the lock to be free: the daemon removes its
  socket, stops listening on the network (telling every other machine, as
  an exit does), and lets go of its lock last, exiting 0. Nothing is
  saved: its holders keep their terminals running, and the next daemon
  adopts them from `terminals.state`, their screens rebuilt from what each
  holder kept and marked approximate, as after a crash. A unit or agent
  `yori connect` wrote doesn't start a daemon that exited 0 again; an
  open app starts one about 2 s after the lock is free.
- **A holder serves one daemon at a time**: anyone else who says hello is
  answered `Busy`, so a stray connection can't take it from its daemon.
- **A terminal ends with its program, and so does everything it started**
  (`yori_daemon::holder::sweep`).
  Each terminal's environment carries `YORI_TERMINAL_TOKEN`, 128 random
  bits the daemon picks, which its descendants inherit, and its program
  leads a session of its own (its pid is the session id). Once the
  program has exited, its holder finds every process of the same user
  whose environment carries exactly that token (Linux:
  `/proc/<pid>/environ`; macOS: `sysctl` `KERN_PROCARGS2`, where the
  environment follows the arguments) or which is alive in that session
  (`getsid`; never once a new session leads that number: a live leader
  whose start time isn't the program's means the pid was reused) and
  hangs them up, then terminates them, then kills them,
  with 0.5 s between the steps (sooner once they are gone), looking again
  before each step since they may fork (a look that finds nothing is
  believed only once two more over 100 ms agree: a process mid-exec reads
  for a moment as if it had no environment), and killing again up to 20 times,
  100 ms apart, while any are left (about 3 s in all at most); meanwhile
  their output is still read. Only then does it read the last output and report the exit. When
  a holder dies, the daemon does the same for its terminals, with the
  tokens and sessions it keeps in `state/terminals.state` (so it can
  after a restart too). Only processes of the same uid with an exact
  token match or in the program's session are ever signalled, never the
  daemon, a holder, the sweeper's parent or pid 1
  (a holder spares the daemons its socket's peer credentials name,
  `SO_PEERCRED` or `LOCAL_PEEREPID`, never a pid a hello claims (D3): the
  newest 16, dropping any that exited);
  on Linux each is checked and signalled through a pidfd, so a reused pid
  is never hit. The scan is bounded (131072 processes, 1 MiB of each
  environment), skips anything it can't read, and runs off the async
  threads. Daemons started by `yori restart` and holders are started
  without a token, so ending the terminal `just install` ran in ends
  neither. The accepted escape, without a cgroup only: a process that
  both leaves the session and clears its environment survives; there is
  no opt-out. Windows (later):
  a job object per terminal. A terminal with a cgroup of its own (below)
  is ended by its cgroup first and by its token after, for whatever left it.
- **Every terminal is capped** (`yori_daemon::platform::limits`). With a
  systemd user manager that delegates cgroups (Linux, `XDG_RUNTIME_DIR`
  set): the daemon starts each holder with `systemd-run --user --scope
  --slice=yori.slice -p Delegate=yes -p TasksMax=infinity` (the scope itself
  is uncapped, so terminals never share a cap; `yori-holder-<random>.scope`;
  systemd-run execs the holder in place, so its pid is the holder's), and
  `yori` starts the daemon in a scope of its own
  (`yori-daemon-<random>.scope`) in the same slice. The holder moves itself
  into `<scope>/holder`, enables the pids controller for the scope's
  children, and gives each terminal a new `<scope>/terminal-<id>-<random>`
  (never one that exists: a terminal id can be used again) with `pids.max`
  4096 (`PROCESS_CAP`; threads count too). Programs start through the
  holder's own fork and exec (`holder::spawn`; the PTY is portable-pty's):
  between the two the child writes `0` to its cgroup's `cgroup.procs`, so it
  is in the cgroup before it can start anything, and all it starts is capped
  with it. An inotify watch on each `pids.events` notices a fork refused
  at the cap: the holder logs it once and tells the daemon (`Limits`). Ending a terminal: once the program has
  exited, its cgroup is hung up (with SIGCONT) and terminated, 0.5 s
  apart, then killed with `cgroup.kill` (atomic: a process that keeps
  forking can't outrun it), the holder waiting up to 5 s for `populated
  0`; then the token sweep runs as a second pass; then the cgroup is
  removed and the exit reported. The cgroups belong to the holder, so
  they outlive any daemon restart. The holder tells the daemon each
  program's cgroup and start time (`Started`), which it keeps
  in `state/terminals.state`: if the holder dies, the daemon writes `1` to
  each of its terminals' `cgroup.kill` (only for a path that is a Yori
  terminal's cgroup, `…/yori-holder-….scope/terminal-…`), waits up to 5 s
  for it to empty and removes it, then sweeps by token and session; never
  the whole scope, where a daemon may live in `outside/`. The daemon, when it starts, gives the
  slice `MemoryMax=80%` of RAM (`systemctl --user set-property --runtime`)
  unless the slice's unit file or a drop-in (`DropInPaths`, where every
  `set-property` lands) already sets its `MemoryMax`, to any value,
  `infinity` included (the user's setting wins); what `Status` reports is read from the slice's
  own cgroup (its `memory.max`, with the memory controller enabled for
  it), never from what systemd was asked. If it finds itself in a terminal's cgroup
  (started from a terminal with no scope of its own) moves to its holder
  scope's `outside/`, so ending that terminal never ends it. There is no
  per-terminal memory cap. `YORI_SLICE` names another of Yori's own
  slices (it must start with `yori`: the memory guard is never put on
  anyone else's; the scenario harness gives each machine its own).
  **Otherwise** (macOS, a container, no user manager, or `systemd-run`
  failing for that holder; the next holder tries a scope again): holders start
  directly and each program gets `RLIMIT_NPROC` set before exec, to 4096
  or the limit it had if lower (none when the user already runs within
  an eighth of it, which would block them: counted from `/proc`, or `ps`
  on macOS); that counts all of the user's processes,
  and there is no memory guard. `Status` and `yori holders`
  say which applies and why.
- **A holder connection that ends** without the daemon having let go, or
  a holder found on start that doesn't answer: the daemon keeps trying it
  (`Daemon::reach`, one task per holder socket), at once if the
  connection had lasted 30 s, else after 100 ms doubling to 5 s (the wait
  carries over a connection that breaks again soon, so a holder that
  keeps hanging up isn't reconnected to in a tight loop), logging when
  this starts and ends. Meanwhile its terminals stay listed as
  **unreachable**, with their screens; the screens of unreachable
  terminals are kept in `state/restart.state`, so even a daemon crash
  doesn't drop them. When it answers, they carry on from the output they
  had applied, exactly; only when its socket no longer accepts did the
  holder die, and its terminals are **lost** (`Lost` to members; listed
  in `yori holders`). The next terminal starts a fresh holder. From the
  moment a connection is cut (it broke, or the daemon let go of it for a
  restart in place that then failed) until its holder is reached again,
  input to its terminals is held on that connection's `Link`, decided
  under its lock (`Link::input`; at most 64 KiB a terminal,
  `MAX_HELD_INPUT`, past which the latch closes), never sent to a writer
  that is gone. Reaching it again, `Terminal::carry_on` watches each
  terminal on the new link and sends through it first the size its
  screen took meanwhile (`State::size_owed`), then what was held, under
  the terminal's lock, so nothing lands between or is reordered;
  a terminal that turns unreachable, or ends, drops what was held and
  tells whoever typed it. An agent's
  typing is refused meanwhile, never held (`Link::input_while_connected`).
- The screen is saved as libghostty-vt's full snapshot (D17;
  `Terminal::saved`), scrollback included, with the snapshot format version
  and the Ghostty commit that wrote it (the format has no compatibility
  promise across Ghostty builds). One that can't be decoded falls back to
  the rebuild from the holder's output, marked approximate. Saving and
  restoring run off the async threads.
- **Sessions** group terminals and hold the member list and roles
  (Built): `yori_daemon::session` keeps every session (its
  opaque id, its name, its terminals in start order, its members) under
  one lock, taken before any terminal's own and never after it;
  `terminal::Terminal` is one program in a PTY, with an opaque id of its
  own, its screen and who watches or drives it, and belongs to one session
  for its life. Ids are the identity and never change; names are set once
  (a session's from its folder, a terminal's its number or the name it
  started with) and never change either. A terminal is found by its
  address (`session/terminal`, by name or number, or `#<id>`), only among
  the sessions the asking connection's grant lets it see. A connection
  attaches each terminal on a channel of its own (protocol version 4: up
  to 256 at once). **Control is per terminal** (Built):
  members belong to the session (from `Join` or attaching until `Leave`
  or hanging up, either of which closes all their channels there), and
  each terminal keeps its own watchers (those with it attached) and its
  own driver, whose size it follows. A member's watch and drive state
  across the session is read from what its terminals tell the event log
  (`events::member_info`, below), so the member list and the terminals
  never disagree; each terminal is told the session's members whenever
  they change, for its `Presence`.
- **Events** (Built; `yori_daemon::events`):
  every change to the listing (a session, a member, a terminal's fields)
  is an event with a sequence number. Sessions and terminals tell the
  event log what they are now (a session's shape, a terminal's listing
  and who watches and drives it) under their own lock, and the log, whose
  lock is taken after every other, keeps the listing a snapshot shows and
  turns each difference into one change with the next `seq`; so a
  snapshot and the events after it always agree, and members' watching
  and driving are read in one place (`events::member_info`, from each
  terminal's own watchers and driver). Every control change (taking,
  handing over or back, detaching, leaving, a role refresh that stops a
  driver) is told under that terminal's lock, so it is an event too.
  Locks are taken in one order: the sessions', then a terminal's, then
  the log's; nothing takes one to the left while holding one to the
  right. Titles and folders reach the log at most once per
  terminal per 100 ms (a timer per terminal sends the latest). The log
  keeps the last 1024 events for a client resuming after a `seq`, and
  queues at most 1024 for each subscriber, whose own task sends them on
  channel 0; one whose queue overflows has it dropped and is sent
  `Missed` and a fresh snapshot. A terminal channel on a subscribed
  connection holds `Exited` until that connection's event sender has sent
  as far as the seq its ended listing took (`events::listed_first`). A
  daemon handing over seals its log as it takes the seq (nothing after it
  is numbered, kept or sent, and a terminal ended meanwhile holds its
  `Exited` until the seal ends; if the handover fails, every change since
  takes its seq and every subscriber is sent `Missed` and a snapshot, in
  a new epoch if the state may have been written) and saves its epoch
  and `seq` in `state/restart.state`; the next carries on in that epoch from
  one past it (resuming from before it is refused); a daemon started any
  other way (after a crash) picks a random epoch. A session's structure is
  part of its listing, and the machine's pins go to Owners of the machine
  (below); the queue and the kept events are bounded by
  what they weigh too (4 MiB a subscriber, 8 MiB kept), since a structure
  can be 64 KiB. Agents' status joins the events with its milestone.
- **Concurrency**: tokio for I/O; one OS thread per PTY reader; std
  `Mutex` for short critical sections, never held across `.await`.

## Shared structure

Built (D23, which supersedes D9's CRDT;
`yori_daemon::structure`, `yori_proto::structure`). Three places, each with
one owner, and no sync between apps at all:

1. **A shared session's structure**, kept by **its machine's daemon**: its
   tabs in order, each tab's split tree (direction, ratio) and which
   terminal each pane shows. Every device of yours and every member sees
   the same tabs and splits. Names aren't in it (a tab's title is its
   focused pane's). A **solo** session (nobody but its machine's owners
   has a role in it, as the daemon says) has none: its tabs and splits are
   each device's own, in `layout.json`.
2. **A machine's pins and groups**, kept by **that machine's daemon**, for
   its Owners only: every Owner of a machine is you (pairing makes another
   of your devices one), so pins follow you and are never sent to a member.
3. **This device's own** (the window, the sidebar, which groups the strip
   shows and in what order, the selected tab and focused pane, zoom,
   scroll, the star, viewer and changes tabs, and each solo session's tabs
   and splits) stays in the app's `layout.json` and never reaches a daemon.

**In the app**: the window's tabs are rebuilt from each
session's structure after every change (`model::workspace::tabs`), with
the app's own edits not yet answered drawn over it (`model::structure`),
sent one at a time per session, each once its terminals have started; a
refused one is dropped, which undoes it. Each machine's last session list
(structures included) and pins are kept for launch in
`YORI_APP_HOME/machines/` (`model::cache`: 1 MiB a machine, 64 machines,
the least recently written dropped first), shown dimmed and read-only
until that machine answers (a solo session's tabs, this device's own,
are never read-only). A part 1 `layout.json` (format 1) moves its
tabs into their sessions once and is written again as format 2.

**The daemon orders edits.** A client sends an edit as an intent naming
ids, never positions (`Arrange`, `EditPins`; protocol.md, Structure), with
the ids of what it makes chosen at random by itself, so the app draws its
edit at once and knows it again in the daemon's change. The daemon applies
edits one at a time under the sessions' lock, under the grant (Owners and
Editors change a session's structure, a Viewer is refused saying so; only
an Owner of the machine changes its pins), and each change is an event like
any other, so a snapshot plus its events equals a fresh snapshot. Two
edits that both make sense are both kept (two splits of one pane at once:
one after the other); one that no longer makes sense is refused with what
happened (`that pane was closed on desktop`), from the last 256 ids each
document lost, and changes nothing. Every result is checked against the
bounds before it is kept: 64 tabs, 16 panes in a tab, splits 8 deep and
64 KiB a session; 256 pins, 64 groups and 256 KiB a machine. A tab travels
flat (its parts in preorder), so neither side ever recurses on what the
other sent.

**What it may name.** A session's structure names only that session's
terminals, each in at most one pane; a pane whose terminal is removed (or
lost) leaves its tab (a tab left empty goes too), and a session's structure
goes when the session ends. A pane of a kept terminal that hasn't come back
yet (its holder isn't answering) stays, and shows once it is back.

**Kept** in `state/structure.state` (Persistence, below), written a moment
after each change. While a planned restart hands over, the old daemon
writes it last and the next reads it; after a crash, the next daemon reads
the last one written. Each session takes its tabs back as its terminals
come back, and once every holder has been tried, panes of terminals that
didn't come back leave their tabs.

Per-person view state (focus, zoom, scroll) never enters the document.

## Persistence

All under `YORI_HOME` (default `~/.yori`, mode 0700):

| Path | What |
|---|---|
| `daemon.sock` | Local socket (0600), bound by the daemon only after it holds `daemon.lock` and has written its pid there, and removed as it hands over or stops. Clients connect to it; `yori stop` asks the kernel which process listens on it (its peer credentials) and checks that it is the one holding the lock. A daemon killed outright leaves it, stale: nothing listens, and the next daemon binds it again; one that answers is never removed (the daemon finding it refuses to start). |
| `daemon.lock` | Held (an exclusive `flock`) by the running daemon for its whole life; holds its pid, alone on its line: readers of every release (clients, `yori stop`, the scenario harness, `yori connect`'s remote steps) read its whole text as that pid, so nothing else is ever written there. A second daemon for the home refuses to start; a daemon started by `yori restart` waits for it. A daemon restarting in place keeps it across the exec (its descriptor is one of the two that cross). Whether it is held is asked with a shared `flock`, which is refused while a daemon holds it and let go of at once; `yori stop` opens it read-only and never makes it. |
| `daemon.started` | Built. How the daemon holding `daemon.lock` was started, written by it (atomically, 0600) once it holds the home, before it serves (it accepts no connection until then): its pid on the first line, then `unit <name>` (by a unit of the user's own systemd manager, read from its cgroup), `agent <label>` (by its launch agent, as launchd's label for it says, when launchd is its parent), `manager` (by its service manager, `--service`, as a unit or agent it can't name: a system unit too) or `none`. `yori stop` believes it only for the pid it names (an older daemon writes none, and leaves one an earlier daemon wrote), to say how to start the daemon again under its manager. |
| `daemon.log` | Daemon log when started in the background. |
| `holders/` (0700) | `<pid>.sock`: each running holder's private socket (0600), removed when it exits. `<build>.log`: the holders of a build's stderr. |
| `mic/` (0700) | Built (Linux, M10i). Isolated `yori mic` helper process (`yori mic --home <YORI_HOME>`): `control.sock` (0600) for daemon IPC, and per-terminal `<terminal-id>.sock` (PulseAudio native protocol with `SO_PEERCRED` + `YORI_TERMINAL_TOKEN` check) + `<terminal-id>.asoundrc` (asymmetric ALSA capture override). Runs in its own session separate from `yori-daemon` and `yori holder` so active recordings survive `yori restart` handovers and decoder/parser faults never affect terminals or the daemon. |
| `bin/` (0700) | Built (`yori_daemon::programs_folder`). `yori`, a link to the binary the daemon was installed as, corrected each time a daemon starts; the folder is first on `PATH` in everything the daemon starts. A file there that isn't a link is left alone. |
| `browser-tools/` (0700) | Built (`yori-browser-tools`, T10h.2). `<tools_id>/` unpacked pinned Node.js + `chrome-devtools-mcp` runtime verified against its signed `MANIFEST`, `<tools_id>.lock` shared use locks, and `work.lock` exclusive install lock. |
| `state/setup.state` | Built (`yori_daemon::setup`, T10h.3). Protocol Buffers record (`yori.files.m1.SetupFile`, 0600) of what setup steps the machine's owner agreed to, declined, or undid, and which parts Yori wrote. |
| `builds/` (0700) | Built. `<build>/yori` (in a 0700 directory): each build's private copy of its binary, which its holders start from, written atomically when a daemon of that build starts and finds none that checks out, and checked against the build before each holder starts; removed once the build's holders have drained and no daemon of it runs. |
| `state/terminals.state` | Built. Each running terminal's record: its holder's socket and instance, its id there, its address, its token, its program's Unix session (id and start time; state format 3, format 2 records are migrated with none), and where it belongs: its Yori session's id, and its own id, number and name (state format 5; format 4 records, which held their whole session, are migrated with their sessions moved to `sessions.state` and each terminal given an id; format 3 records, have none, and each such terminal comes back in a session of its own named after it); and the highest of its agent's turns each person has seen (by `Seer`: this machine's owners, or a member's key), with the turns it had counted when that was written (state format 12: written as someone sees a turn, at most once a turn; a planned restart and a crash keep them, and after a crash, which keeps no status records, the agent's turns count on from there; a person no longer trusted is forgotten; formats 5 to 11 are migrated with nothing seen); and the agent's conversation its program runs, if it was started with one (state format 14: so a planned restart keeps it; formats 12 and 13 are migrated with none); and the protocol major its holder speaks (from file major 16; every record legacy wrote is of a holder of legacy, numbered 0); and who started it, whose authority a call from inside it has: this machine, a key, or nobody the daemon can know (a record made again from its holder's word with no entry in `sessions.state` carrying its token's hash, whose calls are refused) (added in 0.1.2; a record without one takes its starter from `sessions.state` as it is adopted). Beside the records, the tokens of terminals whose programs ended (or whose start was given up once its program may have run), each with its terminal's id and starter, the newest 4,096, oldest first (added in 0.1.2), so a process an ended terminal left acts as its starter after a restart or a hand-over too; and the fingerprint of the token key the daemon that wrote it signed with (a SHA-256 hash of `terminal-tokens.key`, never the key; added in 0.1.2), so the next daemon says in its log if the key changed meanwhile. Written atomically as terminals start and end: a start's record, with its token and starter, before its holder is asked to start its program (a start whose record can't be written then is refused), and again once it is listed (a start is answered only once that is written), so a daemon can end what a terminal started if its holder dies, and puts every terminal back in its session, even after a restart or a crash. A daemon that handed over writes it no more, a start it finishes after the handover included: from then on the records are the next daemon's to write. A terminal its holder has that no record names (started by an earlier build, which wrote the record only once it was listed, or this file lost) is found in `sessions.state` by the address its holder was given, and comes back as itself; a holder of major 1 says each terminal's token (for a holder of legacy, which doesn't, the token its running program's environment shows is read), so such a one has its record made again, and a record carrying another token than its holder's takes the holder's (docs/sessions.md, Across restarts). Its number first (a big-endian `u32`), then its body: see the state files' numbers below. At most 64 MiB read. One that can't be read is moved aside to `terminals.state.corrupt-<seconds>` (never written over, since it may hold running terminals' tokens), reported in the log, and the daemon carries on without it. |
| `state/restart.state` | Built. The screens a handing-over daemon saved (each terminal's snapshot, with its snapshot format and Ghostty commit, the output offset it reflects, its command and its holder's socket), read by the next daemon and removed once every one is taken over; until then it holds the screens of the unreachable terminals. From state format 6 it also carries the handing-over daemon's event epoch and `seq`, which the next daemon carries on from; once a daemon has taken the file over it writes none, so one starting after a crash starts a new epoch. From state format 10 each screen also carries its program's status records and turns (agents.md), which the next daemon carries on with that screen; from format 11 the own record's `title`, `msg` and `progress`, when its state began (so how long it has held carries on) and which program wrote it, with when that process started (so its records go once it has, after the restart too). Format 12 is the same file: each person's seen turn is kept in `terminals.state` instead, which a planned restart reads as a crash does. From format 13 each screen's records also carry the turn its terminal was last asked at by a `yori send`, `yori keys` or a helper's task, and whether its state has moved since. From 0.1.7 it also carries the forwards the daemon held (each machine's key, its port and the port here), which the next daemon listens for again, at the same port here unless it is taken by then. Its number first (a big-endian `u32`; of legacy's, formats 2 to 5 are the same file, with no events, formats 6 to 9 have no status records, format 10 records have no words, no time their state began and no writer, formats 11 and 12 records no turn last asked at, format 1 files with redraws are migrated forward), then its body; at most 4 GiB read, each snapshot at most `yori_vt::MAX_SNAPSHOT`. Each snapshot stays the library's own bytes, beside its snapshot format: a change of the library an earlier release can't read is a new kind of image, marked with the feature it requires. Only the write that keeps the unreachable terminals' screens carries what the file read had that this release doesn't understand; a hand-over writes a new file, which describes the terminals running then, so it writes over a file left alone too. |
| `state/sessions.state` | Built: each session's id and name, in the order they were started, and its terminals (state format 9): every one listed and every kept one waiting to come back, each with its id, number, name, command and last known folder (each at most 4 KiB, cut and marked), keep flag, whether it is pending (written down before its start, never brought back as a shell), who started it (a device key, or this machine; format 9; or nobody the daemon can know, as its record says, from 0.1.2), the SHA-256 of the token its program carries (from 0.1.2: a daemon that lost a terminal's record takes this entry's starter only for the terminal whose token has this hash; an entry without one names nobody known then) and the name the starting connection was known by here then (format 11: the name its listing's `started_by` gives), the terminal it is a helper of and whether it outlives it (format 13: so the link holds across a restart and a crash, and a helper whose parent ended while no daemon ran ends when one starts), the agent's conversation its program runs (format 15: written before its start, so a start a planned restart overtakes is adopted knowing it; a start in progress stays in the file, pending, through every write until it is listed or refused), and for an exited one its exit code, exit order and size (its last screen is in `state/screens/`). What this release writes of it is never past 32 MiB, half what is read: the terminals that exited first are left out of it, then running ones not kept, never a kept one. What it keeps of a later release's file comes on top; a write that would pass the 64 MiB read fails, and its change is refused. A request whose change can't be written down is refused and changes nothing; a daemon that handed over writes it no more. A kept terminal no holder has when a daemon starts (a reboot, or its holder died) comes back from here as a fresh login shell; the exited ones are listed again. Its number first (of legacy's formats, 5 and 6, which had no terminals, 7, which had no pending flag, 8, which had no starter, 9 and 10, which had no starter's name, 11 and 12, which had no parent, and 13 and 14, which had no conversation, are migrated forward), then its body, written atomically (0600) on every change to any of it, changes that come while a write waits sharing it; at most 64 MiB read; one left alone (see the state files' numbers below) is never written over, and one that can't be read is moved aside (`sessions.state.corrupt-<seconds>`), its terminals then coming back in sessions named after them. Members and the event `seq` aren't kept (the `seq` is carried across a planned restart in `restart.state`). |
| `state/structure.state` | Built (`yori_daemon::structure`): every session's tabs and splits (those that have any, shown or kept unseen), by session id, in the order sessions started, and the machine's pins and groups. Its file major first (a big-endian `u32`, 2), then a Protocol Buffers body (`yori.files.m1.StructureFile`, kind `structure`, its schema in `yori-daemon`): each session's tabs by its id; each tab's layout as a list of parts keyed by id, each a pane or a split naming its two parts by id; and the pins as one list keyed by id, a folder in a group naming its group, so an edit that moves a pane or a pin moves nothing else with it. It is read and written through the keeping helpers, so a rewrite writes back, byte for byte, every field it doesn't know and every item it can't understand, in its place in its list. A tab or pinned item this release can't show (one holding a part or item it doesn't understand, such as a pin whose path isn't UTF-8, or past its bounds, checked tab by tab and item by item in order, as a later release's may be wider) is kept unseen and written back as it was, saying so in the log and counting it in the session's structure or the pins told to clients in major 1 (`kept_unseen`), and the ids, terminals and paths it holds stay taken: no edit gives them to anything else. A session whose own entry is a later release's is kept whole: its listing says why it is read-only, and every edit of it is refused in those words. Each write carries only what the file it last read or wrote held, and nothing of the entry of a session unshared or ended since, even one back before that write lands, so what is removed never comes back. Written atomically (0600) a moment after each change, changes that come while a write waits sharing it; at most 32 MiB read or written. One at 1, 0.1.1's postcard, is read once with frozen copies of 0.1.1's types, as Yori's own, then as a body of file major 2 (a tab that isn't one tree left out, saying so), and written at 2 before the daemon answers anyone. One at a newer file major, or whose body requires a feature this release lacks, is left alone and never written over: every edit is refused, saying why, and every session shows its terminals side by side, read-only (`read_only` in its structure). One that can't be read is moved aside (`structure.state.corrupt-<seconds>`), and sessions start again with no structure. A daemon that handed over writes it no more. |
| `state/worktrees.json` | Built (`yori_daemon::worktrees`). The git repositories the daemon's last search of the user's home found: `at` (when the search ended, in milliseconds since 1970), `cut` (it stopped at one of its bounds) and `repositories` (the folders holding `.git`, by path), in JSON, written atomically (0600) when a search ends and when a repository found gone is dropped. A cache: read when the daemon starts, so its first answer needs no search; one that is missing or can't be read is searched for again, and never moved aside. |
| `state/worktree-sizes.json` | Built (`yori_daemon::worktrees::sizes`). The size on disk of each linked worktree the daemon has measured, by its folder: `made_at` (when git made that worktree, which with its folder says which worktree it is), `repository`, `bytes` (null: it couldn't be measured) and `at` (when it was measured or given up on, in milliseconds since 1970), in JSON, written atomically (0600) after each measurement and whenever one is forgotten (its worktree removed, or no longer in its repository's list). A cache: read when the daemon starts, so its first answer has the sizes at once (each is measured again behind an answer once it is 5 minutes old); one that is missing or can't be read is measured again, and never moved aside. |
| `state/screens/` (0700) | Built. `<id>.screen`: each exited terminal's last screen (a redraw, at most 1 MiB; its number first, then its body, 0600), written atomically once when it exits and removed with it; one of legacy's (its number 15 or lower, the redraw alone after it) is written again in the file major as a daemon starts, and one left alone (see the state files' numbers below) isn't shown. A daemon starting removes those no exited terminal names (none when it couldn't read `sessions.state`: a later release's or a damaged one moved aside), and the temp files (`.<name>.<pid>.tmp`) of writes whose process is gone, here and in `state/`. |
| `device.key` | Built. This home's Ed25519 private key, PKCS#8 in PEM (0600), at most 16 KiB read: one key per Yori home, the machine's identity, used by its daemon and by every client of the home. Made by the daemon on its first start (written atomically, never over a file that is there). One that exists but can't be read is left as it is, and networking stays off (said in the log and `yori net`) until `yori key --new` replaces it; one deleted while `trust.json` remains is made again, and the daemon says every machine that trusted the old one must pair again. |
| `trust.json` | Built (`yori_net::trust`). Who may connect here and whom this home dials, every entry by public key, in JSON with `"format": 1` first and `"required"` after it, the features a reader must know to read it (none yet): `devices` (Owners of this machine: key, name, how it was added, `pair` or `ssh`, when, last seen), `members` (roles in sessions: key, name, and per session its role, the invite it came from and when), `machines` (machines this home dials: key, name, addresses, what each gives it, what it said when it refused this home, its SSH address, `let_in`: the letters of who let this home in there, each the device, the sessions it covers (`Every` or one session's id) and whether it is that machine's own device key, decided from the record's key; kept with the pairing or the join's `MachineAdd`, a newer one replacing the older for its sessions, at most 64, the oldest session's going first, never the one for every session, and `last_seen`: when a client of this home last reached it, in seconds since 1970 by this daemon's clock as it was told, `MachineReached` with no refusal, written at most once every 30 s per machine and never for a refusal; each of those three optional, left out when there is nothing to say, so the format stays 1: a store written before one reads as having none, and a build from before one still reads the store, dropping the field when it next writes it, which `trust-aside.json` keeps and gives back) and `invites` (live invites: id, session, role, expiry, uses left, failed joins, the code's tag, and its salted verifier with its salt, never the code, but as sensitive since it makes proofs; taken away when they expire, are used up or revoked, and with their session). At most 1024 devices and members and 256 invites, and 4 MiB read (a store that would encode to more is never written). Only the daemon writes it, atomically (0600), every change written down before it is made in memory; it reads it at start only, so editing it by hand while the daemon runs isn't supported: a daemon that finds it changed under it when it next writes it says so in its log, and writes it over. A newer format, or one requiring a feature this release lacks, is left alone, never written, and nobody is let in over the network until a release that reads it runs (fail closed, said in the log and `yori net`, and in the daemon's status as a file left alone of kind `trust`, why as a value: the newer format, or the features it lacks); one that can't be read is moved aside (`trust.json.corrupt-<seconds>`), and nobody is trusted until you pair again. A store a later release of format 1 wrote is read, and written back with every key this release doesn't know, at any depth, and every value it can't read (a variant it doesn't know, a known one that is malformed, or a machine's relay it can't read) as they were read. An entry holding such a value is never acted on, neither to grant nor to take away: it grants nothing (a device added in a way it can't read lets nobody in, nor does a role it can't read in a session, an invite granting one, or a machine's grant it can't read, taken for no owner's; a letter covering sessions it can't read is never shown, and a relay it can't read is never dialed through), and while one may give a role in a session, nobody's role there is taken for lost: that session's chat waits, a session a member has any entry in stays shared, and a key with any entry keeps what it has seen. What a later release kept beside a value goes when this release changes that value, and a value it can't read that it replaces (a device paired again, a role given or set again, what a machine gives, a relay the machine tells) is said in the log. Each write also carries `"aside": 1`, last, which a build from before relays drops too, so a store without it was written by one. |
| `update.json` | Built (`yori_daemon::update`). The last update's record, written by the `yori update --report` the daemon starts and read for `LastUpdate`: the version asked for, when it started, the updater's pid and how it ended. No number: since another release's `yori update` may write it, the keys and the ends this release doesn't know are kept and written back, and an end only a later release can read, or a record that can't be read, reads as no record. |
| `trust-aside.json` | Built (`yori_net::trust::aside`). Goes with legacy. What a build from before relays (to v0.4.33) drops of `trust.json`, entry by entry: each device's, member's, machine's and invite's fields that build doesn't read (`through_relay`, a machine's `relay`, `no_relay`, `told` and `let_in`, an invite's `anywhere`, and any field added later), with what makes each the same entry (its key and when it was added; an invite's id, session and salt, never its code's verifier). Written by the daemon right after each write of `trust.json` (0600, atomically), so it is never ahead of it; no released build reads or writes it. Read with a `trust.json` that lacks the `aside` mark, what it keeps is put back to each entry still there that is the same entry, only fields it lacks: an entry the older build removed stays removed, and one it made again gets nothing (trust is never widened). One that can't be read, or makes the store unreadable once put back, is left out, said in the log; it never costs the store. |
| `config.toml` | Built: the daemon's settings (sessions.md, Settings), read when it starts; anything it can't use is ignored, saying so. App settings live with the app. |
| `connect-made` | Built, on a server `yori connect` installed: the folders of the home it made (`.local`, `.local/bin`, `.config/systemd/user` and their parents), one a line, so `yori connect --uninstall` removes exactly those, if they are empty by then. |
| `connect-<pid>/` (0700) | Built, while a `yori connect` runs on this machine: its ssh's shared connection (`c`) and that ssh's messages; removed at the end (or by the next `yori connect` once that process has gone). |
| `terminal-tokens.key` | Built (`yori_daemon::terminal_token`). The key a daemon signs its terminals' tokens with: 32 secret bytes (0600), made by the daemon the first time it starts with none (written atomically, never over a file that is there), read without following a symlink, never logged or sent anywhere. A token is 32 hex digits, as ever: 8 random bytes, then the first 8 bytes of their HMAC-SHA256 under this key, so the daemon knows a token it made though it names no terminal it knows (sharing-and-security.md, the threat model). One that can't be read is left as it is and said; the daemon then signs with a key of its own until it stops. Its fingerprint is kept in `state/terminals.state`. A temp file a write of it (or of `device.key` or `trust.json`) left is removed as the daemon starts only once the process that wrote it has gone. |
| `usage.id` | Built (`yori_daemon::usage_id`). The machine's usage ID: 16 random bytes (0600), made the first time an owner's client asks for it (written atomically, never over a file that is there), and the same from then on. The daemon tells it to owners who ask and sends it to no host. A file of another length is set aside to `usage.id.corrupt-<seconds>` and a new ID made; one that can't be read is left as it is, and none is told. |
| `chat-relay.key` | Built (`yori_daemon::chat_relay`). This machine's relay key: the 32 secret bytes of an Ed25519 key (0600), made by the daemon the first time it starts with none (written atomically, never over a file that is there), read without following a symlink, never logged. It signs only the chat relay's requests that a chat remove a device, and opens no message. Beside `device.key`, which signs it each time the daemon starts (the relay identity: the same while both keys are), and outside `chat/`, a home's own chat keys, which only clients open. One that can't be read is left as it is and the machine relays no chat, saying why in its log and to whoever asks. After `yori key --new` the relay identity is the new device key's, and the chats that named the old one are deleted. |
| `chat/` (0700) | Built (`yori_client::session_chat`). This home's chat folder, which only its clients open, never a daemon; every file 0600, written atomically. `key` (the chat key's 32 secret bytes and its binding by `device.key`, made the first time a client opens a chat, made anew after `yori key --new`), `lock` (an exclusive `flock` each step of a client takes, so one client works the folder at a time), `chats/<chat id, hex>/` (`state`: `yorihome`, a big-endian `u32` file major, 2, then its body, `ChatState`: the chat's MLS state, the library's own bytes, no past epoch's keys, and what a client must not lose between steps; one that can't be read is moved aside (`state.corrupt-<seconds>`, why beside it in `state.corrupt-<seconds>.why`), the home then holding nothing of that chat, which it says to its machine (`NoState`) and is let in again; a state moved aside holds that epoch's secrets, so it goes whenever the chat's state is deleted (the home let go of the chat, or was given a new device key), and otherwise with the chat's folder 30 days after its session; `sent`: the last counter this home signed there, kept when the state goes; `pieces/` while a history is gathered), `key-packages/<id, hex>` (each key package's secrets until it is used or out of its lifetime), `clients/<client id, hex>` (an empty file for each client working the home's chats, under a `flock` of its own while it runs: a message it set aside is its own meanwhile; deleted as the client ends, and a dead client's by the next to start), `let-in` (`yorilets`, file major 2, `ChatLetIn`: the devices this home's clients let in by an invite or a pairing, by machine, then by whole device key, each with the sessions it was let into, or every session but those it was taken out of the chat of) and `machines/<machine key, hex>/<session id, hex>/` (`chat`, `waiting`, `gone`, `cannot-follow` (`yoricant`, file major 2, `ChatCannotFollow`: the chat this home can't follow, the epoch it was told, why and the order it was at, written before anything else as it gives the chat up, told to its machine at every look until the status says `Behind`, `Outside` or another chat), `chats` (`yorichts`, file major 2, `ChatChats`: this home's own record of the session's chats, each with its whole 32-byte id, its epoch as this home last held it, and each time this home came into it (`Opened`, or `Joined` by a device, whether that is the machine's own, at the welcome's order), each numbered by this home across the session's chats and rejoins, the last 64 rejoins of a chat with a count of those let go, at most 64 chats a session (the oldest going with its kept chat); a welcome into an id this home had here with an epoch not past the last it held, or one it had under another machine or session, is refused, recording nothing; written when its opening is answered `Done` or a status shows it, or this home joins it, and its epoch with every commit taken, before the state, so it outlives a state given up or moved aside; one that can't be read is moved aside and starts empty), `known` (`yoriknow`, file major 2, `ChatKnown`: the chat this home was last in and the devices it saw there, every device an add it took put in, less every device a commit it took removed, and the devices a person here accepted, each for the chat its welcome was to; replaced as the home joins or opens a later chat, written before the chat's state; what the continuity rule reads), `stillborn/<sequence, 20 digits>-g<message id, hex>` (`yoristbn`, file major 2, `ChatStillborn`: a message set aside in a chat this home made that was never opened, kept as not sent at the place of the session's chat of that sequence number; a chat never opened leaves nothing under its id), and `kept/<chat id, hex>/<order>` for each step that kept something, and `g<message id, hex>` for each message set aside as the chat's state went (written again empty once what became of it is kept), `<order>a<message id, hex>` for what it became, at its place (or, the chat history passed on showing it sent, in that history's `<order>h`), `yorikept`, file major 2, `ChatKept`, written once, so each list's items are keyed by their place in it: messages in plain text, joins, leaves, the history passed on with the holes in its senders' counters, found in all that was passed). Each of these bodies is Protocol Buffers (`yori.files.m1`, its schema in `yori-client`'s `proto/`), read and written through the keeping helpers: a rewrite writes back, as it was, every field a later release of the file major added and every item of a case this release doesn't know (a time come into a chat kept so keeps its number taken; a message set aside kept so goes with the state), each write's own bytes being what the next carries, and an item this release writes at the key of one kept so replaces it, which the step that wrote it tells once it is done (`ChatEvent::Replaced`, naming the kind of file and each item replaced; a write outside a chat's steps, letting a device in or giving a machine's chats up, tells no one). A file of a newer file major, or whose body requires a feature this release lacks, is refused, saying so, and left as it is, never written over. 0.1.1's, at format 1, postcard, are read with frozen copies of 0.1.1's types (`yori_client::legacy`) and written at file major 2 as they are read, under the lock, before the client answers anyone; one that doesn't decode, or that file major 2 can't hold (two items at one key, which 0.1.1 never wrote), is damage, as one that can't be read: a `state`, `chats` or `known` is moved aside, any other refused, saying so, and left as it is. A chat's `state` also holds whether it was opened (its opening answered `Done`, a status showing it, or a join), the key packages of waiting devices taken and not yet used, and the history sealed for a device being added until every piece is posted, and the device a person here is removing until it is out. Each step writes what it kept, then the state, then deletes the key packages it used; a write's temp file is never read, and goes as a client looks at a chat. Kept until 30 days after the earlier of the session's end and its machine last reached by a client of this home; forgetting the machine deletes its sessions' chats at once. command-line.md, "The client crate" (Chat, end to end). |
| `state/chat-relay/` (0700) | Built (`yori_daemon::chat_relay`). `<session id, 16 hex digits>/` (0700), a live chat and only a live one: `hot` (0600; `yorichat`, a big-endian `u32` file major, 2, then its Protocol Buffers body, `ChatRelayHot` in `crates/daemon/proto/`: the chat's id, the generation of its cold file, the next order, how far each device got, the ids (SHA-256 of the ciphertext) and places of the last 256 messages taken, so one posted again is answered and held once, and what each person read: their read mark and unread count, and the order and sender of the last 256 messages, to count again after a read), `cold-<generation, 16 hex digits>` (0600; `yorichgr`, file major 2, then `ChatRelayCold`: the chat's id, the relay identity it names (the relay key's binding, the bytes that were signed), the chat relay's state, which is the chat's public state and the proposals that wait, the key packages given and the one each asker took, the removals asked for in this epoch, the latest commits with who reported each, each device's last let-in (the epoch and its welcome's order), and each device's re-add hold: its wall-clock end and its own length, read back capped at that length from the time it is read, the next hold's length, and what undoes the lengthening of a `Commit` report) and one `<order, 16 hex digits>.item` (0600; `yoriitem`, file major 2, then `ChatRelayItem`) for each item held: ciphertext, a commit, a proposal, a welcome or a sealed piece of history, with its order, when it was taken and who it is for. Nothing in it opens a message. A post of a message, a `ChatTaken` and a `ChatRead` write `hot` (a few kilobytes) and the new item alone; commits, asks, reports and key packages write a new generation of the cold file too, never over the one before. Every change goes through one file interface (`chat_relay::disk`) and is written in this order: the parts nothing names yet first (each new item and the new cold file written to a temp file, synced, renamed, then the folder synced), then the switch (the new `hot` renamed over the old, then the folder synced); the change is in memory and answered only once that rename is done, and what it superseded (the old cold file, items no device is owed) is removed only once the last sync succeeded. A change whose switch isn't done didn't happen: it is refused `NotKept`, memory as before, nothing read back, the new files written for it removed (else at the next start; items a conversion wrote again in place stay, the only copies, read alike under either cold file), and the relay tries a write of the session again itself, a second on, doubling to a minute (for a session with no chat, a file `.write-test` written, synced, renamed, the folder synced, then removed), telling the session's watches `ChatAgain(Kept)` once one is done, as it does at any write of the session after a `NotKept`. A sync after the switch that fails leaves the change standing in this boot, said in the log. A chat is opened made whole under `<session id>.opening-<16 random hex digits>/` (each file synced, then the folder), renamed into place, then `state/chat-relay/` synced. A sync is `fsync`, `F_FULLFSYNC` on macOS (`platform::sync`); `rename` is trusted to say whether it happened, so `state/` on a network filesystem isn't supported for chat. A daemon starting removes opening folders, the temp files of writes whose process is gone (and `.chat-relay.key.<pid>.tmp` in the home), and, once the chat is had back (never in one left alone), what its hot file doesn't name: temp files, cold files, and items at or past the next order or that no device is owed; a folder with no `hot`, or whose `hot` names a cold file that isn't there (damage a power loss can't leave), is moved aside. A hot file is never written past the 1 MiB read back, a cold file past the 16 MiB. At most 8 MiB or 10,000 items a chat, and 64 MiB together counted past each chat's first 256 KiB (no chat lets go of anything for another's post), each item at most 30 days. Deleted when its session ends, and when a daemon starts and its session didn't come back and isn't there (never while `sessions.state` couldn't be read: the state files' numbers, below). Nothing here says how many chats a session had: a chat's id begins with its session's `next`, 16 random bytes the daemon keeps in memory only, chosen anew after every end and at every start, and the opening device's own 16, so no chat that ended is opened again. A chat's end is recorded first, by one rename of its folder out of its place (`<session id>.ended-<16 random hex digits>`) and a sync of `state/chat-relay/`: only then does it leave memory and its watches are told; the folder is then removed, and one left is removed by the next daemon as it starts. A rename that isn't done leaves the chat live, in memory and in place, nothing refused for it, and the end is tried again at its next tending, said once in the log while it fails the same way. An owner's drop of a stuck chat (`ChatDrop`) renames its folder to `<session id>.dropped-<16 random hex digits>`, kept as it was and never read again. An open finding files in the chat's place that no chat in memory stands for moves them aside first (`<session id>.corrupt-<seconds>`), refused `NotKept` when it can't. A chat read back that names a relay identity other than this machine's is moved aside. Deleted with the session: everything named `<session id>.` (chats moved aside, dropped, or that ended), then its chat. A kept chat whose relay keys can't be loaded (no device key now) is left as it is, said in the log, and read again at each ask, the session's chat waiting (`Waits { why: RelayKeys }`). Each folder made here is synced into the one that holds it. A daemon that handed over writes nothing here, its device key changing included; one that carries on after a failed handover takes a key that changed meanwhile. 0.1.1's files (the hot and cold files at format 1, postcard, and their items, postcard with no header) are read by legacy readers: an item of a format-1 cold file is 0.1.1's unless it starts with `yoriitem` (one written by a conversion that was cut short; no 0.1.1 item can start so). A chat read so is written in file major 2 before the daemon answers anyone: its items first, in place, then its cold file as a new generation, then `hot`, the switch, as any change; one that can't be written then goes on in memory, said in the log, and its next change writes it so. A rewrite keeps what a later release of the file major wrote that this one doesn't understand: fields it doesn't know, at any depth, written back as they were, and a list's item of a kind it doesn't know, kept whole, said in the log and never acted on; what a rewrite let go of (a list's item this release removed) is never written back, as each write's own bytes are what the next carries. A list longer than this release keeps (a later release's, kept longer) is cut to its length, oldest first, by its next addition. A file of a newer file major, or one that requires a feature this release lacks, leaves the chat alone and is never written (the session's chat waits for an update, `Waits`, and isn't opened anew over it); files that can't be read now (an I/O error) leave the chat alone, waiting (`Waits`), read again at each ask and tending and never moved aside; files that read whole and don't decode, or in a format this release doesn't read (an older one), are moved aside (`<session id>.corrupt-<seconds>`), said in the log. |
| `state/history/` (0700) | Built (`yori_daemon::history`). `<session id>.log` (0600): each session's history (sessions.md, The session history), its own format first (`yorihist`, then a big-endian `u32`, its file major, 3), then its header, `HistoryHeader { required, name }` (the session's name, at most 256 bytes), and each entry, `HistoryEntry`, a record, each length-delimited (a big-endian `u32`, then Protocol Buffers, `yori.files.m1`, the daemon's `proto/`, read and written through the keeping helpers); no part, the header or an entry, is over 64 KiB, a rule of the file major, so one claiming more is damage. An entry is never encoded again once written: a whole rewrite copies each entry's bytes as they were read, so an entry a later release wrote that this release doesn't understand, or one whose bytes decode but say what Yori can't hold (said in the log), is kept in its place (its number and time, its fields 1 and 2, read; never shown nor acted on), and so are the fields it doesn't know of the header and of the entries it does. The header's `required` holds every feature its entries need: an entry needing one it lacks is written with the whole file again, never appended. Formats 1 and 2, legacy's (0.1.1 wrote 2 and read 1, whose terminal starts have no conversation or folder; their entries postcard), are read with legacy's frozen types and written whole again in format 3 as the daemon starts, before it answers anyone; a whole write that fails leaves nothing appended to the file as it is, and the next entry writes it whole. The shared rule for kept files, `yori_net::file_format`: every released format read; a session's files in a newer format, or whose header requires a feature this release lacks, left as they are, said in the log, and never written over or deleted, that session's history then kept in memory only. Entries are appended by the daemon's writer thread as each is decided and synced within a second; written whole (atomically) when its oldest tenth goes. At most 10,000 entries or 2 MiB each, 64 MiB together; deleted 30 days after its session ends. `<session id>.typing.log` (0600): its typing entries (`TypedInto`, one per caller, terminal and minute, counted, and the note of those that went), the newest 500, in the same format, written whole (atomically) as each is made, at a handover, as the daemon stops and as the session ends, so a crash loses at most the counts of the minutes still open; they go first for the 64 MiB, and never count toward the 10,000 or 2 MiB. A torn last entry is cut off; one that can't be read is moved aside (`<id>.log.corrupt-<seconds>`), said in the log, and a new one started. A daemon reads them all as it starts, and keeps them in memory. |
| `state/` (planned, the rest) | The rest of the terminal records. |

**The state files' numbers.** `restart.state`, `terminals.state`,
`sessions.state` and each `<id>.screen` start with a big-endian `u32`.
Up to 15 it is one of legacy's state formats, its body postcard, read by
that format's reader. From 16 it is the file major: its body is Protocol
Buffers (schemas `yori.files.m1` in `crates/daemon/proto/`), its first
field the features a reader must have (`required`). A daemon that starts
on legacy's files writes each again in the file major before it answers
anyone. A file of the file major from a
later release is read, and written back with every field and every item
this release doesn't understand as it was read (an item it can't
understand, such as one of a kind it doesn't know, or a terminal's entry
in `sessions.state` whose folder isn't UTF-8, is kept whole and never
acted on, said in the log; a holder's socket and a terminal's cgroup are
read and written as their bytes, whatever they are);
items it removed go. A terminal whose entry in
`sessions.state` is kept whole is never adopted: it is left running in its
holder, untouched, for a release that understands it, its last screen is
kept, and its session is written for as long as the daemon runs, even
with no terminal of this release's in it. As a daemon starts, a session
is taken for one that ended while no daemon ran only by its absence from
`sessions.state`: one that file keeps for a later release's terminals is
there, and while the file is a later release's, left alone, no session is
taken for ended, so nothing of one is let go for it: its chat, its
history (not marked ended), its tabs (written back as they were read),
its members, its invites and its terminals' last screens. Asked for by
its id, such a session's chat, if this machine keeps one, waits for a
later release: never refused as a session that isn't there. A session that
leaves the list while the daemon runs (its last terminal removed) ends
by the same rule: only once it isn't there, and so not while that file
is left alone or it holds a later release's terminal kept whole. A
damaged `sessions.state` (one no release can decode) is moved aside
(`sessions.state.corrupt-<seconds>`, or left as it is and never written
if it can't be moved), and the sessions it held ended as that daemon
started: only those whose terminals still run come back, through their
records, and the others' chats, histories, tabs, members and invites
are let go then, once (exited terminals' last screens are kept, since
which terminals the file named can't be known). The log and the status
(`set_aside`) say which file, where its copy went, and that its sessions
ended. A file of a newer file major, or
one requiring a feature this release lacks, is left as it is, never
written over, and said in the log, why included: except `restart.state`,
which a hand-over writes anew. A last screen is decided by its number
alone as a daemon starts.

The app's own files live outside `YORI_HOME`: `settings.toml`,
`keys.toml` and `themes/` in the config folder, `~/.config/yori/` on macOS and Linux
(`$XDG_CONFIG_HOME` honoured; `YORI_CONFIG_HOME` in tests), holding only
what differs from the defaults (read at launch, then watched and applied
as they change, on the `config` thread; the folder and its
`themes/` are made at launch so they can be watched); `app.sock` (0600, in a 0700 folder) and `layout.json` (with a
format version, written atomically, at most once a second and on
quitting) in `YORI_APP_HOME`, by default `~/Library/Application
Support/Yori` on macOS and `$XDG_STATE_HOME/yori` (else
`~/.local/state/yori`) on Linux. `shot`s
without a path of their own go in its `shots/`.

Writes are atomic (write a temp file in the same folder, fsync, rename,
fsync the folder). State files carry a
format version and are migrated forward, never silently reset: a file in a
newer format than a build reads is left where it is (and the screens are
rebuilt from the holders instead).

One machine, one daemon per home, enforced by `daemon.lock`. A `YORI_HOME`
shared between machines (on NFS, say) isn't supported: the lock, the
sockets and the holders' processes are only meaningful on one machine.

## Transports

| Transport | Grants | Notes |
|---|---|---|
| Unix socket | Owner of this machine | Same user on the same machine. Built. |
| QUIC direct | per key, as the trust store says | LAN, VPN, tailnet or a reachable host, dialed by device key (Built; D22; protocol.md, Transports). The daemon listens only while someone may be let in (`Daemon::listen_on_the_network`, which `yori daemon` runs); each client dials with its home's key. |
| QUIC via relay | same | For two machines with no direct path between them; still end-to-end encrypted between their device keys. Built: the relay and its protocol (`yori-relay`, `yori-relay-protocol`), `crates/net` sending QUIC through one, and who is there: a daemon is at its home relay (`network.relay`) while it listens and someone needs the relay to reach it (`crates/daemon`'s `home_relay`), and a machine is dialed through its relay when its entry in the home's trust store says so (`yori_relay_client::Dialed`). A connection through a relay moves to a direct path when there is one, and back when it goes quiet, each time on a new connection that carries on the old one's stream (`crates/net`'s `relay::direct` and `quic::moving`; D30). |
| QUIC forward connection | Owner of the machine, or refused | A forward's TCP connections, one stream each, on a connection of its own (`yori-forward/1`, protocol.md, The forward connection): this device's daemon (`crates/daemon`'s `forwards`) holds each forward, listens on this device's loopback and dials the machine as any dial to it (`yori_relay_client::Dialed`), and the machine's daemon lets it in by the proved key as an Owner of the machine alone and connects to its own loopback (`yori_net::quic::forward`). Its own loss recovery and congestion window, its controller chosen in one place at both ends (`yori_net::quic::forward::congestion`): the one that yields to everything else on the path (`quic::Yields`, M8f, Q4), so a download or an upload leaves a terminal's typing as quick as before. |
| SSH bootstrap | none by itself | Used once to install Yori on a server and exchange keys (Built: `yori connect`, through the system's `ssh`, command-line.md). What it gives comes from the trust store: the server lets this machine in as a device, added by `ssh` (`yori trust add` there, on its own socket), and this home records the server as a machine (`MachineAdd`, on this machine's socket). |

The daemon serves every transport through one function:
`Daemon::serve(reader, writer, grant)` (D18; Built), or
`Daemon::serve_admitted(reader, writer, admission)` when the transport
also proved who the peer is. Adding a transport means
producing a reader, a writer and a verified grant, nothing else. A
network transport hands over the key the peer proved: `Daemon::admit(key)`
looks it up in the trust store (a device is Owner of this machine, a
member has the roles its entries give, anyone else is refused before
anything is served) and returns the admission, whose grant the trust
store then changes live. A transport in this
process that chooses its people's keys (the scenario harness) uses
`Admission::keyed(grant, key)`. A transport that grants a role in a
session someone names (an invite) looks its id up with
`Daemon::session_id`.

## Platform policy

Gate per OS only where the OS really behaves differently, behind one small
module per concern (`platform/pty.rs`, `platform/keys.rs`), never `#[cfg]`
spread through shared code. Each platform quirk gets a test that runs in
`just check` on that platform. Built: `yori_daemon::platform::limits` (cgroups,
systemd scopes and the slice's memory guard on Linux; `RLIMIT_NPROC`
everywhere else), `platform::fds` (descriptors a new program mustn't
inherit) and `platform::command` (the one way the daemon's crate and
`yori`'s start a program, with no signal blocked; clippy refuses
`Command::new` in those two crates, each one's `clippy.toml`; the
client's and the release's start programs only for other commands and
the app, which block no signal). The token sweep's per-OS process scan
predates this and lives
in `holder::sweep`.
