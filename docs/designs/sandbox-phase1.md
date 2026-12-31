# Design Phase 1: Daemon-Owned Sandbox & Legacy Migration

Parent design: [sandbox.md](sandbox.md) · Review: [sandbox-review.md](sandbox-review.md)
Status: **Ready for implementation** (2026-12-31)

Phase 1 moves sandbox ownership, persistence, supervision, and pairing out of
`yori-app` into `yori-daemon` while preserving the existing `legacy-direct-boot`
macOS VM format (`sandbox-image-v2`) and local-only owner mutation gate. Later
phases add UEFI stock cloud images (Phase 2), Linux KVM + shared filtered NAT
(Phase 3), and remote sandbox tunneling (Phase 4).

## Phase 1 Scope & Explicit Deferrals

- **In scope:**
  - `crates/sandbox` + `crates/sandbox/macos` (`yori-vm`) moved into `yori-daemon`.
  - Additive `m1/sandbox.proto` (envelope block `710..759`), capability `sandbox`,
    and `MachineInfo.is_sandbox` in `m1/machines.proto`.
  - Daemon `SandboxManager` actor under `YORI_HOME/sandbox/` with monotonic
    generations, durable intents, handover fencing, and `trust.json` enrollment.
  - Proof-of-possession QUIC/TLS handshake against the guest's parsed
    `yori_net::PublicKey` before enrolling or publishing `Running`.
  - Backward-compatible adoption & migration of existing v0.2.x Mac Sandbox
    instances (running or stopped).
  - `yori-client` sandbox API + `yori sandbox` CLI + thin `yori-app` UI wired to
    `Client` RPCs (deleting `yori/crates/sandbox` and `yori/crates/app/src/bridge/sandbox*`).
- **Explicitly deferred (withheld in Phase 1):**
  - Remote sandbox mutations and tunneling: all sandbox RPCs check
    `conn.grant.owns_machine() && !conn.peer.is_network()` in Phase 1, refusing
    remote network callers until Phase 4 adds `sandbox_tunnel` + live revocation.
  - UEFI stock cloud images (Phase 2) and Linux KVM provider (Phase 3).

## Resolution of Phase 1 Blockers from Codex Review

### 1. Backward-Compatible Legacy v0.2.x Adoption & Migration (P1.1)
- Existing v0.2.x users have:
  - Config at `YORI_CONFIG_HOME/sandbox.toml` (with `visibility`, `network`,
    `cpus`, `memory_mib`, `disk_gib`, `rosetta`, `mounts[]`).
  - Instance data at `YORI_APP_HOME/sandbox/default/` (`disk.img`, `state.json`,
    `seed/`, `vm.lock`, `vm.sock`, `console.log`) and base image at
    `YORI_APP_HOME/sandbox/images/debian-arm64/`.
- **Legacy `yori-vm` supervisor compatibility:**
  - Existing v0.2.x `yori-vm` replies to `{"cmd":"status"}` with
    `{ ok, phase, error, pubkey, fingerprint, udp_port, network, pid, config_hash }`
    and has no `generation` or `protocol_version` fields.
  - New `yori-vm` adds optional `protocol_version: 2` and `generation: u64` to
    `ControlResponse` while accepting the exact same `status` / `stop` /
    `clone_project` requests.
  - When adopting a running supervisor holding `vm.lock`, `SandboxManager` treats
    missing `generation` as a compatible v1 (`legacy-direct-boot`) supervisor and
    verifies the guest via QUIC handshake against `identity.json` / legacy
    `state.json`.
- **State discovery & migration order on daemon startup (idempotent):**
  1. If `YORI_HOME/sandbox/instances/default/active.json` exists, use it.
  2. Otherwise, check legacy `YORI_APP_HOME/sandbox/default/` (passed via
     `YORI_APP_HOME` or standard macOS `~/Library/Application Support/Yori`) and
     `YORI_CONFIG_HOME/sandbox.toml`:
     - If a legacy supervisor holds `YORI_APP_HOME/sandbox/default/vm.lock`,
       adopt it in place (`legacy_dir` recorded in `active.json`) without
       starting a second VM or moving an open `disk.img` / `vm.sock`.
     - If stopped and `disk.img` or `sandbox.toml` exists, import `config.toml`
       (preserving `network`, `mounts`, `cpus`, `memory_mib`, `disk_gib`,
       `rosetta`; failing closed to `offline` if unreadable), record
       `format = "legacy-direct-boot"` and `next_generation = 2` with `gen-1`
       pointing to (or moving atomically on same filesystem) the existing
       `disk.img`, `seed/`, `state.json`, and signed `images/debian-arm64/`.
     - Never delete `YORI_CONFIG_HOME/sandbox.toml` so `yori-app` can read its
       legacy `visibility` preference once into `window-state.json`.

