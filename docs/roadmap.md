# Roadmap: the daemon

What is still to be built in the daemon, milestone by milestone. The
milestones already done stay in the project's history.
A task that changes more than one repository is in the roadmap of each:
the relay and the app keep their own.

## M5: The native app

- **T5.23 The Mac's failing tests**:
  on the Mac, the daemon's long history test times out, `yori-net`'s
  `heal` test fails 3 runs in 4, and S-024, S-025 and the scenario
  harness's hidden git test fail. All pass on Linux. Fix each from the
  Mac's own failure report.

### M5q: Sharing, changes and pins ([gate](gates/M5q.md), locked 2026-12-11)

Closing a watched pane asks, the person card, the chat from the first join,
Stage all and Discard, and a pin's click showing its files. The app's part
(T5q.4 to T5q.8) is in its own roadmap; this repository's tasks are
released as crates before the app's tasks that use them.

- **T5q.1 The checked end**: an end the daemon refuses, naming who is on
  the terminal now, unless they are the people the client named; who
  ended a terminal and who removed it, told to everyone on it. Protocol
  addition, capability `checked-end`.
- **T5q.2 Git writes for Stage all and Discard**: the client crate stages
  or unstages a list of paths given on the exec's input, and discards a
  file's or a hunk's not-staged changes, refusing when the file changed
  since it was read. No protocol change.
- **T5q.3 A folder that isn't there**: a `ListFolder` or `ReadFile`
  refusal carries a structured "not there" reason. Protocol addition, with
  a capability.

### M5r: Worktree discovery on each machine ([gate](gates/M5r.md), locked 2026-12-19)

- **T5r.1 Worktree discovery**: Give the owner control of the folders
  searched on each machine and avoid reading details for main checkouts.

## M8: Anywhere, and the cloud tier (optional for users)

Reshaped by the owner on 2026-11-17. The base app keeps working with no
account and no cloud, through the person's own network. The hosted parts
are an optional tier, built into the app (no separate download), and none
of them is trusted with content: **the cloud stores and delivers; it never
vouches for a key.** Whatever grants trust is signed by a device the
person already trusts, or confirmed by a code on both screens.

### M8c: The cloud tier (gate to come)

Accounts (sign-in, the plan), a relay without limits for an account, a
person's devices listed and signed by their own devices (never by the
service), invite links, and which of your machines are online. Replaces
the earlier plan's device certificates signed by the service, which would
let a compromised service vouch for a key.

### M8d: Chat beyond sessions (gate to come)

M8b's private and group chats outside any session, delivered through the
hosted service while machines are off. Public chats are dropped for now
(owner, 2026-11-17).

### M8e: Cloud machines (gate to come)

A machine people rent from us: a persistent cloud machine running Yori,
set up and paired for them, at a small premium. Its gate settles what we,
running the host, could see; staying up versus sleeping when idle; and
limits against abuse.

### M8f: Forwards ([gate](gates/M8f.md), locked 2026-12-11)

A machine's port opened in the person's own browser, from anywhere,
through the path that reaches the machine, without slowing any terminal.
The app's part and the relay's are in their own roadmaps.

- **T8f.1:** the forward connection, daemon to daemon: a connection of
  its own beside the session's, one stream per TCP connection, with
  congestion control that yields to everything else on the path; and
  this device's daemon listening on its loopback.
- **T8f.2:** the ports a terminal's programs listen on, told by the
  daemon to an Owner of the machine.
- **T8f.3:** `yori forward` and `yori ports`.

## M5w — Filesystem creation, rename, delete and unbounded reads ([gate](gates/M5w.md), locked 2026-12-27)

- **T5w.1 Protocol, `"file-ops"` capability, and structured refusals**
  ([design](designs/file-ops.md)): `CreateFile`, `CreateFolder`, `RenamePath`,
  `DeletePath` in envelope block `610–659`, `ReadFile.max_bytes` (`0` = full
  file without cutting), `WriteFile.create_new`, and structured
  `Refusal::AlreadyExists` and `Refusal::NotEmpty`.
