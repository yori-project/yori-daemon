# Design review — Daemon-owned sandboxes

**Verdict: Request changes before implementation.**

Moving sandbox authority into `yori-daemon` is the right architectural decision under D27. Replacing the custom guest image with a verified upstream distribution is also a sound direction. The draft needs substantial revision around identity, isolation, migration and lifecycle guarantees before those promises are credible.

I found **eight P1 issues**, including three that could compromise the intended security boundary and two that could prevent existing users from accessing their sandbox.

I reviewed the requested documents, the current Rust, Swift and Python sandbox implementation, the app's sandbox integration, and relevant daemon networking, trust, release and handover code. Line references below refer to [sandbox.md](docs/designs/sandbox.md) unless otherwise indicated.

| Priority | Meaning | Count |
|---|---|---:|
| P1 | Security, data preservation, or fundamental feasibility blocker | 8 |
| P2 | Significant correctness, compatibility, or operational defect | 8 |
| P3 | Maintainability, scope, or specification improvement | 4 |

## P1 — Resolve before implementation

### P1.1 — Existing Mac sandbox disks cannot boot through the proposed EFI path

**Lines 75–83, 118–136, 239–246**

The current implementation builds a fundamentally different disk format.

- `guest/build-image.sh:83–88` creates a bare ext4 filesystem using `mke2fs`.
- `VmRunner.swift:39–42` supplies an external kernel and initrd, explicitly booting `root=/dev/vda` with a custom PID 1.
- `src/image.rs:203–220` reuses an existing `disk.img` without examining its boot format.

An existing v0.2.x disk contains no EFI system partition, partition table or installed EFI bootloader. Changing the bootloader will leave that disk unbootable.

The proposed state relocation creates a second migration problem. Existing users have:

| Existing state | Proposed state |
|---|---|
| `YORI_CONFIG_HOME/sandbox.toml` | `YORI_HOME/sandbox/config.toml` |
| `YORI_APP_HOME/sandbox/default/disk.img` | `YORI_HOME/sandbox/default/disk.img` |
| App-owned `state.json` and supervisor | Daemon-owned identity and supervisor |
| `visibility` in sandbox configuration | App window preferences |

An upgrade that looks only in the new location could present an empty sandbox while the user's projects remain stranded in the old one.

**Recommendation**

Introduce an explicit versioned instance format, distinguishing `legacy-direct-boot` and `uefi-cloud`.

- Preserve the legacy boot path and its signed artifacts for existing instances.
- Migrate ownership independently of disk conversion.
- Detect and adopt a running legacy supervisor before creating another VM.
- Offer an explicit migration into a fresh EFI disk, with project transfer and rollback.
- Preserve the old disk until the new instance has booted, data transfer has succeeded and the owner has accepted the migration.
- Preserve network policy, mounts and visibility. Never silently replace a missing or unreadable legacy configuration with internet-enabled defaults.

Do not retire the old image distribution in Phase 1 while supported installations still depend on its kernel and initrd.

### P1.2 — The proposed owner-trust model does not support revocation

**Lines 27–30, 101–105, 168–172**

Shipping every host owner key into the guest on boot creates a second, independently persistent authorization database.

Consider this sequence.

1. Device A owns `dev`.
2. `dev` boots its sandbox and installs A as a guest owner.
3. A is removed from `dev`.
4. The guest continues trusting A indefinitely.

The existing guest bootstrap calls `yori trust add` for one key. It does not reconcile deleted keys. Even restarting the VM would leave stale trust entries if this implementation were extended by simply adding more keys.

