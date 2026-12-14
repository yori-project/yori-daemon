# Gate M9e: Windows client crates and daemonless home

Status: **Locked** (2026-12-14)
Owner sign-off: Owner, 2026-12-14 (locked)

See [../stage-gates.md](../stage-gates.md) for how gates work.

## Goal

A client on Windows (first, Yori's desktop app; later, any device that runs no local terminal daemon) can compile against this repository's published client crates (`yori-vt`, `yori-proto`, `yori-net`, `yori-relay-client`, `yori-chat`, `yori-client`, `yori-version`), hold its own Yori home (`device.key`, `trust.json`, `chat/`) without running a local `yori daemon` process, pair with Linux servers (over mDNS, `y1:` pairing codes, pasted keys, or invite codes), dial them directly or through a relay, attach to their terminals and files/git/chat, and open local TCP forwards to their ports.

## In scope

- Roadmap tasks (to be added to `docs/roadmap.md` on lock):
  - **T9e.1 Windows Zig & `yori-vt` build**: pin Windows Zig `.zip` archives (`x86_64-windows`, `aarch64-windows`) in `crates/zig/zig.env`, add `.zip` unpacking and Windows host detection to `crates/zig` and `crates/vt/build.rs`, and verify `libghostty-vt` links statically (`ghostty-vt.lib`) on `x86_64-pc-windows-msvc`.
  - **T9e.2 Windows portability in `yori-proto`, `yori-net`, and `yori-client`**: replace Unix-only file/lock/time/error primitives (`fs.rs`, `sending.rs`, `path_bytes.rs`, `flock`, `localtime_r`, `chat_folder.rs`) with portable or `cfg(windows)` equivalents, and gate Unix local-daemon socket code (`UnixStream`) cleanly to `cfg(unix)`.
  - **T9e.3 Daemonless home in `yori-client`**: a first-class in-process home mode in `yori-client` that owns `device.key` and `trust.json` under an OS file lock, manages paired machines (list, add, rename, forget, SSH address, `last_seen`, home relay), runs pairing/mDNS/invite join via `yori-net`, and serves local loopback TCP forwards to paired machines via `yori-net::quic::forward` — speaking the same `Client` / `Home` surface and using the exact same on-disk home layout as `yori daemon`.

## Explicitly out

- **Local Windows daemon, CLI (`yori.exe`), and local Windows terminals (ConPTY / Job Objects / named-pipe IPC)**: deferred to a later Windows daemon milestone. On Windows in M9e, `yori-daemon` and `yori` CLI crates stay Unix-only; only the published client-side crates build on Windows.
- **Windows `yori-net` live network-change hooks (IP Helper API / `NotifyIpInterfaceChange`)**: `yori-net`'s platform layer already has cross-platform fallbacks (`network_events`, `network_state`, `route_lookup`, `icmp`) that fall back cleanly to timer-based checks and standard OS routing. Native Windows network-change notifications are a follow-up optimization if Wi-Fi handoff latency warrants it.
- **Windows desktop UI, platform backends, and Windows release packaging**: owned by the app repository's own M9e gate.
- **`yori-relay` on Windows**: relays deploy on Linux.

## Questions

Number every question. Don't delete answered ones.

### Q1. How does a Windows app manage its home without local Windows terminals?

- **Proposal:** a **daemonless home** inside `yori-client`. The client process owns `device.key`, `trust.json`, and `chat/` directly in `YORI_HOME` under an exclusive OS file lock, dials remote Linux servers over QUIC, runs mDNS/pairing/joining through `yori-net`, and holds local loopback TCP forwards in-process using `yori-net::quic::forward`. Uses the exact same on-disk formats as `yori daemon` so a future local Windows daemon migrates in place without re-pairing. Also directly serves future daemonless clients (mobile/tablet).
- **Alternatives:** A) Port a minimal local `yori.exe daemon` to Windows with local PTYs disabled (keeps the daemon-as-sole-writer IPC boundary and gives `yori.exe` CLI in PowerShell, at the cost of porting 60+ Unix-heavy daemon files, daemon lifecycle/detachment, and named-pipe ACLs upfront, while not helping future daemonless clients).
- **Owner's answer:** Daemonless home in `yori-client`, as proposed (2026-12-14).
- **Proven by:** S-150 (a daemonless `yori-client` home pairs with a Linux daemon, lists/adds/renames/forgets it, attaches to a terminal, chats, and opens a local loopback forward without running a local daemon).

