# Design: Daemon-Owned Sandboxes with Stock Base Image

Status: **Draft (Rev 2 — addressing Codex review)** (2026-12-31)

Move local and remote VM sandbox management out of `yori-app` into `yori-daemon`,
and replace the custom 1.6 GB GitHub-built `rootfs.img` workflow with a verified
upstream Debian cloud image plus a host-generated read-only bootstrap payload disk.

---

## Goals & Scope

1. **Sandbox any owned machine, not just "This Mac".** Any host running `yori`
   (macOS, Linux dev box, headless Mac Mini, or a remote server controlled from
   macOS/Windows/Linux) supervises its sandbox through `yori-daemon`, exposed
   uniformly via `yori-client`, `yori-app`, and `yori sandbox ...`.
2. **Respect D27 (the daemon decides; the app asks).** `yori-daemon` owns VM
   lifecycle, durable state, trust/revocation, image verification, and structured
   facts. `yori-app` becomes a pure UI with no local VM polling or supervisor
   ownership.
3. **Retire custom 1.6 GB image builds.** Replace the custom Debian `rootfs.img`
   CI build and separate signing approval with a pinned, compressed upstream Debian
   cloud image (~200 MB `.tar.xz`) and a host-generated per-boot read-only
   payload disk carrying the bootstrap scripts and verified `yori` binary.
4. **Non-breaking migration for v0.2.x users.** Existing v0.2.x Mac Sandbox
   installations keep working across daemon ownership migration and only move to
   UEFI cloud disks via an explicit, reversible migration path.

*(Per P3.4, implementation splits under a locked gate into focused sub-designs:
(a) daemon ownership & legacy migration, (b) stock UEFI image & payload disk,
(c) Linux KVM provider & shared filtered NAT, and (d) `yori-net` remote sandbox
tunnel. This document sets the unifying contract across all four.)*

---

## Promises

1. **Host-authoritative trust & proof of possession.** The host daemon never
   places its private `device.key` inside the VM. A guest's reported public key
   is treated only as a candidate: the host parses it as `yori_net::PublicKey`
   and completes an authenticated QUIC/TLS handshake over the supervisor-bound
   transport proving key possession before enrolling the sandbox or publishing
   `Running`. The sandbox key is never granted ownership of the host.
2. **Live owner revocation.** Remote sandbox access is a delegation of *current*
   host ownership. Revoking an owner on the host immediately closes their active
   sandbox tunnels, cancels pending operations, prevents reconnection, and
   reconciles managed guest grants before the revocation completes.
3. **Fail-closed network isolation.** Default `internet` mode enforces a shared
   destination policy at connection time across IPv4, IPv6, IPv4-mapped IPv6,
   direct IPs, active host subnets, VPN routes, loopback, RFC1918, CGNAT,
   link-local/metadata, and DNS rebinding answers — updating dynamically on host
   network changes and failing closed on interface discovery failure. Invalid or
   unreadable config fails closed to `offline` (no virtual NIC: `-nic none` on
   QEMU, empty `networkDevices` on macOS). Linux `internet` mode is not exposed
   until it passes the same isolation suite as macOS.
4. **Minimal host attack surface.** Bootstrap uses a tiny per-boot read-only
   payload disk mounted by label — **no mandatory VirtioFS** when the user has
   no host folder mounts. On Linux, per-VM `virtio-serial` private Unix sockets
   replace host-wide `vhost-vsock` CIDs.
5. **Verified binary staging & zero-rebuild bootstrap updates.**
   - Guest bootstrap scripts are embedded in `yori-daemon` and packed into the
     fresh read-only payload disk on every boot.
   - On Linux hosts (same OS & arch): `yori-daemon` stages its verified private
     build copy from `holder/builds.rs` (checked architecture and digest, never
     raw `current_exe()`).
   - On macOS/Windows hosts: `yori-daemon` fetches and caches the D25-verified
     `yori-linux-<arch>` release artifact (minisign + SHA-256) and reverifies
     cached bytes before staging. Unsigned dev overrides are restricted to
     explicit development mode.
   - Inside the guest, `yori` runs from `/home/yori/.local/bin/yori` (`yori:yori`,
     symlinked from `/usr/local/bin/yori`). Note: host verification authenticates
     staged bytes; a guest with `sudo` can modify its own software, so host
     trust never relies on guest software integrity.
