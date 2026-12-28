<div align="center">

<a href="https://yori-project.github.io">
  <img src="https://raw.githubusercontent.com/yori-project/yori/main/crates/app/assets/icons/yori.svg" width="76" height="76" alt="Yori" />
</a>

<h1>yori-daemon</h1>

<p><strong>Keep your shells, dev servers, and AI coding agents alive on every machine — and reach them from anywhere.</strong></p>

<p>
  <a href="https://github.com/yori-project/yori/releases/latest"><strong>Download</strong></a> ·
  <a href="https://yori-project.github.io">Website</a> ·
  <a href="https://github.com/yori-project/yori">Desktop App</a> ·
  <a href="docs/command-line.md">CLI Reference</a> ·
  <a href="docs/README.md">Docs</a> ·
  <a href="https://github.com/yori-project/yori-relay">Relay</a>
</p>

<p>
  <a href="https://github.com/yori-project/yori/releases/latest"><img src="https://img.shields.io/github/v/release/yori-project/yori?style=flat-square&color=F2A93B&labelColor=161719" alt="Latest release" /></a>
  <a href="https://crates.io/crates/yori-client"><img src="https://img.shields.io/crates/v/yori-client?style=flat-square&color=D7F25A&labelColor=161719&label=crates.io" alt="crates.io" /></a>
  <img src="https://img.shields.io/badge/Linux-static%20x86__64%20%7C%20ARM64-161719?style=flat-square&logo=linux&logoColor=F2F2EF" alt="Static Linux builds" />
  <img src="https://img.shields.io/badge/macOS-Apple%20Silicon-161719?style=flat-square&logo=apple&logoColor=F2F2EF" alt="macOS Apple Silicon" />
  <a href="LICENSE-MIT"><img src="https://img.shields.io/badge/license-MIT%20%2F%20Apache--2.0-4CC38A?style=flat-square&labelColor=161719" alt="MIT or Apache-2.0" /></a>
</p>

</div>

---

`yori-daemon` is the lightweight background engine and `yori` CLI that powers **[Yori](https://github.com/yori-project/yori)**. Use it on its own from the terminal as a modern `tmux` + port-forwarding replacement, or pair any Linux or macOS machine with the Yori desktop app in seconds.

## Why people love `yori` on their servers

- **Zero-downtime persistence** — Close your laptop, lose Wi-Fi, or upgrade `yori` itself: every running shell, build, dev server, and coding agent stays alive without dropping a single character.
- **One static binary, zero setup** — Drop a single dependency-free Linux binary (`x86_64` or `ARM64`) onto any server — or let `yori connect user@server` install and pair it for you automatically.
- **Instant encrypted reachability** — Connects directly at LAN speed when you're on the same network, and automatically routes through the nearest zero-knowledge relay when you're away. No VPN, no open firewall ports, no accounts.
- **One-command port forwarding** — See every port your terminals are listening on (`yori ports`) and open any remote server on `localhost` with `yori forward dev:3000`.
- **Live multiplayer terminals** — Share any session with a teammate using a 6-digit code. Everyone sees live output, one person drives at a time, and control passes cleanly with a single keypress.

---

## Install &amp; Quick Start

`yori` is bundled automatically with the [Yori desktop app](https://github.com/yori-project/yori/releases/latest) on macOS and Linux. Standalone signed binaries for Linux servers (`yori-linux-x86_64`, `yori-linux-aarch64`) and macOS (`yori-macos-aarch64`) are published in every release.

**Pair a remote Linux server from your desktop in one command:**

```sh
yori connect user@your-server
```

**Everyday CLI commands:**

```sh
yori new                        # start a persistent session and attach
yori attach demo                # jump back into an existing session
yori new --in demo tests        # add another terminal to the session
yori ls                         # see running sessions, terminals, and AI agent states
yori ports                      # see listening ports across your terminals
yori forward dev:3000           # open remote port 3000 on localhost
yori pair --anywhere            # link a machine through a relay (no SSH or VPN needed)
yori update                     # verify signature and upgrade in place with zero downtime
```

Inside an attached terminal, press **`Ctrl-]`** followed by: `t` take control (or ask driver), `r` release control, `y` hand over, `d` detach, or `?` for help. See [docs/command-line.md](docs/command-line.md) for the full CLI reference.

---

## Under the hood &amp; Rust crates

Each terminal runs in its own isolated holder process, so restarting or upgrading `yori daemon` hands live terminals over seamlessly. The daemon owns screen state (`libghostty-vt`), sessions, trust keys, and port forwards — clients attach as lightweight views over end-to-end encrypted QUIC.

All core crates are published on `crates.io`:

| Crate | Purpose |
| :--- | :--- |
| **`yori-client`** | Async client SDK powering both `yori-app` and the `yori` CLI |
| **`yori-proto`** | Wire protocol between clients and daemons |
| **`yori-vt`** | Terminal emulation core built over `libghostty-vt` |
| **`yori-net`** | Direct QUIC + relay transport with device-key mutual TLS |
| **`yori-relay-client`** | Machine-side relay connection and multi-region latency probing |
| **`yori-chat`** | End-to-end encrypted session chat |
| **`yori-release`** | Release download, SHA-256, and minisign signature verification |
| **`yori-schema`** | Protobuf codegen and backwards-compatibility checker ([schemas](docs/engineering/schemas.md)) |

---

<details>
<summary><strong>Build from source &amp; developer guide</strong></summary>

### Prerequisites

The Rust toolchain is pinned in [`rust-toolchain.toml`](rust-toolchain.toml). Ghostty's source is a git submodule (`vendor/ghostty`): clone with `--recursive` or run `git submodule update --init`. `just build` installs the pinned Zig compiler into `~/.cache/yori/zig` ([toolchain](docs/engineering/toolchain.md)).

```sh
cargo install --locked cargo-deny@0.20.2 cargo-nextest@0.9.151 just@1.45.0
# Optional:
cargo install --locked sccache cargo-sweep@0.8.0
```

### Try locally in an isolated scratch home

```sh
cargo build
export PATH="$PWD/target/debug:$PATH"
export YORI_HOME=$(mktemp -d /tmp/yori-XXXX)
yori new
```

### Common recipes (`just` lists all)

```sh
just build          # debug build
just test           # unit and integration tests
just quick          # fmt, clippy and tests for crates changed since main
just check          # full PR gate: fmt, clippy, tests, cargo-deny, schema check, pins
just scenarios      # end-to-end scenarios in scratch homes (`just scenarios fast`)
just server-builds  # static musl Linux builds for x86_64 and aarch64
just install        # release build installed to ~/.local/bin + in-place daemon restart
```

> **Install safety:** `just install` atomically replaces `~/.local/bin/yori` and restarts the daemon in place, refusing incompatible downgrades. Trial installs into custom folders require setting both `YORI_HOME` and `install_dir` to scratch paths (`just install --real` overrides for custom real setups). See [AGENTS.md](AGENTS.md) for isolated testing.

</details>

---

## Docs, Security &amp; Licence

- **Docs:** [docs/README.md](docs/README.md) · [CLI Reference](docs/command-line.md) · [Sharing &amp; Security](docs/sharing-and-security.md)
- **Contributing &amp; Security:** [CONTRIBUTING.md](https://github.com/yori-project/.github/blob/main/CONTRIBUTING.md) · [SECURITY.md](https://github.com/yori-project/.github/blob/main/SECURITY.md) (report vulnerabilities privately).
- **Licence:** Dual-licensed under `MIT OR Apache-2.0` ([LICENSE-MIT](LICENSE-MIT) / [LICENSE-APACHE](LICENSE-APACHE)). Third-party notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