### Q2. Single-writer lock and coexistence with a local daemon

- **Proposal:** a daemonless home acquires an exclusive non-blocking OS lock (`std::fs::File::try_lock`, Rust 1.99) on `YORI_HOME/daemon.lock` for its lifetime — the exact same lock file `yori daemon` holds. If another instance (a second app window running as a separate process, or a future local daemon) already holds `daemon.lock`, opening the daemonless home fails with a clear error rather than corrupting `trust.json` or `device.key`.
- **Alternatives:** A) A separate lock file (`client.lock`): would allow a daemon and a daemonless client to race on `trust.json` if both ever ran against the same home. B) Lock per-write and reload `trust.json` before every mutation: allows multiple processes but complicates in-memory trust state, pairing windows, and forwards.
- **Owner's answer:** as proposed: share `YORI_HOME/daemon.lock` via `std::fs::File::try_lock` (2026-12-14).
- **Proven by:** Unit test in `yori-client` verifying a second daemonless home (or a daemon holding `daemon.lock`) is refused cleanly while the first holds the lock, and succeeds once released.

### Q3. How should `yori-client` expose the daemonless home?

- **Proposal:** a clean constructor on `yori-client` (e.g., `Client::connect_home(options)` or an `Options` mode) that returns a `Home` / `Client` with the same machine-list, pairing, nearby, invite-join, and forward APIs the app already uses — keeping `Client::connect_to` unchanged for dialing remote machines. Any local-machine-only call (starting a local terminal, local worktrees, local daemon update/restart) returns a structured `Error::NoLocalDaemon` (never panicked, never faked). Both the daemonless home and `yori-daemon` share the local-end forward loop (`yori_net::quic::forward`) rather than duplicating TCP/QUIC plumbing.
- **Alternatives:** A) A wholly separate `RemoteHome` type with its own parallel API (forces the app's bridge to maintain two parallel code paths for machines, pairing, and forwards). B) Fake an in-process loopback socket speaking `yori-proto` to a trimmed `yori-daemon` (pulls all of `yori-daemon` into `yori-client` and violates crate layering).
- **Owner's answer:** as proposed (2026-12-14).
- **Proven by:** S-150 and `yori-client` contract tests running the shared machine/pairing/forward suite against both a real daemon and a daemonless home.

### Q4. Private file permissions and atomic writes on Windows (`yori-net::fs`)

- **Proposal:** on Windows, `YORI_HOME` lives under the user's profile (`%LOCALAPPDATA%\Yori` by default, which Windows already restricts via per-user NTFS ACLs). `yori-net::fs` implements:
  - `write_private`: create temp file beside target, `sync_all`, atomic replace via `MoveFileExW` (`MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`) or `std::fs::rename` (which uses `SetFileInformationByHandle` / replace on modern Rust std — verify replace-existing semantics in a Windows test).
  - `write_new`: `OpenOptions::create_new(true)` + hard-link / rename-without-replace so an existing `device.key` is never overwritten.
  - `read_capped`: check `symlink_metadata` / reparse-point flags (`FILE_ATTRIBUTE_REPARSE_POINT`) to refuse symlinks/junctions when `no_follow`, check regular file + size cap before reading.
  - `clean_temps`: check whether a writer PID still runs via `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` + `GetExitCodeProcess`.
  - No `0600` mode bits on Windows; document clearly that NTFS per-user directory ACLs protect `%LOCALAPPDATA%\Yori`, and explicitly set a current-user-only DACL when creating `YORI_HOME` (or rely on inherited user-profile ACL and verify).
- **Alternatives:** A) Set an explicit user-only NTFS DACL on every `device.key` and `YORI_HOME` created (stronger if a user points `YORI_HOME` at a shared directory like `C:\temp`, at the cost of a small Win32 security-descriptor helper). B) Rely purely on inherited `%LOCALAPPDATA%` ACLs (simpler, but leaves `device.key` readable by other local users if `YORI_HOME` is pointed outside `%LOCALAPPDATA%`).
- **Owner's answer:** as proposed: atomic replace, `create_new` for `device.key`, reparse-point check, PID check for stale temps, relying on per-user NTFS ACLs in `%LOCALAPPDATA%\Yori` (2026-12-14).
- **Proven by:** `yori-net::fs` unit tests passing on a `windows-latest` runner (atomic replace, `write_new` refusal, symlink/junction refusal, size cap, stale temp cleanup).