6. **Pristine reset.** `ResetDisk` always clones from the pristine, verified
   upstream base image — never from a user-booted or previously enrolled disk.
7. **Crash-consistent lifecycle & clean handover.** Durable generation
   directories, written lifecycle intents, exclusive supervisor locks, and
   integration with daemon sealing/handover ensure that crashes, duplicate
   starts, or in-place `yori restart` never spawn two VMs on one disk or lose
   user data.
8. **Owner-only access everywhere.** `SandboxGet`, subscriptions, progress,
   mutations, mounts, cloning, and remote tunneling all require
   `conn.grant.owns_machine()`.
9. **Safe app classification.** `yori-client` exposes synchronous machine
   classification (including `is_sandbox`, local and remote) so `yori-app`
   preserves restrictive OSC 52 clipboard and targeting behavior from the first
   frame.

---

## Stock Base Image, Payload Disk & Boot Architecture

### 1. Upstream Base Image (Compressed, Dated, Verified)
- Pin a **dated** upstream Debian Bookworm (or Trixie once arm64 UEFI boot is
  verified) cloud `.tar.xz` artifact (~198 MB arm64 / ~211 MB amd64 compressed;
  ~3.0 GB sparse raw) by `(url, release_date, archive_sha256, disk_sha256)`.
- Select between `generic` and `genericcloud` by hardware boot testing (verifying
  virtio-blk, virtio-net, virtio-console/serial, virtiofs, vsock, and UEFI
  fallback bootloader on both arm64 and amd64).
- Download `.tar.xz` to a private staging directory, verify `archive_sha256`,
  extract only the expected regular disk member with a strict expanded-size cap
  preserving sparsity, verify `disk_sha256`, `fsync` file + parent directory, and
  publish into an immutable version directory before flipping the active pointer.

### 2. Per-Boot Read-Only Payload Disk (No Mandatory VirtioFS)
- On every VM start, the host daemon builds a small (~30–50 MB) read-only FAT32
  or ISO9660 image (`payload.img`, label `YORI_SEED`, attached as a read-only
  `virtio-blk` device) containing:
  - `yori-sandbox-bootstrap` + transport bridge module
  - `sandbox-config.json` (hostname, network mode, rosetta, mount names,
    expected generation, managed owner public keys)
  - `yori` (verified Linux binary matching guest arch)
  - `payload-manifest.json` (schema version + SHA-256 of payload files)
- On first boot of a `uefi-cloud` disk, a read-only NoCloud `cidata.img`
  (label `CIDATA`, with a per-generation `instance-id`) provisions:
  1. Explicit first-boot network policy (disabling unwanted fallback DHCP when
     `offline` or `internet` static addressing is configured).
  2. User `yori` (passwordless `sudo` inside the guest, `/home/yori/projects`).
  3. One persistent systemd unit `yori-sandbox.service` (independent of
     `network-online.target`), enabled and started immediately during initial
     provisioning.
- On **every boot**, `yori-sandbox.service` mounts `LABEL=YORI_SEED` read-only at
  `/mnt/yori-seed` (failing closed if missing), runs partition-aware root
  expansion (`growpart` + `resize2fs` on the root partition, not bare `/dev/vda`),
  applies network/rosetta/optional `/workspace` mounts, reconciles
  `/home/yori/.local/bin/yori` and managed owner grants, starts guest `yori`,
  and brings up the host transport bridge.
- **Host folder mounts (`mounts[]`):** VirtioFS (`VZDirectorySharingDeviceConfiguration`
  on macOS, `virtiofsd` on Linux) is attached **only** when `mounts` is non-empty.
  Copying (`CloneProject`) is the default project workflow; persistent writable
  mounts require explicit owner confirmation.

