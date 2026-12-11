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

## M9: Release

- **Install from a release**: pulled forward as M9a, releases by version,
  built (the owner, 2026-11-10, after `yori connect` sent a server a
  stale static build whose protocol the app couldn't speak).
- Signed auto-update, packaging for macOS, Linux, Windows.
- Security review of every network path.