### Q5. Incoming pairing window (`OpenWindow`) and `device.key` identity in a daemonless home

- **Proposal:** a daemonless home supports **outgoing pairing** (dialing a Linux server by mDNS nearby, `y1:` address, or pasted key + address) and **joining by invite code** (outgoing dial). It does **not** bind an incoming QUIC listener or announce itself over mDNS (so Windows Defender Firewall does not prompt for inbound network access, and there are no local terminals for anyone else to connect to). If a caller asks for `open_window`, it returns a clear refusal explaining that this device runs no local daemon to pair *into* — pair from here *to* your Linux server instead (or use `yori pair` on the server to display its `y1:` address).
- **Alternatives:** A) Also bind a temporary QUIC listener during `open_window` so a Linux server can initiate pairing toward Windows (triggers Windows Firewall inbound prompt and needs inbound relay registration even though Windows hosts no terminals).
- **Owner's answer:** as proposed: outgoing pairing and invite join only, no inbound QUIC listener (2026-12-14).
- **Proven by:** S-150 (Windows/daemonless home pairs to a Linux server via `y1:` address, mDNS, pasted key, and invite code; `open_window` returns a clear refusal).

### Q6. Port forwards lifecycle in a daemonless home

- **Proposal:** a daemonless home holds local loopback TCP forwards (`127.0.0.1` and `::1`, same `yori_net::quic::forward` yielding QUIC connection as the daemon) for the lifetime of the app process. Forwards end cleanly when the app exits. Persistence across app restarts is optional (either none in M9e, or re-opened on launch if the app asks).
- **Alternatives:** A) Defer local port forwards on Windows to a later milestone (reduces M9e slightly, but port-forwarding chips are a headline feature when using Linux dev servers). B) Persist forwards in `YORI_HOME/forwards.json` as the daemon does and reopen them on launch.
- **Owner's answer:** as proposed: forwards live for the app process's lifetime, ending cleanly on exit (2026-12-14).
- **Proven by:** S-151 (a daemonless home opens a forward to a server running on a Linux daemon, serves HTTP traffic over it, and stops it cleanly on request and on drop).

### Q7. Windows Zig and `yori-vt` build script (`yori-zig`, `yori-vt`)