### 3. Platform Providers
- **macOS (`Virtualization.framework` via `yori-vm`):**
  - Supports both `legacy-direct-boot` (`VZLinuxBootLoader`, for existing v0.2.x
    disks) and `uefi-cloud` (`VZEFIBootLoader` + persisted `efi-nvram.bin` +
    persisted `machine-id.bin` for `VZGenericMachineIdentifier`).
  - Uses existing per-VM `VZVirtioSocketDevice` (ports 4710/4711) and
    `LanFilterNet` + `TcpNat`.
  - Ships as a versioned, signed release artifact with
    `com.apple.security.virtualization` tracked beside `YORI_HOME/builds/<build>/`
    and inside `Yori.app/Contents/MacOS/yori-vm`, so in-place daemon handovers
    always locate a matching helper.
- **Linux (`KVM` via supervisor + QEMU):**
  - Dedicated Linux supervisor process manages QEMU, QMP shutdown, exclusive
    disk lock, optional `virtiofsd`, and transport bridging.
  - Firmware specified per arch: OVMF (`x86_64`) and AAVMF (`qemu-efi-aarch64`
    for `aarch64`), with immutable code flash and per-instance variable flash.
  - Host↔guest transport: two per-VM `virtio-serial` (`virtserialport`) channels
    backed by private `0600` Unix sockets (`quic.sock`, `ctrl.sock`) — no
    host-wide `vhost-vsock` CID conflicts or ambient vsock exposure.
  - Networking: `-nic none` for `offline`; shared Rust destination-filtering
    userspace NAT for `internet` (must pass full macOS isolation matrix before
    being enabled).
  - Probes `/dev/kvm`, QEMU, firmware, and optional `virtiofsd` independently
    and reports structured missing prerequisites.

---

## State

All durable sandbox state lives under `YORI_HOME/sandbox/` (mode `0700`), owned
exclusively by `yori-daemon`. UI-only preferences (`visibility: Both | SandboxOnly`)
stay in `yori-app`'s `window-state.json`.

- `YORI_HOME/sandbox/config.toml` (`0600`, versioned) — desired `SandboxConfig`
  (`enabled`, `name`, `network`, `cpus`, `memory_mib`, `disk_gib`, `rosetta`,
  `mounts[]`), validated identically on disk load, RPC mutation, and launch.
- `YORI_HOME/sandbox/images/<arch>/<pin-id>/` — immutable verified base image
  directory + `active.json` pointer (never deletes the previous verified base
  before publishing the new one).
- `YORI_HOME/sandbox/cache/yori-linux-<arch>-<version>` — cached D25-verified
  Linux daemon binary (non-Linux hosts), reverified by SHA-256 before staging.
- `YORI_HOME/sandbox/instances/default/` — per-instance container:
  - `active.json` (`0600`, atomic + parent-dir `fsync`): `{ schema, active_gen,
    format: "legacy-direct-boot" | "uefi-cloud", intent: None | Starting(gen) |
    Resetting(old_gen) | Migrating(from, to) }`
  - `gen-<N>/` (immutable generation directory):
    - `disk.img` (writable VM disk)
    - `efi-nvram.bin`, `machine-id.bin` (`uefi-cloud` only)
    - `cidata.img`, `payload.img` (read-only)
    - `identity.json` (`0600`, `{ generation, public_key: yori_net::PublicKey,
      fingerprint, enrolled_at }` — missing/corrupt on an existing generation
      yields `IdentityMismatch` / `RecoveryRequired`, never silent re-enrollment)
    - `vm.lock` (exclusive supervisor lifetime `flock`), `vm.sock` (`0600`),
      `launch.json`, `console.log` (4 MiB rotation, 1 backup)
- **Legacy v0.2.x discovery & migration:** On first start after upgrade, the
  daemon checks legacy `YORI_CONFIG_HOME/sandbox.toml` and
  `YORI_APP_HOME/sandbox/default/`. If present (or if a legacy `yori-vm`
  supervisor holds `vm.lock`), it adopts the running supervisor and imports
  config/identity as `format: "legacy-direct-boot"` without touching user files.
  Upgrading a legacy disk to `uefi-cloud` is an explicit owner action that
  creates `gen-(N+1)`, copies projects, verifies boot + identity, and keeps
  `gen-N` intact until accepted.
