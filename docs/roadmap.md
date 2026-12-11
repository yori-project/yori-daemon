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

## M9: Release

- **Install from a release**: pulled forward as M9a, releases by version,
  built (the owner, 2026-11-10, after `yori connect` sent a server a
  stale static build whose protocol the app couldn't speak).
- Signed auto-update, packaging for macOS, Linux, Windows.
- Security review of every network path.

### M9d: Versioning and compatibility ([gate](gates/M9d.md), locked)

- **T9d.1 Versioning and compatibility**: messages and binary files in
  Protocol Buffers, behaviour behind capabilities, a protocol major
  chosen at connection, and every release of a major working with every
  other, files included; 0.1.1's protocol spoken as the major before.
  Shipped as 0.1.2; a machine on 0.1.1 takes it by the normal update and
  keeps everything. Design: `designs/versioning.md` (the reset to 1 it
  replaces: `designs/versions-reset.md`; its tasks:
  `designs/versioning-build-order.md`).

  Built (tasks a to n): legacy frozen and its golden bytes;
  the schemas, the schema check and the capability registry; protocol
  major 1 agreed on by a preamble on the socket and by ALPN over the
  network, legacy spoken to 0.1.1; every client message, holders,
  pairing, joining, moving and direct paths in major 1; the hand-over's
  successor check, and going back to 0.1.1 refused; every file kind at
  its new file major through the keeping helpers, files a later release
  wrote left as they are and damaged ones set aside, of every kind, both
  in the daemon's status and said by `yori holders`, `yori restart` and
  `yori connect`; paths kept as bytes where they aren't UTF-8; the relay
  client on the relay's protocol majors; S-139 and S-140; a terminal's
  calls acting as its starter or refused, not taken for the machine's
  owner by accident (tokens signed with the token key, ended terminals'
  tokens kept, a holder saying its terminals' tokens at takeover; the
  windows that stay are in `sharing-and-security.md`); the app on the
  new crates, its own layout kept by the same rules; and the docs'
  last pass.

  Released as 0.1.2 (2026-12-11), with the app on its crates and the
  relay's 0.2.0 deployed first.

  Left:
  - **T9d.1o Owner demo**: the owner's machines on 0.1.1 take 0.1.2 by
    Update.
- **T9d.2 0.1.3**: what 0.1.2's crates didn't carry for the app, all
  additions within major 1 (design: `designs/versioning-0.1.3.md`): a
  daemon's build says its commit and whether the release pipeline built
  it again; an owner's clients see the files a daemon left alone or set
  aside, told when they change, and the app shows them; the client's
  session `shared` and `role` are plain values; the app says chat items
  a later release replaced; `yori --version` says its build id, and the
  scenario harness checks a server's daemon runs the build it was sent.