- **Proposal:** extend `crates/zig/zig.env` with `ZIG_SHA256_X86_64_WINDOWS` and `ZIG_SHA256_AARCH64_WINDOWS` (verified against Zig's minisign release key via `yori-zig zig-checksums`), support `.zip` archives on Windows hosts in `crates/vt/build/zig_release.rs` and `unpack.rs` (using a permissive pure-Rust zip reader or PowerShell `Expand-Archive` — recommended: pure-Rust `zip` or minimal std/store+deflate unpacker checked by `cargo deny`, no shell invocation), and resolve `%LOCALAPPDATA%\yori\cache` when `XDG_CACHE_HOME` / `HOME` aren't set.
- **Alternatives:** A) Require preinstalled `YORI_ZIG` on Windows (breaks zero-setup `cargo build` promise on Windows). B) Invoke `tar.exe -xf` (built into Windows 10/11 via bsdtar, supports `.zip` without adding a Rust dependency, no shell needed).
- **Owner's answer:** as proposed: pin Windows Zig `.zip` SHA-256s in `zig.env` and unpack with built-in `tar.exe -xf` on Windows (no extra dependency, no shell) (2026-12-14).
- **Proven by:** `cargo test --locked -p yori-vt` passing on `windows-latest` (`x86_64-pc-windows-msvc`) from a clean cache.

### Q8. Crate version and crates.io publication for the app repository

- **Proposal:** publish the updated client crates (`yori-version`, `yori-proto`, `yori-vt`, `yori-net`, `yori-relay-client`, `yori-chat`, `yori-client`) under the next release version (decided by the owner at tagging, e.g., `0.1.17` if additive or `0.2.0` if any breaking enum variant is added to `yori_client::Error` — note adding `#[non_exhaustive]` or an additive method keeps it minor/patch-compatible). No wire protocol changes are needed: existing Linux daemons already speak major 1 to any trusted device key.
- **Alternatives:** A) Make `Error::NoLocalDaemon` reuse an existing error variant (avoids semver break but weakens typed handling in the app).
- **Owner's answer:** as proposed (2026-12-14).
- **Proven by:** `cargo publish --workspace --locked --dry-run` on Linux and `cargo check --locked --target x86_64-pc-windows-msvc` on the published client crates.

### Q9. How Windows crates are verified in CI

- **Proposal:** add a `windows-client` verification job (or workflow) on `windows-latest` that builds and runs unit tests for the client crates (`yori-vt`, `yori-proto`, `yori-net`, `yori-relay-client`, `yori-chat`, `yori-client`) on `x86_64-pc-windows-msvc`, since our primary dev machines and existing Linux/macOS test suites cannot execute Windows binaries. Keep `just check` on Linux/macOS unaffected and fast, plus test the daemonless home end-to-end on Linux too (since the daemonless home itself is OS-neutral Rust!).
- **Alternatives:** A) Cross-compile `cargo check --target x86_64-pc-windows-msvc` only on Linux (catches compile errors, misses runtime Win32/NTFS/Winsock/Zig-link bugs).
- **Owner's answer:** as proposed (2026-12-14).
- **Proven by:** Green `windows-latest` test run for all client crates, plus Linux scenarios S-150 and S-151 passing in `just scenarios`.

## Acceptance

The stage is done when all of these hold:

- [x] Gate locked by owner; roadmap updated in `docs/roadmap.md`
- [ ] Designs in `docs/designs/` reviewed before code (or waived by owner)
- [ ] `just check` passes on Linux (including `cargo deny` for any new Windows-target crates)
- [ ] Client crates (`yori-vt`, `yori-proto`, `yori-net`, `yori-relay-client`, `yori-chat`, `yori-client`) compile and pass unit tests on `windows-latest` (`x86_64-pc-windows-msvc`)
- [ ] Scenarios S-150 and S-151 pass (`--json` report attached)
- [ ] Docs updated: `docs/architecture.md` (daemonless home), `docs/roadmap.md`
- [ ] Client crates published to crates.io so the app repository's M9e gate can consume them

## Open during build

Questions found while building. Each one blocks the work that depends on it.
The recommendation is the right option, never the built one
([../stage-gates.md](../stage-gates.md), "What a good recommendation
looks like"); what was built while waiting goes in its own column.

| # | Question | Options and recommendation | Built meanwhile | Raised by / date | Owner's answer |
|---|---|---|---|---|---|

## Changes to locked answers

| Q | Was | Now | Date | Why |
|---|---|---|---|---|