- **Bounds:** `MAX_MOUNTS = 32`, `MAX_CLONE_BYTES = 2 GiB` (enforced during both
  archive creation and extraction, including expanded size), `console.log <= 4 MiB`,
  control line `<= 64 KiB`, bounded operation queue, bounded download/extraction
  size and timeouts.

---

## Lifecycle States

```text
Off -> Preparing -> Booting -> Authenticating -> Running -> Stopping -> Off

Exceptional / recovery states:
  Unsupported(missing_prerequisites[])
  MigrationRequired(legacy_format)
  IdentityMismatch(detail)
  SupervisorUnreachable
  RecoveryRequired(pending_intent)
```

`Running` is published **only** after the expected supervisor holds `vm.lock`,
the guest has reported its candidate key, the host has completed an authenticated
QUIC/TLS handshake against that exact `yori_net::PublicKey`, and pairing is
recorded under the daemon's trust lock.

---

## Messages (`yori/client/m1/sandbox.proto`)

Gated by two advertised capabilities in `m1` capability negotiation (per
`docs/protocol.md`): `sandbox` (lifecycle management) and `sandbox_tunnel`
(remote sandbox transport). Older peers receive `Unsupported` and never receive
unadvertised events.

All messages carry **structured facts** (enums, counts, IDs, versions — never
pre-formatted UI wording, per D27) and integrate with the daemon's sequenced
snapshot / epoch / `Missed` resubscription model:

- **Owner-only requests (`conn.grant.owns_machine()`):**
  - `SandboxGet { id }` → `SandboxSnapshot` (supported recipe, missing
    prerequisites, configured vs effective policy, restart_needed, lifecycle
    phase, active operation ID + progress counters, verified `PublicKey` +
    fingerprint, instance format/generation, structured failure/problems)
  - `SandboxSaveConfig { id, config }` → `SandboxSnapshot`
  - `SandboxAction { id, action: Start | Stop | Restart | ResetDisk | RepairImage | MigrateToUefi }`
    → `SandboxAccepted { operation_id }` (duplicate identical in-flight action
    returns the active `operation_id`; conflicting action is refused with
    structured `Busy`; final durable outcome is recorded on `SandboxSnapshot` so
    reconnecting clients always recover it)
  - `SandboxAddMount { id, host_path }` / `SandboxRemoveMount { id, guest_name }`
    → `SandboxSnapshot` (explicitly reports `restart_needed` when VM is running)
  - `SandboxCloneProject { id, host_path, project_name? }` → `SandboxCloned { guest_path, method }`
    (`host_path` always refers to the target host daemon's filesystem)
  - `SandboxOpenTunnel { id, generation }` → opens an authenticated owner tunnel
    bound to that exact `(sandbox, generation)` (see Remote Transport below).
- **Sequenced daemon updates (owner subscribers only):**
  - `SandboxChanged { seq, snapshot }`
  - `SandboxProgress { seq, operation_id, stage: DownloadingImage | VerifyingImage | ExtractingImage | DownloadingBinary | Booting | Authenticating | Cloning, done_bytes?, total_bytes? }`
- **Machine metadata (`machines.proto`):**
  - `Machine` includes structured `sandbox_of: Option<MachineId>` / `is_sandbox`
    classification so `yori-client` and `yori-app` enforce restrictive sandbox
    clipboard/targeting synchronously on startup, for both local and remote
    sandboxes.

---

## Remote Sandbox Transport (`yori-net`)

Designed as a dedicated `yori-net` feature (not raw 1:1 QUIC DATAGRAM, which
cannot carry 1,200-byte inner QUIC Initial packets over 1,200-byte D34 relay
paths):

- Over the authenticated owner connection to host daemon `H`, the client opens a
  bidirectional framed tunnel stream (`SandboxOpenTunnel { generation }`),
  carrying length-prefixed inner QUIC packets (max 65,507 B) with flow control
  and backpressure.
- `H` forwards frames strictly between that authenticated owner stream and the
  verified sandbox's supervisor transport (no arbitrary host UDP targets, no
  direct-path LAN probing).
