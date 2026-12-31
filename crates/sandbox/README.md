# yori-sandbox

Cross-platform sandbox machine API (`SandboxProvider`), durable generation
state, and platform-specific virtual machine recipes owned by `yori-daemon`.

## Design

- One typed configuration (`YORI_HOME/sandbox/config.toml`), monotonic instance
  generations (`instances/default/active.json` + `gen-<N>/`), and one
  `SandboxProvider` trait shared across host platforms.
- Platform recipes live at the edges:
  - **macOS (`macos`)**: Apple `Virtualization.framework` Linux ARM64 microVM
    managed by the detached `yori-vm` helper binary (`macos/Sources/`).
  - **Linux (`linux`)**: placeholder recipe for KVM (`qemu-system-*` + OVMF).
  - **Windows (`windows`)**: placeholder recipe for WSL2 / Hyper-V.

## Adding a platform recipe

1. Implement `SandboxProvider` in a new or existing OS module.
2. Wire `host_recipe()` and `host_provider()` in `src/lib.rs` for that
   `#[cfg(target_os = "...")]` target.
3. Add unit tests covering config validation, monotonic generations, seed
   staging, and lifecycle transitions without touching real user homes.