### 2. Enrollment & Collision Checks in `trust.json` (P1.3 / P1.8)
- `yori-daemon` stores its own device key, trusted devices, session members, and
  dialed machines in `trust.json` (owned by `Daemon`'s serialized trust lock).
- **Authenticated enrollment flow:**
  1. Guest reports candidate `pubkey` over vsock control `ready`.
  2. Daemon parses `candidate = yori_net::PublicKey::parse(&pubkey)`.
  3. Daemon establishes a short-lived QUIC client handshake to `127.0.0.1:<udp_port>`
     pinning `candidate`, proving the running guest daemon possesses the matching
     private key.
  4. Under `Daemon`'s serialized trust lock:
     - Verify `candidate` does NOT equal this host's own device key, any trusted
       device key, any session member key, or any other dialed machine key
       (allowing only the active sandbox generation's own recorded machine entry).
     - For an existing generation whose `identity.json` already exists: require
       exact `PublicKey` equality; missing or unreadable `identity.json` on a
       generation with an existing `disk.img` enters `IdentityMismatch` /
       `RecoveryRequired` (never silently re-enrolls).
     - Atomically persist `identity.json` (`generation`, `public_key`,
       `fingerprint`) with `fsync` + parent-dir `fsync`.
     - Add/update the sandbox machine in `trust.json` marked `is_sandbox = true`
       with address `127.0.0.1:<udp_port>`.
  5. **Crash recovery between `identity.json` and `trust.json`:** If `active.json`
     records `intent = Starting(gen)` and `identity.json` exists while
     `trust.json` lacks the entry, startup recovery re-verifies unclaimed status
     under the trust lock and completes pairing; if `intent = Resetting(old_gen)`,
     startup recovery forgets `old_gen`'s key from `trust.json` before removing
     `gen-<old_gen>` and clearing `intent`.

### 3. Monotonic Generations, Operation Outcomes & Handover Fencing (P1.8)
- `YORI_HOME/sandbox/instances/default/active.json` (`0600`, atomic + dir `fsync`):
  ```json
  {
    "schema": 1,
    "format": "legacy-direct-boot",
    "next_generation": 2,
    "active_generation": 1,
    "intent": null,
    "last_operation": { "id": 7, "action": "start", "outcome": "ok" }
  }
  ```
- `next_generation` is strictly monotonic (incremented on every new disk
  creation; never reset even when `active_generation` becomes `null` on reset).
- **Handover fencing:** `SandboxManager` holds a `Fenced` state flag checked
  under the manager lock before every durable state mutation, supervisor launch,
  or `trust.json` write. When `Daemon` seals for handover, it fences
  `SandboxManager` and rejects new sandbox mutations with `Busy/HandingOver`;
  late worker completions check the fence + generation token before writing and
  discard stale results. If handover fails after sealing, `Daemon` un-fences
  `SandboxManager` and resumes cleanly.

### 4. Machine Classification on `MachineInfo` & Safe App Startup (P2.5 / P3.1)
- Add `bool is_sandbox = 12;` to `MachineInfo` in `m1/machines.proto` (persisted
  as an optional boolean on machine entries in `trust.json`, defaulting to
  `false` for older entries).
- `yori-client` exposes `Machine::is_sandbox: bool` synchronously on every
  machine snapshot.
- In `yori-app`, until the daemon's first `MachineList` arrives (or when talking
  to an older daemon without `is_sandbox`), restrictive sandbox clipboard/targeting
  guards stay active for any machine matching a locally cached sandbox
  fingerprint (or while classification is unknown).

### 5. Mounts, Cloning & Signed Helper Discovery (P2.6 / P2.8)
- **Mounts & cloning:**
  - `SandboxConfig::validate` runs identically on disk load, RPC save, mount add,
    and VM launch, rejecting `/`, `HOME`, `YORI_HOME`, `YORI_APP_HOME`,
    `YORI_CONFIG_HOME`, symlinks escaping exclusions, and out-of-range CPU/RAM/disk.
  - Project cloning opens and traverses the validated host folder safely,
    enforces the 2 GiB archive cap *during* streaming/creation (and expanded size
    check during guest extraction), and binds every clone request to the live
    authenticated `(active_generation, verified_public_key)` — failing if the VM
    restarted or changed identity.
  - Removing a mount sets `restart_needed = true` while running (effective on
    next VM restart).
- **`yori-vm` helper discovery & packaging (P2.8):**
  - Search order:
    1. `YORI_VM_BIN` env override (dev/testing).
    2. Sibling of `current_exe()` (`<exe_dir>/yori-vm`, covers `Yori.app/Contents/MacOS/`).
    3. Sibling of `DaemonConfig::updater` (`<updater_dir>/yori-vm`, covers
       in-place daemon restarts running from `YORI_HOME/builds/<build>/yori`!).
    4. `YORI_HOME/bin/yori-vm`.
  - Release packaging (`yori-daemon` macOS workflow + `yori` `scripts/build-dmg.sh`)
    builds and signs `yori-vm` with `com.apple.security.virtualization` from
    `yori-daemon/crates/sandbox/macos` and verifies `yori-vm self-test`.

## Protocol Surface (`m1/sandbox.proto`, block `710..759`)

Capability: `sandbox` (registered in `yori-schema`, generated into
`yori_proto::capability::SANDBOX`).

- `ToDaemon` (`710..719`):
  - `WatchSandbox = 710` (answers `SandboxState`, pushes `SandboxState` with `id = 0` on change, mirroring `WatchSetup`)
  - `SandboxSaveConfig = 711` (answers `SandboxState`)
  - `SandboxAction = 712` (`Start | Stop | Restart | ResetDisk | RepairImage`, answers `SandboxAccepted { operation_id }`)
  - `SandboxAddMount = 713` / `SandboxRemoveMount = 714` (answers `SandboxState`)
  - `SandboxCloneProject = 715` (answers `SandboxCloned { guest_path, method }`)
  - `SandboxPatchConfig = 716` (atomically applies partial updates under the daemon's config lock; answers `SandboxState`)
- `FromDaemon` (`710..719`):
  - `SandboxState = 710` (structured `recipe`, `supported`, `missing_prerequisites`,
    `phase`, `format`, `generation`, `config`, `effective_network`,
    `restart_needed`, `verified_key`, `fingerprint`, `udp_addr`, `busy`,
    `active_operation`, `progress` with enum `stage` + `done_bytes`/`total_bytes`,
    `last_operation`, `problems[]`, `effective_cpus`, `effective_memory_mib`,
    `target_memory_mib`, `state_rev`)
  - `SandboxAccepted = 711`
  - `SandboxCloned = 712`

## Compatibility and Lockstep Release Contract

- **Wire compatibility (major 1):** Every protocol addition (`MachineInfo.is_sandbox = 12`,
  `m1/sandbox.proto` messages `710..716`, and capability `sandbox`) is strictly
  additive within major 1 (`yori-schema check` against `v0.2.6`). Older clients
  ignoring unknown protobuf fields continue to speak major 1 with a `0.2.7+`
  daemon; a `0.2.7+` client talking to an older daemon sees capability `sandbox`
  absent, receives `Error::Unsupported`, and retries automatically on reconnect
  after daemon upgrade.
- **Rust crate evolution (`0.2.7`):** Following prior `0.2.x` joint releases
  (`0.2.2`–`0.2.6`), adding `is_sandbox` to `MachineInfo` / `Machine` and the
  `Sandbox` message variants ships in lockstep across `yori-proto`, `yori-net`,
  `yori-client`, `yori-daemon`, and `yori` at `0.2.7`. `yori` pins the `0.2.7`
  crates in `Cargo.toml` / `Cargo.lock` once `yori-daemon` `0.2.7` publishes.
