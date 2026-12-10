# yori-daemon

Yori runs terminals that keep going on every machine and lets people
share them, one driver per terminal. This repository is its **daemon**,
one per machine, and `yori`, the command line.

A terminal keeps running whether or not anyone is attached, and any
number of people can be in it at once: one drives, everyone watches, and
control is handed over explicitly. The daemon owns the truth: each
terminal's screen, its session and its members, who may see and drive it,
and the machines it trusts. Programs run in holders, which outlive the
daemon, so restarting it onto a new build keeps every terminal running.
Clients are views: they can crash, update or disconnect without losing
anything.

The desktop app and the relay are built in repositories of their own,
`yori` and `yori-relay`.

## What it ships

- **`yori`**, the program that is both the daemon (`yori daemon`) and the
  command line, in each release of Yori: a build for each system, their
  SHA-256s in `SHA256SUMS`, and that list signed with the release key.
  `yori update` installs one, checked against the key built into `yori`.
  [Releases](docs/engineering/releases.md) says how one is made and
  checked.
- **Crates on crates.io**, the contracts other parts of Yori build on:
  `yori-proto` (the protocol between clients and the daemon),
  `yori-client` (a client's only way to a daemon), `yori-vt` (the terminal
  core, over libghostty-vt), the crates they depend on, and the scenario
  harness's core (`yori-scenario`, its macro and `yori-release`), which
  the app's scenarios build on; and `yori-schema`, the Protocol Buffers
  tooling every Yori repository generates and checks its schemas with
  ([schemas](docs/engineering/schemas.md)).

## Try it

```sh
cargo build
export PATH="$PWD/target/debug:$PATH"
export YORI_HOME=$(mktemp -d /tmp/yori-XXXX)   # a scratch home: your real terminals stay untouched
cd ~/src/demo
yori new                               # start session demo (after this folder) with one terminal, and attach (starts the daemon)
yori attach demo                       # from another terminal: join it
yori new --in demo tests               # another terminal in demo, called tests, and attach
yori attach demo/tests                 # a terminal by name, or by number: demo/2
yori ls                                # every session, with its terminals and their ids
yori kill demo --all                   # end every terminal in a session
yori restart                           # restart the daemon onto this build; terminals keep running
yori holders                           # the processes that keep programs running across restarts
```

In a terminal, keys after **Ctrl-]** are yori's: `t` drive (or ask the
driver), `r` stop driving, `y` hand over to whoever asked, `d` detach,
`?` keys. `YORI_HOME` moves everything (default `~/.yori`). Every command
is in [the command line](docs/command-line.md).

## Building and checking

The Rust toolchain is pinned (`rust-toolchain.toml`), and rustup fetches
it. You also need just, cargo-deny and cargo-nextest at their pinned
versions:
`cargo install --locked cargo-deny@0.20.2 cargo-nextest@0.9.151 just@1.45.0`.
sccache and cargo-sweep are recommended (`cargo install --locked sccache
cargo-sweep@0.8.0`). Ghostty's source is a git submodule
(`vendor/ghostty`): clone with `--recursive`, or run `git submodule
update --init`. `just build` installs the pinned Zig into
`~/.cache/yori/zig` the first time ([toolchain](docs/engineering/toolchain.md)).

```sh
just build          # debug build
just test           # unit and integration tests
just quick          # while working: fmt, clippy and tests for the crates changed since main
just check          # once before merging: fmt check, clippy, tests, cargo deny, the pins, what each crate may reach
just scenarios      # end-to-end scenarios in scratch homes (`just scenarios fast`: only the fast ones)
just install        # release build of yori, installed, your daemon restarted onto it
```

`just` alone lists every recipe. The scenarios meet a relay as machines
do: the `yori-relay` that `YORI_RELAY_BIN` names, else a published
release's. What runs when, and how tests share the machine, is
[testing](docs/engineering/testing.md); the daemon's own tests are
[testing the daemon](docs/engineering/daemon-testing.md) and
[scenarios](docs/engineering/scenarios.md).

`just install` replaces the `yori` in `~/.local/bin` atomically and
restarts your daemon onto it, every terminal kept. The running daemon
refuses a build that can't take over (one that doesn't speak a running
holder's protocol or read a file it reads), naming what blocks it, and
`--force` doesn't move it: nothing is installed then.
An install into another folder, with another `YORI_HOME`, or with `HOME`
set to somewhere other than your home, is a trial install: it must set
both `YORI_HOME` and the install folder to absolute folders that aren't
your real ones (nor inside them, nor holding your home), or nothing is
written; `yori` checks them itself before anything else.
`just install --real`: The folders given are your real setup, not a
trial install: install there even outside the defaults (a relative or
empty folder is still refused); for a `YORI_HOME` you keep elsewhere, or
`yori` in `/usr/local/bin`.
[AGENTS.md](AGENTS.md) says how to try it in scratch places instead.

## Docs

[docs/README.md](docs/README.md) maps them: what Yori is and its
vocabulary, the architecture, the protocol, sessions, sharing and
security, the command line, the roadmap, the decisions, and the
engineering standards. Agents start with [AGENTS.md](AGENTS.md). The
project's contributing guide and security policy are shown on every one
of its repositories: report a security problem privately, never in an
issue.

## Licence

`MIT OR Apache-2.0`, at your choice: [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE). What a build ships of others' work
(libghostty-vt, and musl in the static Linux builds) is in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