- Inner TLS/QUIC remains end-to-end encrypted to the sandbox's verified
  `yori_net::PublicKey` (`H` does not terminate inner TLS during normal
  operation; note that as hypervisor host, `H` is still in the TCB).
- **Live revocation & managed grants:**
  - `H` checks the owner's live transport grant on tunnel open and immediately
    aborts all active tunnels if that owner is revoked on `H`.
  - Guest trust stores host-managed owner grants separately from user-added
    grants; on boot and on host owner add/remove, `H` pushes an explicit
    `reconcile_owners` control command so stale owner keys are removed
    immediately (never lingering across restarts).
- Local clients on `H` continue connecting directly over loopback
  `127.0.0.1:<port>` with zero tunnel hop.

---

## Transitions (Key Durable Flows)

1. **Start:** Validate config → write `intent = Starting(gen)` + `fsync` → ensure
   verified base image & verified Linux `yori` binary → create `gen` dir if new
   (CoW clone + `efi-nvram.bin` + `machine-id.bin` + `cidata.img`) → build fresh
   read-only `payload.img` → spawn supervisor holding exclusive `vm.lock` →
   await `ready` candidate key → parse `yori_net::PublicKey` & complete
   authenticated QUIC/TLS handshake → under daemon trust lock, verify unclaimed
   or matching `identity.json` → atomically persist `identity.json` (if new) →
   pair sandbox in `machines.json` → clear `intent`, emit `SandboxChanged(Running)`.
2. **ResetDisk:** Write `intent = Resetting(old_gen)` + `fsync` → stop
   supervisor and confirm `vm.lock` released → forget old sandbox pairing &
   revoke active tunnels → remove `gen-old` → write `active_gen = None, intent = None`
   + `fsync` → emit `SandboxChanged(Off)`. Next `Start` creates `gen-(N+1)` from
   the pristine verified base image.
3. **Daemon handover (`yori restart`):** Before sealing, fence new sandbox
   mutations and either drain fast ops or record durable `intent`; successor
   reads `active.json`, adopts the live supervisor via `vm.sock`/`vm.lock` if
   running, or deterministically completes/rolls back any pending `intent`. If
   handover fails after sealing, the original daemon un-fences and resumes safely.
4. **RepairImage:** Re-downloads and verifies the pinned base image into a fresh
   immutable image directory and flips `active.json` atomically; leaves existing
   instance `disk.img` untouched.

---

## How It Fails

- **Crash at any durable write:** `active.json` + `intent` + parent-dir `fsync`
  make startup recovery deterministic: incomplete `Starting` cleans up partial
  temp files or adopts a live `vm.lock`; incomplete `Resetting` finishes
  forgetting/deleting `old_gen` before clearing intent; incomplete image download
  leaves the previous verified image active.
- **Stale socket / PID reuse:** Supervisor identity is anchored by an exclusive
  `flock` on `vm.lock` plus an authenticated probe on `vm.sock` (protocol
  version + generation). If `vm.lock` is held but `vm.sock` is unreachable,
  daemon reports `SupervisorUnreachable` and refuses to spawn a second VM.
- **Guest identity spoofing or corruption:** Unauthenticated `ready` never
  enrolls; handshake failure against the candidate key fails boot; missing or
  corrupt `identity.json` on an existing generation enters `IdentityMismatch` /
  `RecoveryRequired` instead of auto-enrolling a new key.
- **Partial clone or hostile guest:** Partial archive stream closes and resets
  the control channel; clone archive size and extracted size are bounded during
  streaming; control lines capped at 64 KiB; `console.log` rotated at 4 MiB;
  clock sync suppressed while a clone is pending.
- **Host network / VPN change:** Host network monitor refreshes blocked subnets
  and tears down or blocks flows to newly private ranges; failed interface
  discovery fails closed.
- **Disk full / permission / missing firmware:** Surfaced as structured failure
  reasons without destroying existing `disk.img` or previous base image.
- **Older client / daemon / supervisor:** Capability gating withholds unsupported
  controls cleanly; existing terminals remain unaffected.

---