- **T5w.2 Daemon filesystem handlers**: Owner-only authority, exclusive file
  creation (`O_CREAT|O_EXCL|O_NOFOLLOW`), no-clobber rename
  (`RENAME_NOREPLACE`/`RENAME_EXCL`), fd-safe non-following recursive delete
  that never takes a home (the user's or the daemon's) or a folder one is
  in, and streamed `WriteFile` / whole-file `ReadFile` for `"file-ops"`
  peers. Scenarios S-231 and S-232.
- **T5w.3 `yori-client` typed API and fake hooks**: capability-gated
  `create_file`, `create_folder`, `rename_path`, `delete_path`,
  `read_file_full`, `read_file_up_to`, `write_file_create_new`,
  `Feature::FileOps` for `Client::can`, `Error::Unsupported` for an older
  daemon, and structured `Error::AlreadyExists` / `Error::NotEmpty`.

## M5x: Window layout tools ([gate](gates/M5x.md), locked 2026-12-31)

- **T5x.1 Layout tools** ([design](designs/layout-tools.md)) gives agents
  the same local list, guide, check and switch operations through
  `yori layout` and `yori mcp`. Setup includes them in the managed instructions.

## M9: Release

- **Install from a release**: pulled forward as M9a, releases by version,
  built (the owner, 2026-11-10, after `yori connect` sent a server a
  stale static build whose protocol the app couldn't speak).
- Signed auto-update, packaging for macOS, Linux, Windows.
- Security review of every network path.

### M9e: Windows client crates and daemonless home ([gate](gates/M9e.md), locked 2026-12-14)

The client crates (`yori-vt`, `yori-proto`, `yori-net`, `yori-relay-client`,
`yori-chat`, `yori-client`, `yori-version`) compile on Windows and support a
daemonless home so the Windows app can connect to Linux servers without a
local Windows daemon.

- **T9e.1 Windows Zig & `yori-vt` build**: pin Windows Zig `.zip` archives
  in `crates/zig/zig.env`, add `.zip` unpacking and Windows host detection
  in `crates/zig` and `crates/vt/build.rs`.
- **T9e.2 Windows portability in `yori-proto`, `yori-net`, and `yori-client`**:
  portable file/lock/time/error primitives and `cfg(unix)` gating for local
  Unix sockets.
- **T9e.3 Daemonless home in `yori-client`**: in-process home holding
  `daemon.lock`, `device.key`, `trust.json`, pairing/mDNS/invite join, and
  local loopback TCP forwards (`yori_net::quic::forward`).

### M9f: A usage ID for each machine ([gate](gates/M9f.md), locked 2026-12-23)

- **T9f.3 The usage ID**: random, kept in the home and given to the
  machine's owners when asked, so the app's anonymous usage counts count it once.
- **T9f.4 The system**: macOS, Linux or Windows, told with the ID, so the
  counts can say how many machines run each.

## M10a — Release throughput ([gate](gates/M10a.md))

- **T10a.1** Run independent release work in parallel and reuse build inputs.
- **T10a.2** Reduce verification and macOS cache costs.
- **T10a.3** Start joint builds together and verify published crate identity before signing.

## M10b — Kept conversations ([gate](gates/M10b.md))

- **T10b.1** Resume the active chat in its own kept terminal after reboot.

## M10c — Fork conversation ([gate](gates/M10c.md))

- **T10c.1** Start a native fork in a new private tab on the same machine.

## M10g — Agent tools ([gate](gates/M10g.md), locked 2026-12-27)

[Reviewed design](designs/agent-tools.md) · [Scenario S-183](engineering/scenarios.md)

- **T10g.1 Protocol, daemon broadcast and client SDK**: `agent-tools`
  capability, `OpenInApp` / `WatchAppActions` / `OpenAsked` messages,
  Owner-only local authority, per-terminal and machine-wide rate limits,
  dropping per-subscriber queue, and `yori-client` API.
- **T10g.2 CLI (`yori open`, `yori diff`) and MCP server (`yori mcp`)**:
  pure typed orchestration extraction, path/line resolution, `Caller`-gated
  stdio MCP server (UI and read-only status tools by default;
  `--orchestrate` opt-in for execution and screen reads).
- **T10g.3 Shared agent setup engine (`yori setup-agents`)**: data-driven
  catalog, shared real-setup scratch guard, safe JSON/TOML/Markdown merging
  with env-var references, `--dry-run`, `--remove`, and per-agent reporting.

## M10h — Set up by default ([gate](gates/M10h.md), locked 2026-12-28)

- **T10h.1 `yori` on `PATH` in every Yori terminal** (built): `YORI_HOME/bin/yori`,
  kept first on `PATH` by the shell integration, fish included.
- **T10h.2 Browser tools without Node.js** (built): a pinned, manifest-checked
  tool server and runtime for each platform (`yori-browser-tools`,
  `yori-browser-tools-pack`, `yori browser tools`, isolated `yori browser mcp`,
  daemon pruning/background fetch, update/connect integration, and release jobs).
- **T10h.3 Setup steps** (built): list, plan, apply, refresh and remove over a `setup`
  capability, with each step's state kept by the daemon; agent setup and the
  `command` step (`yori` in other terminals) are built, and later features add
  their own.
- **T10h.4 Setup in `yori connect` and after updates** (built): `yori connect`
  runs `yori setup-agents` under the same confirmation (`--no-agents` opts out,
  failures never undo install), and `--uninstall` runs `yori setup-agents --remove`
  first.

## M10i — Microphone pass-through ([gate](gates/M10i.md), locked 2026-12-27)

- **T10i.1 Protocol, capability and audio transport** (built): `"mic"` capability,
  `yori/client/m1/mic.proto` (envelope block 510–559), dedicated `yori-mic/1`
  QUIC connection with QUIC datagrams and its own per-key pool, Opus CBR
  framing with band-limited resampling, TCP-relay drop-stale handling, and
  `yori-client` streaming API.
- **T10i.2 Isolated virtual microphone helper (`yori mic`) and Linux terminal
  environment** (built): separate helper process serving per-terminal PulseAudio
  sockets with host playback/capture bridging, `SO_PEERCRED` +
  `YORI_TERMINAL_TOKEN` checks, generated `ALSA_CONFIG_PATH`, per-terminal
  `mic_ready` reporting, and nested-Yori guard.
- **T10i.3 Authority, control hand-off, presence and session history** (built):
  per-terminal driver enforcement for Owners and driving Editors,
  control-generation cutoff with immediate buffer flush, live-mic presence,
  coalesced capability-gated session history, and read-only CLI status.
  Scenarios S-222 through S-225 cover the daemon, helper, and protocol.

## M10j — Local sandbox VM ([gate](gates/M10j.md), locked 2026-12-31)

[Reviewed design](designs/sandbox-phase1.md)

- **T10j.1 Daemon-owned `crates/sandbox` and macOS `yori-vm` supervisor**
  (built): cross-platform `SandboxProvider`, Apple `Virtualization.framework`
  Swift helper with `VZVirtioTraditionalMemoryBalloonDevice` auto-sizing,
  guest `/proc/meminfo` + `fstrim`, fail-closed LAN/VPN egress filter,
  VirtioFS pinned mounts, local repo clone-in, and signed base-image download.
- **T10j.2 Additive `sandbox` protocol, daemon actor and trust guardrails**
  (built): `m1/sandbox.proto` (envelope block 710–759), `sandbox` capability,
  `MachineInfo.is_sandbox`, local-owner-only mutations, monotonic generations
  with durable intents, handover fencing, QUIC proof-of-possession enrollment,
  sandbox-key trust isolation, and legacy v0.2.x adoption.
- **T10j.3 `yori-client` SDK and `yori sandbox` CLI** (built): typed
  `yori-client::sandbox` client API and `yori sandbox` management subcommands.