This conflicts with [sharing-and-security.md, lines 123–145](docs/sharing-and-security.md#how-a-connection-gets-a-role) and [protocol.md, lines 3153–3178](docs/protocol.md), which require trust changes to affect live connections before the removal is answered.

There is also a reversed case. A newly paired owner cannot reach an already running sandbox until something updates guest trust.

**Recommendation**

Define sandbox access as an explicit delegation of *current host ownership*.

- The host authorizes every new tunnel against the live transport grant.
- Revocation closes that device's active tunnels, cancels pending access and prevents reconnection.
- If guest-side device grants remain necessary for end-to-end QUIC, maintain a separately identifiable set of managed grants with an explicit reconciliation protocol.
- Define behavior for host key replacement, guest key replacement, offline owners and stale guest trust.
- Never grant the sandbox's key ownership of the host.

One simpler alternative is to seed only the host's public key and use host-mediated guest sessions. That changes the end-to-end identity guarantee, so it deserves an explicit owner decision.

### P1.3 — `ready` is an assertion, not proof of guest identity

**Lines 27–30, 197–203, 222–226**

The existing implementation accepts a JSON `ready` message containing a public key and fingerprint.

`VsockControl.swift` stores those values. The app's `bridge/sandbox/identity.rs` derives a fingerprint, checks for existing claims and persists the identity. `src/macos.rs:339–357` compares the reported key again before cloning.

None of these steps proves that the running guest daemon holds the corresponding private key.

`ensure_key_unclaimed` also checks the host and previously dialed machines, without accounting for all trusted devices and members. Its separate lookup and registration operations introduce a race.

Yori already has the correct primitive in [D22](docs/decisions.md) and `crates/net/src/key.rs`: a validated full public key and a TLS handshake proving possession. The 64-bit fingerprint is a display label.

**Recommendation**

1. Accept the guest's reported key as a candidate.
2. Parse it through `yori_net::PublicKey`.
3. Establish an authenticated guest connection over the supervisor-bound transport, expecting that exact key.
4. Check and register it under the daemon's existing trust-change serialization.
5. Persist the full key and instance generation.
6. Publish `Running` only after authentication succeeds.

For an existing instance, missing, unreadable or inconsistent identity state must produce an explicit recovery state. The current `load_persisted_identity()` collapses all three into `None`, which is unsafe for automatic enrollment.

First enrollment is still trust on first use anchored in the locally created VM. Document that limit. A compromised guest can control its own identity and software.

### P1.4 — The remote QUIC tunnel is incomplete and has a concrete MTU problem

**Lines 164–182, 272–278**

The proposal assumes the existing authenticated owner connection can transparently carry another QUIC connection.

The current transport has constraints that make this more involved.

- `crates/net/src/quic.rs:235–245` disables incoming datagrams on ordinary non-moving dialer connections.
- `crates/net/src/quic/through.rs:84–93` fixes relayed connections to the relay packet limit.
- D34 specifies 1,200-byte packets on relay paths.
- An inner QUIC Initial requires a UDP payload of at least 1,200 bytes. The outer QUIC packet needs additional framing and authentication overhead. QUIC DATAGRAM frames cannot themselves be fragmented.

Consequently, a simple one-inner-packet-per-outer-datagram design cannot work over every supported Yori relay path. See [RFC 9000 §14](https://www.rfc-editor.org/rfc/rfc9000.html#section-14) and [RFC 9221 §5](https://www.rfc-editor.org/rfc/rfc9221.html#section-5).

There is also no defined mechanism for the remote client to obtain and pin the guest's full key, discover its route, separate simultaneous clients, or recover after host handover.

**Recommendation**

Design this as a distinct transport feature in `yori-net`, with `yori-client` owning discovery, dialing and reconnection.

Specify:

- An authenticated, owner-only tunnel opening operation.
- A destination bound to one verified sandbox instance and generation.
- Explicit packet framing, flow IDs, maximum sizes and backpressure.
- A transport capable of carrying 1,200-byte inner packets on minimum-MTU outer paths.
- Live revocation, idle cleanup, reconnection and handover.
- No arbitrary host UDP destinations or direct-path discovery for an isolated sandbox.

A dedicated, framed stream is a reasonable candidate to evaluate alongside datagrams with bounded fragmentation. Measure interactive latency under loss before choosing.

The host's privileged access to the VM also means end-to-end TLS cannot protect the guest from a malicious hypervisor. State that the host does not terminate the inner TLS session during normal operation.

### P1.5 — Linux `internet` isolation has no enforcement design

**Lines 31–34, 80–83, 222–226**

“Filtered userspace NAT / pasta” does not specify a security mechanism equivalent to the current Mac implementation.

QEMU user networking ordinarily provides guest access to host-side services. `passt` translates guest traffic into host sockets, while `pasta` primarily targets network namespaces. These mechanisms have gateway, DNS, IPv6 and forwarding behavior that must be explicitly controlled. See [QEMU networking](https://www.qemu.org/docs/master/system/devices/net.html) and the [passt documentation](https://passt.top/builds/latest/web/passt.1.html).

The existing Mac implementation contains substantial policy and enforcement logic in `IpFilter.swift`, `LanFilterNet.swift` and `TcpNat.swift`. Moving it unchanged leaves Linux without equivalent guarantees.

**Recommendation**

Specify a common destination policy with platform-specific enforcement, preferably using one shared Rust networking implementation where practical.

The policy must cover:

- Actual destination addresses at connection time, including direct-IP traffic.
- Host addresses, connected subnets, VPN routes, metadata services and special-purpose ranges.
- IPv6 and IPv4-mapped addresses.
- DNS forwarding, gateway aliases and unsolicited inbound traffic.
- Existing flows when the host changes networks.
- Failure of interface discovery or policy installation.

`offline` must explicitly configure QEMU with `-nic none`. Omitting networking arguments can create a default NIC. [QEMU documents that default](https://www.qemu.org/docs/master/system/invocation.html).

Do not expose Linux `internet` mode until the enforcement mechanism passes the same isolation scenarios as macOS.

### P1.6 — Linux vhost-vsock introduces a different host security boundary

**Lines 80–83, 104–105, 222–226**

The Mac helper registers listeners on a particular `VZVirtioSocketDevice`. Linux KVM's host AF_VSOCK interface has different semantics.

Linux addresses endpoints by CID and port, independently of guest IP networking. The current guest connects to host CID 2 on fixed ports 4710 and 4711. Reusing that scheme requires handling multiple Yori homes, other VMs, host listeners and CID allocation. See [vsock(7)](https://man7.org/linux/man-pages/man7/vsock.7.html).

An offline guest with a vsock device still has a host communication channel. Removing its NIC does not establish the entire isolation promise.

**Recommendation**

For Linux, evaluate **dedicated virtio-serial channels backed by private Unix sockets** for control and the framed QUIC bridge. QEMU supports this model through `virtserialport` and socket character devices. [QEMU's documentation provides an example](https://www.qemu.org/docs/master/devel/migration/CPR.html).

That would provide per-VM endpoints and eliminate the need for host-wide vsock port allocation.

If retaining vhost-vsock, specify CID ownership, peer verification, endpoint allocation, simultaneous VM handling, stale CID reuse and the residual exposure of unrelated host vsock services.

### P1.7 — Prepared disk snapshots risk duplicating identity and restoring compromised state

**Lines 107–114, 260–265**

The recommended option snapshots a disk after bootstrap. By that point it may contain:

- The guest's `device.key` and trust store.
- SSH host keys and system machine ID.
- Cloud-init's instance cache.
- Yori session state and owner-specific configuration.
- User modifications or software installed from the network.

Resetting from such a disk could resurrect a previously forgotten identity or restore the state that motivated the reset.

Cloud-init explicitly uses instance identity to distinguish initial provisioning from subsequent boots. Its image preparation guidance includes clearing instance-specific state. See [NoCloud](https://docs.cloud-init.io/en/22.4.2/topics/datasources/nocloud.html) and [cloud-init clean](https://docs.cloud-init.io/en/25.2/reference/cli.html#clean).

**Recommendation**

Use the pristine, verified upstream image as the reset source.

If prepared images become necessary, build them through a separate controlled preparation process before owner enrollment, user workloads and project mounts. Require a clean shutdown, removal of instance-specific identities and a recorded preparation manifest.

Never promote a normal user's running sandbox disk into a trusted reset image.

### P1.8 — The disk, trust and supervisor lifecycle is not crash-consistent

**Lines 195–221**

Atomic file replacement does not make several independent operations transactional.

Examples left unresolved:

| Interruption | Possible outcome |
|---|---|
| After forgetting the pairing, before deleting the disk | Old guest returns with an identity the host intended to remove |
| After deleting the disk, before deleting identity | Fresh guest rejected against the old key |
| During seed replacement | Supervisor boots with mixed configuration and bootstrap versions |
| During launch before supervisor lock acquisition | Another launch races for the same disk |
| During an in-flight operation at handover | Old daemon continues writing after the successor starts |
| During image publication | Last verified base disappears before its replacement is published |

The last failure already exists in `src/download.rs:178–188`, which removes the destination before renaming the staging directory. `src/config.rs:343–376` syncs the temporary file without syncing its parent directory.

**Recommendation**

Persist a versioned instance generation and lifecycle intent. Use immutable generation directories and an atomically published active-generation record.

For reset, durably record the reset intent, stop and confirm the supervisor's exit, retire the old identity and generation, then publish the new empty state. Recovery must finish or roll back that operation deterministically.

The supervisor must hold an exclusive lifetime lock. The daemon must distinguish a missing supervisor from an unreachable or incompatible one. Never start another VM against a disk whose ownership is uncertain.

Integrate sandbox operations into the existing sealing and failed-handover recovery model in [architecture.md](docs/architecture.md), including fencing late worker completions.

---

## P2 — Significant design corrections

### P2.1 — The upstream image size assumption is wrong

**Lines 65–73**

The [Debian Bookworm image directory](https://cloudfront.debian.net/cdimage/cloud/bookworm/latest/) currently lists:

| Architecture | Raw image | Compressed `.tar.xz` |
|---|---:|---:|
| amd64 | 3.0G | 211M |
| arm64 | 3.0G | 198M |

Downloading the proposed raw image would increase the download size relative to the current custom image.

**Recommendation:** Pin a dated upstream artifact, download the compressed archive, verify its exact digest, extract only the expected regular disk member with a strict expanded-size bound, and verify the resulting disk digest. Preserve sparsity and budget temporary disk space.

Document how new pins are authenticated against Debian's published checksums and how urgent security refreshes occur.

### P2.2 — EFI boot is plausible, but the exact platform contract is missing

**Lines 75–84**

`VZEFIBootLoader` is a reasonable choice. Apple's [Linux VM example](https://developer.apple.com/documentation/virtualization/running-gui-linux-in-a-virtual-machine-on-a-mac) persists both the EFI variable store and the generic machine identifier.

The design stores only NVRAM. It also assumes identical firmware arrangements across Linux architectures.

**Recommendation**

- Persist the Mac `VZGenericMachineIdentifier` and EFI variables per instance.
- Specify x86_64 OVMF and arm64 AAVMF firmware separately. Debian ships the latter through [qemu-efi-aarch64](https://packages.debian.org/bookworm/all/qemu-efi-aarch64/filelist).
- Keep firmware code immutable and variable storage private to the instance.
- Verify the architecture-specific EFI fallback bootloader on pristine disks.
- Verify the actual pinned kernel supports VirtioFS, the selected transport, virtio block and the intended console.
- Test cold boot, reboot, OS update, missing NVRAM and recovery.

Debian explicitly describes GenericCloud as having a reduced driver set and recommends the generic image for maximum compatibility. [Debian Cloud FAQ](https://wiki.debian.org/Cloud/).

I would select between `generic` and `genericcloud` using actual boot and device tests. The current evidence does not establish that GenericCloud is incompatible.

### P2.3 — First-boot systemd and cloud-init ordering is underspecified

**Lines 86–105**

A unit installed during cloud-init cannot retroactively order itself before a target that has already been reached.

Cloud-init also configures networking in its early stages, before ordinary user-data processing. Without explicit configuration, it may generate fallback DHCP configuration. The current guest instead assumes `eth0`, controlled kernel arguments and direct ownership of `/etc/resolv.conf`.

See [cloud-init boot stages](https://docs.cloud-init.io/en/22.4.2/topics/boot.html) and [network configuration](https://docs.cloud-init.io/en/latest/reference/network-config.html).

**Recommendation**

- Generate a stable NoCloud `instance-id` for each disk generation.
- Explicitly define first-boot network configuration and disable conflicting fallback behavior.
- Install, reload, enable and start the bootstrap unit during initial provisioning.
- Make the routine-boot unit independent of `network-online.target`.
- Define seed mount dependencies and fail if the current seed cannot be mounted.
- Use systemd-native service supervision and shutdown.
- Replace whole-device `resize2fs /dev/vda` with partition-aware root expansion and verify the resulting filesystem size.

The current Mac DHCP implementation already serves a lease. Consider using DHCP consistently for networked guests, with isolation enforced by the host.

### P2.4 — Self-staging needs a stronger artifact contract

**Lines 35–45, 127–128, 197–201**

Linux `current_exe()` is insufficient as proof that the file being copied is the intended running build. An installed executable may have been replaced, and development builds may be dynamically linked or unsuitable for Debian.

Yori already solves much of this in `crates/daemon/src/holder/builds.rs`, which maintains checked private build copies.

The proposed guest comparison also trusts a writable executable belonging to a hostile guest. A version string alone establishes neither provenance nor integrity.

**Recommendation**

- Stage Linux releases from the daemon's verified private build copy, checking the staged bytes and architecture.
- Use the D25 release contract for downloaded artifacts, including the signed program, release, architecture-specific filename and full SHA-256.
- Reverify cached artifacts before staging.
- Restrict unsigned development overrides to explicit development operation.
- Define downgrade, same-version replacement, corrupt executable and incompatible guest-version behavior.
- Verify the actual guest protocol and capabilities after boot.

The current `guest/yori-sandbox-init:72–111` unconditionally replaces an installed binary whenever a staged binary exists. Its tests explicitly expect this. Preserving newer guest versions is a new behavior requiring its own tests.

Also distinguish **verified host-staged bytes** from **verified running guest software**. A guest with passwordless sudo can replace its own software and bootstrap environment.

### P2.5 — The design conflicts with Yori's capability and event contracts

**Lines 141–162, 231–233**

Adding protobuf messages is wire-compatible, but existing Yori behavior requires capability negotiation.

[protocol.md, lines 325–345 and 441–460](docs/protocol.md) specifies that new behavior is used only when the peer advertises it. Unknown requests receive `Unsupported`, while unexpected messages can become `NotAnswered` or disrupt subscription handling.

`SandboxProgress { label }` also conflicts with D27's requirement that the daemon provide structured facts and clients own wording.

**Recommendation**

Register distinct capabilities for sandbox management and remote tunnel support. Gate requests and events in both directions.

Use structured types for:

- Phase and operation.
- Failure reason and associated values.
- Progress counters.
- Configured versus effective policy.
- Restart requirements.
- Provider availability and missing prerequisites.

Integrate changes into existing snapshot, epoch, sequence, `Missed` and resubscription behavior. Avoid a separate unsequenced event stream.

Make `SandboxGet`, subscriptions, progress and tunnel access explicitly owner-only. Add refusal tests for every operation.

### P2.6 — Mounts and cloning need a security contract of their own

**Lines 96–97, 137–139, 151–153**

A writable host mount deliberately gives the guest authority over host files. This can undermine the isolation users expect, especially for repositories containing executable hooks, build scripts and editor configuration.

The current `src/mounts.rs` canonicalizes paths and excludes Yori state, but canonicalization followed by reopening a pathname leaves a race. The current host clone implementation also invokes Git against the selected repository and creates the complete archive before applying the 2 GiB limit.

**Recommendation**

- Make copying the default project workflow.
- Require explicit authorization for persistent writable mounts.
- Preserve exclusions for daemon, app and configuration state after moving repositories.
- Bind validated filesystem objects throughout export, with appropriate platform-specific protections.
- Enforce archive limits during creation and extraction, including expanded size.
- Define handling of symlinks, special files, nested mounts and Git configuration.
- Bind every clone to the authenticated instance generation.
- Explain whether removing a mount immediately ends guest access or requires restart.

For remote commands, specify unambiguously that `host_path` belongs to the machine named by `--on`.

### P2.7 — Linux prerequisite and process supervision assumptions are incomplete

**Lines 80–83, 192–193, 266–271**

Membership in `kvm` alone does not establish that every proposed feature will work.

VirtioFS generally requires shared guest RAM, a compatible daemon, private vhost-user sockets, supported sandboxing and an appropriate UID/GID mapping. Unprivileged operation depends on the host's configuration. See [libvirt's VirtioFS documentation](https://libvirt.org/kbase/virtiofs.html).

Additionally, QEMU alone does not implement the current `yori-vm` control socket protocol.

**Recommendation**

Define a Linux supervisor responsible for QEMU, QMP, filesystem exports, transport bridging and lifecycle locks. Probe each dependency independently.

Include the following in its contract:

- `/dev/kvm` accessibility and architecture support.
- Firmware and QEMU version compatibility.
- Optional transport device requirements.
- Shared-memory support and resource limits.
- Host-enforced read-only exports and UID/GID behavior.
- Cleanup after partial startup, child failure and host shutdown.
- Service-manager behavior across daemon replacement.

Run the VMM with least privilege and explicitly declare its devices, disk formats and accessible directories. [QEMU's security guidance](https://www.qemu.org/docs/master/system/security.html) is relevant here.

### P2.8 — Packaging and update ownership will break without a coordinated release change

**Lines 184–193, 243–246**

The existing helper locator searches beside the running executable. A daemon restarted in place can execute from `YORI_HOME/builds/<build>/yori`, where no corresponding helper currently exists.

The current app's `scripts/build-dmg.sh` also references the sandbox crate's entitlement path and expects the helper inside the app archive. Removing the crate without changing this pipeline breaks packaging.

**Recommendation**

Treat the helper as a versioned, signed release artifact with an explicit installation and discovery contract covering:

- The standalone CLI installation.
- App bundles.
- In-place daemon upgrades.
- Running supervisors from older releases.
- Missing or incompatible helpers.
- Verification of the final signed helper's entitlement and identity.

Record the Swift and Python exceptions to D1, or reduce the non-Rust components to platform-specific adapters. Review external runtime and distribution choices against D11.

---

## Missing material in the design template

These omissions cut across several findings.

| Section | Required additions |
|---|---|
| **State** | Instance format and generation, image provenance, full device key, supervisor identity and version, effective policy, operation intent, migration status, managed grants, route identity, client subscription state, resource bounds and retention |
| **Messages** | Capability names, request outcomes, operation IDs, structured failures, subscription semantics, effective configuration, verified guest key, supervisor negotiation, guest bootstrap protocol, tunnel protocol and revocation |
| **Transitions** | Enrollment, adoption, restart, repair, migration, config changes while running, mount removal, clone, guest crash, host key replacement, owner addition/removal, failed handover and downgrade |
| **How it fails** | Disk-full and permission errors, interrupted publication, corrupt/newer state, stale sockets and PID reuse, unavailable firmware, missing seed, hostile control traffic, network changes, queue exhaustion, partial clone and interrupted migration |

I would also specify the following lifecycle states explicitly:

```text
Off
  → Preparing
  → Booting
  → Authenticating
  → Running
  → Stopping
  → Off

Exceptional states
  Unsupported
  MigrationRequired
  IdentityMismatch
  SupervisorUnreachable
  RecoveryRequired
```

`Running` should mean that the expected supervisor, guest identity and authenticated Yori connection have all been established.

A long-running action should have one durable outcome. Define whether `Done` means accepted or completed, how clients recover the result after disconnect, and how duplicate requests are handled.

## P3 — Scope and maintainability

### P3.1 — Preserve app safety behavior during migration

`crates/app/src/model/sandbox.rs:185–208` currently reads the persisted identity synchronously to protect sandbox targeting and OSC 52 clipboard behavior.

Moving identity behind asynchronous RPCs creates a startup interval where sandbox terminals could be misclassified.

Provide a structured machine classification through `yori-client`. Until classification is known, preserve restrictive clipboard and targeting behavior. Apply it to remote sandboxes too.

### P3.2 — Separate OS maintenance from Yori updates

A refreshed base image affects newly created disks. Existing guests continue running their installed Debian packages and kernel.

Define security maintenance, supported guest OS versions, offline patching and end-of-support behavior. Debian also documents a potential [arm64 UEFI boot problem during Bookworm-to-Trixie upgrades](https://www.debian.org/releases/stable/release-notes/issues).

`RepairImage` should clearly describe that it repairs the base cache and leaves the user's guest disk unchanged.

### P3.3 — Validate resource limits at every boundary

The existing `SandboxConfig::parse()` clamps CPU, memory and disk values, while `SandboxConfig::validate()` primarily validates names and mounts. A new RPC path can bypass parsing.

Centralize validation for loaded files, RPCs and provider launches. Bound downloads, decompression, console output, control messages, queued operations, connections, filesystem exports and host memory commitments.

### P3.4 — Establish the gate and divide the work into independently reviewable designs

I found no corresponding sandbox milestone in `docs/gates/` or task in `docs/roadmap.md`.

The current document combines a storage migration, a guest provisioning change, a daemon authority change, a Linux security boundary and a new network transport.

Give each a reviewed design under a locked gate. Add the new vocabulary to `docs/product.md` and record the lasting architecture and trust decisions.

---

## A cleaner alternative

I recommend retaining the daemon-owned architecture while simplifying guest provisioning and reducing the number of mandatory host interfaces.

| Component | Recommended design |
|---|---|
| Base image | Dated, compressed, verified Debian cloud artifact |
| Initial provisioning | Read-only NoCloud configuration disk |
| Per-boot bootstrap | Versioned read-only payload disk containing scripts, public configuration and verified Yori binary |
| Guest lifecycle | Persistent systemd unit with explicit readiness and shutdown |
| Mac transport | Existing per-VM VirtioVsock bridge |
| Linux transport | Dedicated virtio-serial channels, subject to performance testing |
| Host filesystem access | Optional VirtioFS, created only for explicit mounts |
| Reset | Fresh clone of the pristine verified base |
| Networking | Shared destination policy with verified host-side enforcement |
| Remote reachability | Purpose-built authenticated sandbox transport in `yori-net` |
| Ownership | Host daemon authorizes lifecycle and access, client crate handles dialing and subscriptions |

**The most useful simplification is eliminating mandatory VirtioFS for bootstrap.**

A small read-only payload disk, generated on each start and mounted by label, can carry the same files as `yori-seed`. This removes the need for `virtiofsd`, shared guest RAM and filesystem identity mapping when the user has no host mounts.

The NoCloud provisioning data and routine bootstrap payload can potentially share one read-only disk, provided the persistent unit explicitly reads the current payload and does not depend on cloud-init rerunning per-instance modules.

This also makes an offline sandbox with no mounts a much smaller host integration surface.

## Recommended rollout

I would change the proposed order.

1. **Daemon ownership and migration.** Preserve the existing Mac boot format and verify supervisor adoption, identity, clipboard behavior and handover.
2. **Stock-image boot provider.** Prove EFI, NoCloud, per-boot staging, upgrades and offline reset on real hardware. Introduce the new format alongside legacy instances.
3. **Linux provider and isolation.** Validate offline operation first, followed by verified network filtering and optional mounts.
4. **Remote transport.** Add authenticated tunneling with live revocation, relay compatibility and reconnect support.
5. **Legacy retirement.** Remove legacy artifacts only after a tested migration and recovery policy exists.

This sequence makes failures attributable to one architectural change at a time and preserves existing users' recovery options.

## Acceptance tests I would require

| Scenario | Required result |
|---|---|
| Upgrade a populated v0.2.x Mac sandbox | Projects, configuration and identity remain accessible |
| Upgrade while the legacy VM is running | Exactly one supervisor and one writable disk owner |
| First boot and second boot without a NIC | Guest becomes reachable without any network dependency once host artifacts are cached |
| Reset after guest identity and filesystem modification | Fresh identity, pristine system, no previous guest trust |
| Replace or corrupt a cached binary | Verification fails before staging |
| Guest reports another machine's public key | Enrollment and cloning refused |
| Revoke a remote owner during an active terminal and clone | Access ends and no new operation is admitted |
| Remote access through a relay with 1,200-byte packets | Guest handshake and interactive terminal succeed |
| Host network or VPN changes during active guest traffic | Isolation remains enforced |
| Kill the daemon at every durable lifecycle write | Deterministic recovery without duplicate launch or unintended reset |
| Fail daemon handover after sealing | Original daemon resumes safely |
| Older client, daemon, supervisor and guest combinations | Unsupported features are withheld and existing terminals remain usable |

**Verification limits:** This was a read-only design and implementation review. I checked upstream platform documentation and the available QEMU device inventory. The environment has QEMU 10.2.1 but lacks `/dev/kvm` and `/dev/vhost-vsock`, and no Mac Virtualization.framework runtime was available. I did not boot the proposed image or run the project test suite. EFI compatibility, guest provisioning and isolation therefore remain acceptance-test requirements.

**Bottom line:** Approve the daemon ownership direction. Keep the stock-image direction conditional on a hardware-backed boot proof. Return the trust delegation, migration, isolation and remote transport sections for redesign before marking this document reviewed.