## Rollout Order

1. **Phase 1 — Daemon ownership & legacy migration:** Move `crates/sandbox` and
   `yori-vm` into `yori-daemon` behind `sandbox` capability and `m1/sandbox.proto`,
   keeping the existing `legacy-direct-boot` Mac format. Prove supervisor
   adoption, identity authentication, handover fencing, clipboard safety, and
   `yori sandbox` CLI.
2. **Phase 2 — Stock UEFI image + read-only payload disk:** Add `uefi-cloud`
   provider (`VZEFIBootLoader` + `VZGenericMachineIdentifier` + compressed Debian
   `.tar.xz` + NoCloud `cidata` + per-boot `payload.img`) alongside
   `legacy-direct-boot` with real-hardware boot proof and explicit migration.
3. **Phase 3 — Linux KVM provider & shared filtered NAT:** Implement Linux
   supervisor (QEMU + OVMF/AAVMF + `virtio-serial` Unix sockets + `-nic none`
   `offline` first), then shared Rust destination-filtering NAT for `internet`
   mode, then optional `virtiofsd` mounts.
4. **Phase 4 — Remote sandbox transport (`yori-net`):** Add framed owner tunnel
   supporting 1,200-byte relay paths, live revocation, managed guest grant
   reconciliation, and remote CLI/app management.
5. **Phase 5 — Retire legacy format:** Remove `sandbox-image.yml` and legacy
   direct-boot code only after migration and recovery are verified.

---

## Acceptance Tests Required

- Upgrade a populated v0.2.x Mac sandbox (both stopped and live-running):
  projects, config, mounts, and identity preserved; exactly one supervisor owns
  `disk.img`.
- First boot and subsequent boots in `offline` mode (`-nic none` / no NIC) with
  cached artifacts: guest reaches `Running` with zero network dependency.
- Reset after guest key/filesystem modification: fresh identity, pristine base,
  old guest trust rejected.
- Corrupt or tampered cached binary/image: rejected before staging/boot.
- Guest reports an already-claimed or spoofed key: refused before enrollment.
- Revoke remote owner during active terminal + clone: tunnels close immediately
  and reconnection is rejected.
- Remote sandbox over a 1,200-byte D34 relay path: handshake and interactive
  terminal succeed.
- Host network/VPN change during active guest traffic: LAN isolation holds.
- Daemon killed at every durable write and failed handover after sealing:
  deterministic recovery without duplicate VMs or unintended resets.
- Mixed older/newer client, daemon, supervisor, and guest versions: graceful
  capability gating.

---

## Owner Decisions (Locked 2026-12-31)

1. **Remote sandbox trust model (P1.2):** Host enforces live owner revocation on
   tunnels AND reconciles a separate set of host-managed owner grants in the
   guest so inner QUIC stays end-to-end encrypted to the sandbox key.
2. **Sandbox cardinality:** One default sandbox per host (`instances/default/`),
   with optional `sandbox_id` reserved in the protocol for multi-sandbox later.
3. **Dev tools in stock Debian cloud image:** Keep the stock image pristine;
   install optional dev packages (`git`, `ripgrep`, `jq`, `build-essential`)
   lazily inside the running VM when online, never snapshotting a user disk for
   reset.
4. **Linux KVM hypervisor dependency:** Standard system `qemu-system-<arch>` +
   OVMF/AAVMF + optional `virtiofsd` (when mounts are configured), probed with
   clear structured prerequisites.

---

## Review

Reviewed by Codex (`gpt-6.3-astra`) on 2026-12-31 — full initial review saved in
[sandbox-review.md](sandbox-review.md). Rev 2 incorporates all 8 P1, 8 P2, and
4 P3 findings: read-only per-boot payload disk (dropping mandatory VirtioFS),
per-VM Linux `virtio-serial` sockets, proof-of-possession QUIC handshake before
enrollment, live revocation + managed grant reconciliation, framed `yori-net`
tunnel for 1,200-byte relay paths, shared Rust Linux isolation policy, pristine
reset, crash-consistent generation/intent state, capability negotiation, and the
5-phase migration-first rollout order.
