# Gate M8f: Forwards

Status: **Locked** (2026-12-11)
Owner sign-off: Matthew Hammond, 2026-12-11 (locked)

See [../stage-gates.md](../stage-gates.md) for how gates work.

## Goal

A person away from their own network (no VPN, no port opened anywhere)
talks to an agent on one of their machines, and the agent starts a server
there: a web app, an API. One click on the pane opens it in their own
browser, on their own device, through whatever path reaches the machine:
direct, or through its relay, which passes the packets without reading
them, as it passes every connection's. Typing in every terminal feels
exactly as it did before, however much the forward carries.

## In scope

- Roadmap tasks: **T8f.1**, the forward connection, daemon to daemon (a
  connection of its own between this device's daemon and the machine's,
  beside the session's, carrying one stream per TCP connection, yielding
  to everything else on the path), and this device's daemon's local end;
  **T8f.2**, the ports a terminal's programs listen on, told by the
  daemon; **T8f.3**, `yori forward` and `yori ports`. The app's part
  (T8f.4) is in the app's own gate; the relay's transport task is in
  the relay's own gate (Row 9: starting window and app-limited recovery
  so relayed forwards don't crawl, while the relay still passes packets
  without reading them).

## Explicitly out

- **Public addresses.** A URL on the relay's name that anyone can open:
  the relay would have to read the traffic and decide who may open it,
  which it never does (the relay's rule that it passes what it can't read
  and decides nothing about who may connect). Its own gate, in the cloud
  tier, if ever.
- **Members.** Only an Owner of the machine opens a forward (Q2). Sharing
  a port with a session's members is its own question for a later gate.
- **The other way round** (a port of this device opened on the machine),
  and UDP.
- **Deploying a relay.** The journey in the goal needs a relay anyone
  outside the person's networks can reach (Yori's hosted relay, M8c, or
  their own on a public server). Everything here is built and tested as
  if it ran through one on the internet (the owner, 2026-12-11: the test
  relay is on the tailnet only while there is no server yet).
- Mobile and web clients (product scope); the protocol doesn't rule them
  out.

## Questions

Number every question. Don't delete answered ones.

### Q1. What is it called?

- **Proposal:** two new words for the glossary of every repository.
  **Forward**: one of a machine's ports opened on this device's loopback,
  so a program here (a browser) reaches what listens there
  (`build:3000 → localhost:3000`); to forward, the verb. **Port** (of a
  terminal): a TCP port a terminal's programs listen on, as its machine's
  daemon tells it. Never "tunnel", "proxy", "port mapping" or "expose".
- **Alternatives:** A) "Tunnel" (says how, not what; and suggests the
  relay carries it apart, which it doesn't). B) "Preview" (only fits web
  pages; an API or a database is forwarded the same way).
- **Owner's answer:** "forward" and "port", as proposed: the owner left
  the names to whatever an agent reads the same way (2026-12-11).
- **Proven by:** the glossary entries in the lock commit.

### Q2. Who may open a forward?

- **Proposal:** an Owner of the machine only (the local socket, and the
  devices it trusts), decided by the daemon from the connection's grant,
  as `Exec` is: a forward reaches what a command run there reaches, so it
  gives an Owner nothing new. A member is refused (`only an owner of this
  machine can open its ports`), and is never told a terminal's ports.
- **Alternatives:** A) Owners and a session's Editors, for the ports of
  that session's terminals (a member then reaches a server on the
  owner's machine; its own threat-model rows and UI; the later gate in
  Explicitly out).
- **Owner's answer:** as proposed: "for now keep it local across
  machines", the person's own machines only (2026-12-11).
- **Proven by:** S-149 (renumbered from S-141 after M5q took S-141 in 0.1.4): an Owner's device forwards; a member's forward and
  its port listing are refused.

### Q3. What may a forward reach?

- **Proposal:** the machine's own loopback (`127.0.0.1`, then `::1`), any
  port from 1 to 65535. A server listening on every address (`0.0.0.0`)
  is reached at its loopback.
- **Alternatives:** A) any address the machine reaches (its LAN, other
  hosts): the machine becomes a way into its network. No more power than
  an Owner's exec, but a different promise, said in the UI and the threat
  model; a later question if wanted.
- **Owner's answer:** as proposed: the machine's loopback only
  ("keep it local", 2026-12-11).
- **Proven by:** S-142: a forward to a server on `127.0.0.1` and one on
  `::1`; a request naming another host doesn't exist in the protocol.

### Q4. How is a forward kept from slowing typing?

The owner's direction (2026-12-11): a forward must never affect a
terminal's traffic; avoid it at all cost.

What a forward could slow, and what keeps each apart:

| Shared with the terminals | Today | Proposal |
|---|---|---|
| The connection's one stream (everything on it is delivered in order) | Every channel shares it, behind a writer queue of 256 messages; a forward on a channel would put up to 1 MiB per browser connection ahead of a keystroke's echo | Forwards never ride the session's connection: a **forward connection** of their own, between the same two device keys |
| Loss recovery and the congestion window | One per QUIC connection | The forward connection's own, so a lost forward packet never holds up a terminal's |
| The bottleneck on the path (the hotel's Wi-Fi, a phone's uplink, a relay's link) | Any bulk flow fills its buffer, and every packet behind it waits: hundreds of milliseconds | The forward connection's congestion control **yields**: it measures the queueing delay it adds and backs off once that passes a small target, so it uses what the path has spare and leaves no queue for a keystroke to wait in (a scavenger controller, delay-based, in the shape of the IETF's LEDBAT++; built on quinn's congestion-controller interface, beside the daemon's own) |
| A relay's byte rate for a key, where its operator sets one | Every connection of the key waits on one bucket | Not built: the owner's relay sets no rate (the relay's gate, Q2) |
| Each daemon's own work | - | The forward connection's bytes are copied on tasks of their own, with buffers bounded by its flow control; nothing a terminal waits on ever waits on them |

- **Proposal:** all five rows, and a measured promise: **with a forward
  downloading as fast as the path allows, a keystroke's echo takes as
  little longer at the 99th percentile than over the same path idle as
  the controller can hold** (proposed first: 10 ms),
  checked over a shaped link (20 Mbit/s, 60 ms round trip, a 1% loss
  run too), direct and through a relay, in the daemon's tests. The
  baseline is recorded first: the same echo beside an ordinary bulk flow
  (a plain QUIC connection with the daemon's usual congestion control),
  which is what the yielding controller has to beat. The number is the
  owner's: a smaller target keeps typing quicker still, and costs the
  forward speed on a noisy network, where the controller takes jitter for
  a queue and backs off.
- **Alternatives:** A) channels on the session's stream, sent after
  terminals' (no: whatever is already in the stream is delivered first,
  and one lost packet holds everything behind it). B) streams of their own
  in the session's connection, at a lower priority (no: one congestion
  window and one bottleneck queue, so the echo still waits behind forward
  packets in flight). C) a connection of its own with ordinary congestion
  control (no head-of-line blocking, but it fills the bottleneck's buffer,
  and the echo waits in it).
- **Owner's answer:** every row but the relay's (no relay sets a rate,
  2026-12-11); the number "as small as possible"
  (2026-12-11): typing comes first, and a forward is slower on a noisy
  network rather than ever adding to an echo. T8f.1's design sets the
  controller's target as the smallest that still carries a forward on
  the shaped link, from the baseline measured first, and the number it
  holds is recorded here for the owner (Open during build, row 1).
- **Proven by:** the echo test above, with its baseline; S-143: a terminal
  driven while a forward downloads (`scenarios/forwards.rs`, over a link
  of the run's network passing 20 Mbit/s each way).

### Q5. Does anything cap how fast a forward goes?

- **Proposal:** nothing but the path. Each TCP connection a forward
  carries is a stream of its own on the forward connection (no
  head-of-line blocking between them, no Yori credit, no 256-channel
  bound), with QUIC's flow control windows sized for a long fat path
  (16 MiB a stream, 64 MiB the connection), so a 200 ms round trip still
  carries over 300 Mbit/s a stream; the yielding controller (Q4) takes
  all the path has spare. The only bounds are against memory, never
  speed: at most 1024 TCP connections open on one forward connection, and
  what each end buffers is what its flow control allows.
- **Alternatives:** A) a per-device byte rate set by the daemon (no:
  nothing to protect that the yielding controller doesn't already).
- **Owner's answer:** as proposed: "let the data flow" (2026-12-11).
- **Proven by:** a throughput test over the shaped link: a forward reaches
  at least 90% of what a plain QUIC connection does on the same path when
  nothing else runs (with no loss; with the 1% loss run, what it reaches
  is recorded).
- **Changed 2026-12-12:** 90% judged on the packet-level bottleneck simulation, with a quarter-link floor on the shaped link (Row 4; Changes to locked answers).

### Q6. Which path does a forward take, and what happens when it changes?

- **Proposal:** the forward connection is dialed along the path the
  device's session connection to that machine uses now: straight to the
  address it went direct on, else through the machine's home relay, as
  any dial (the relay passes its packets as it passes every connection's,
  and needs no change). It doesn't move: when the session connection
  moves (the network changed, or it went direct), the next TCP
  connection opens on a new forward connection on the new path, and the
  ones under way finish on the old one while it lives; those whose path
  died end, as any TCP connection does when its network goes, and a
  browser opens them again.
- **Answered instead:** a plain port forward, daemon to daemon. The
  forward connection is dialed as any dial to that machine is (its
  addresses raced with its relay) and never moves or follows the
  session's path. When it ends (its network went, the machine
  restarted), its TCP connections end with it, and the next TCP
  connection dials a new one.
- **Alternatives:** A) a forward connection that moves and resumes as the
  session's does (every stream's unacknowledged bytes kept and sent
  again: up to the flow control's 64 MiB held per device, and the move
  layer taught many streams; keeps a long download or a websocket alive
  across a change of network). B) always through the relay (slower, and
  a relay's bytes for nothing).
- **Owner's answer:** "keep it a simple port forward over the relay,
  daemon to daemon" (2026-12-11): as answered instead, above.
- **Proven by:** S-144: a forward through a relay; a forward whose
  connection ended serves the next request on a new one.

### Q7. Where does the forward listen on this device?

- **Proposal:** this device's daemon listens, on this device's loopback
  only (`127.0.0.1` and `::1`), never another address (Q6: daemon to
  daemon; the app and `yori` ask it, over its socket, as Owners of this
  machine). At the machine's port number when it is free
  here (so `localhost:3000` there is `localhost:3000` here: a dev server's
  host check, its own absolute links and an OAuth redirect all keep
  working), else at a port the OS picks, said where it is shown.
  `yori forward build:3000 --local 8080` picks one; a port taken there is
  refused, saying by what when the OS says.
- **Alternatives:** A) always a port the OS picks (absolute links and
  host checks break). B) a LAN address too, with a flag (anyone on the
  café's network reaches the machine; out).
- **Owner's answer:** as proposed (2026-12-11).
- **Proven by:** S-145: the same port when free; another when taken, said;
  nothing listens on a non-loopback address.

### Q8. How long does a forward last?

- **Proposal:** a forward is this device's daemon's, so it outlives the
  app and the command that opened it: it lasts until it is stopped
  (`yori forward --stop build:3000`, the app's Stop) or this daemon
  stops; a restart in place keeps it (the daemon's restart state). Every
  client of this home sees the same forwards (`yori forward --list`, the
  app's machine card) and is told when they change. A forward whose port
  nobody listens on any more stays open, shown as not listening, and a
  connection to it is refused at once (the browser says it can't
  connect), so a server restarting comes back at the same address.
  Ending it stops listening here and ends its TCP connections.
- **Alternatives:** A) ended when the port stops listening (a server's
  restart loses the address). B) held by the app or the command (ends with
  it; each client keeps its own).
- **Owner's answer:** as proposed, following from Q6's answer, daemon to
  daemon (2026-12-11): the forward is held by this device's daemon, so it
  outlives the app.
- **Proven by:** S-146: a forward survives its server's restart, its
  client's quitting and a restart in place; `--stop` ends it.

### Q9. How does the daemon know a terminal's ports?

- **Proposal:** the daemon tells, as part of each terminal's listing for
  an Owner of the machine (`TerminalInfo::ports`) and as a change event
  when they change: every TCP port a process of the terminal (its cgroup,
  or its terminal token without cgroups) listens on, with the address it
  listens at. It looks again a quarter of a second after the terminal's
  program writes output (a server says it is ready as it starts
  listening) and when one of its processes ends, at most once in that
  quarter: never on a timer, so an idle machine does nothing. On Linux it
  reads the listening sockets through the kernel's socket diagnostics and
  matches them to the terminal's processes; on macOS through libproc.
  `yori ports [machine]` lists them, and with `--all` every port the
  user's processes listen on there (looked up when asked).
- **Alternatives:** A) a timer, every few seconds (an idle machine works
  forever, against the product's "an idle app uses no CPU"). B) no
  discovery: the person types the port (the agent's server is then one
  click and a number away, not one click).
- **Owner's answer:** as proposed (2026-12-11).
- **Proven by:** S-147: a server started in a terminal is told within a
  second; one that stops is told gone; a member's listing has no ports; no
  lookup runs while the machine is idle (counted).
- **Changed 2026-12-12:** `yori ports --on <machine>`, not positional (Row 7); without cgroups, walk the program's process tree from its pid, falling back to the terminal token only while the pid isn't known (Row 8; Changes to locked answers).

### Q10. How do older peers fare?

- **Proposal:** within protocol major 1, by addition: a `forward`
  capability in `Welcome`, the forward connection's own ALPN name
  (`yori-forward/1`) listed by a daemon that has it, `ports` a new field
  of the listing, its event a new kind, and the requests a client of this
  home asks its own daemon with (`Forward`, `StopForward`, `Forwards` and
  their change event) new kinds. A client sees no `forward`
  capability and offers nothing (the app shows no chip); an older client
  never reads the field. Nothing changes for relays.
- **Alternatives:** none that keeps the promise that any release of a
  major works with any other.
- **Owner's answer:** no compatibility work: the owner is the only user
  and runs every daemon, each updated together (2026-12-11). The new
  messages are still additions, which the schema check holds every change
  to, but nothing is built or tested for a peer without them: a client
  doesn't check for the capability first, and an older daemon refuses what
  it doesn't know in its own words.
- **Proven by:** the schema check.

### Q11. What does a person see when a forward can't work?

- **Proposal:** each in the daemon's words, said by the CLI and the app:
  nothing listens there (`nothing listens on build:3000`), the machine
  isn't answering, the person isn't an Owner (Q2), the local port is
  taken (Q7). A TCP connection the machine's port refuses is refused here
  too, at once, so the browser shows its own error rather than waiting.
- **Alternatives:** A) a page of Yori's own in the browser saying why
  (Yori would have to speak HTTP, for one protocol among many).
- **Owner's answer:** as proposed (2026-12-11).
- **Proven by:** S-148: each refusal, in the daemon's words.

### Q12. What is recorded?

- **Proposal:** nothing in session history (a forward belongs to the
  machine's owner, not to a session); the daemon's log counts forwards
  opened and bytes carried, never an address or a port's traffic.
- **Alternatives:** A) a line in the history of the session whose
  terminal's port was forwarded (owner-only reading anyway; adds an entry
  kind).
- **Owner's answer:** as proposed (2026-12-11).
- **Proven by:** the log test: no address in it.

## Acceptance

The stage is done when all of these hold:

- [x] Designs: no separate design documents; the gate is the design
      (the owner, 2026-12-11: "we discussed the design well"). A builder
      writes any choice the gate leaves open into Open during build
- [x] The echo test of Q4 meets its number, with its baseline recorded
      first, direct and through a relay; the throughput test of Q5 meets
      its
- [x] Scenarios S-142 to S-149 pass (`--json` report attached)
- [x] Docs updated: the glossary (Q1), protocol.md (the forward
      connection, `ports`, the capability), command-line.md (`yori
      forward`, `yori ports`), sharing-and-security.md (forwards in the
      threat model: the local port is open to every program on the
      device, and browsers share `localhost` cookies across ports)
- [ ] Owner demo: from a laptop off the tailnet, an agent on a server
      starts a dev server; one click opens it in the laptop's browser
      through the relay, while typing in another pane stays as quick as
      before

## Open during build

Questions found while building. Each one blocks the work that depends on it.
The recommendation is the right option, never the built one
([../stage-gates.md](../stage-gates.md), "What a good recommendation
looks like"); what was built while waiting goes in its own column.

| # | Question | Options and recommendation | Built meanwhile | Raised by / date | Owner's answer |
|---|---|---|---|---|---|
| 1 | Q4's number: how much longer an echo may take while a forward downloads | The smallest target the controller holds while still carrying a forward on the shaped link, set in T8f.1's design from the baseline. **Recommended: a 5 ms target; the number is what a keystroke waits behind a forward, at most 25 ms at the 99th percentile in the bottleneck's queue and on the device's connection to a relay (measured 9.6 to 13.1 ms at round trips of 1 to 60 ms, a median 2 to 6 ms), against 199 ms behind a forward under the usual congestion control.** Measured on the shaped link (20 Mbit/s, 60 ms round trip, a 200 ms buffer; a keystroke every 20 ms; the forward timed 20 s from its start), in the test process, on the dev server at load 20 to 37 on 12 CPUs, debug builds. **Baseline, the usual controller (CUBIC):** echo p99 idle → beside a forward, and the forward's rate: direct, clean 88 → 266 ms (+178), queue p50/p99 163/199 ms, 18.7 Mbit/s; direct, 1% loss +4.5 ms, 2.1 Mbit/s; relayed, clean 99 → 461 ms (+363), 16.9 Mbit/s; relayed, 1% loss 167 → 1731 ms (+1564), 1.6 Mbit/s, the queue then in the device's connection to the relay, not the link. **The yielding controller at 5 ms:** direct, clean +0 to +29 ms, queue p50/p99 6/14 to 17 ms, 16.9 to 17.2 Mbit/s; direct, 1% loss +0 ms, 1.75 Mbit/s; relayed, clean +21 to +54 ms, queue p99 5 to 14 ms, 3.7 to 10 Mbit/s; relayed, 1% loss +64 ms, 1.1 Mbit/s. As the load fell to 8 to 16: direct +3 ms, queue p99 13 ms, 17.7 Mbit/s; relayed +17 ms, queue p99 10 ms, 16.9 Mbit/s: what a relayed forward lost at load 20 and over was the busy machine's, not the relay's. A lone forward, direct, clean: 70%, 92% and 93% of the usual controller's bytes in 20 s, in three runs: the test process's own scheduling on a busy machine reads to the controller as a queue, and it yields to that as the owner's answer to Q4 says it should, so Q5's floor (90%) is judged on a packet-level simulation of the shaped link's bottleneck instead, driving the controller's own decisions: 94% of the link, the queue's p99 6.7 ms. Doubling a window cut by noise back to where it queued nothing was tried: a lone forward then carried 91%, but a keystroke's wait went from 14 to 17 ms to 30 to 32 ms at the 99th percentile, and after random losses it beat the usual controller (4.8 against 2.1 Mbit/s at 1% loss), which a forward yielding to everything mustn't; not kept. **Targets, direct, clean:** 2 ms 8.2 Mbit/s; 3 ms 13.8 to 17.3; 5 ms 17.0 to 17.7; 8 ms 17.0, queue p99 25 ms; 12 ms 15.8, queue p99 41 ms: under 5 ms a forward drops below nine tenths of the link on a busy machine, whose scheduling a small target takes for a queue; over it the queue grows and the rate doesn't. The echo's own round trip is the test process's, which a busy machine adds to (idle p99 alone ranged 67 to 110 ms), so the queue is the number held, and the echo is held to 100 ms with room for that. Through a relay the forward went slower than direct on the busier machine: the relay's process and the device's connection to it add work on it, whose delay the controller yields to. **After review, the controller reworked** (every decision on a fresh measurement, taken a round trip after the window last changed, and after a growth of more than a step once its queue is all there; probing by half the window a measurement until the queue reads a quarter of the target; going back at once to the biggest window that queued nothing when the queue reads empty; a queue a cut doesn't shrink taken for another flow's or a longer path, and the base measured again). The version measured above decided on samples older than the window on short paths and filled the buffer there. **Real stack, now** (load 5 to 18, debug builds), echo rise, link queue p50/p99, toward the relay p99, rate: direct, clean, 60 ms +15 ms, 5.6/13.1 ms, 16.8 Mbit/s; direct, 1% loss +0.6 ms, 0/2.0 ms, 1.34 Mbit/s; relayed, clean +4 ms, 2.3/11.2 ms, 2.5 ms, 10.6 Mbit/s; relayed, 1% loss +27 ms, 0/0.4 ms, 2.5 ms, 0.50 Mbit/s; direct, clean at 1 ms +7.9 ms, 5.1/12.2 ms, 18.1 Mbit/s; at 2 ms +14.8 ms, 5.4/10.7 ms, 17.9 Mbit/s; at 5 ms +0 ms, 5.2/9.6 ms, 18.0 Mbit/s (before: queue p99 73 ms at 1 ms, 60 ms at 2 ms, 26 ms at 4 ms). With 1% loss a forward yields more than the usual controller (1.34 against 2.1 Mbit/s direct, 0.50 against 1.6 through a relay). **Simulated bottleneck** (20 Mbit/s, a 200 ms buffer, quinn's pacing; keystroke wait p99, share of the link carried, before → now): base 0.5 ms 199 → 5.7 ms; 1 ms 199 → 6.2 ms, 98.8%; 2 ms 62 → 6.0 ms, 97.8%; 5 ms 17 → 5.9 ms, 96.8%; 60 ms 14 → 5.6 ms, 92.8% (a plain connection 99.2%); 200 ms 80.8% (a plain connection 96.1%, the version before 87.0%), p99 76 ms, once: probing overshoots the path by up to half a growth for one measurement, then the queue holds at the target; 1 Mbit/s p99 124 → 24.8 ms (a packet takes 9.6 ms there, and the window moves by whole packets), p50 27 → 8 ms; 2 Mbit/s 42 → 13.6 ms. A route from 60 to 100 ms: about 1% of the link for 5 s and some 15 s to recover → the link again within 2 s (85% in the third second, then full). A plain connection beside it for 10 s: the forward carried 1% of the link while it ran, and was back to the link within the second it ended (before, some 5 s). Acknowledgements every second packet: 60.9% → 92.6%. Noise added to every round trip, an exponential of mean 1, 2 and 4 ms: 92.4%, 82.8% and 40.8% of the link, the last a noise near the target itself | The controller (`yori_net::quic::Yields`, target 5 ms) and its tests: `yori-net`'s `yielding` slow tests (in `just slow-tests`): a keystroke waits at most 25 ms at the 99th percentile in the link's queue and, through a relay, on the device's connection to the relay, and its echo rises at most 70 ms, direct and through a relay, clean and with 1% loss, and direct at round trips of 1, 2 and 5 ms; the forward carries at least a quarter of the link, or 0.25 Mbit/s with loss (row 4); on the simulated bottleneck (in `just check`): a keystroke's p99 within 8 ms at 1 to 60 ms and within the target and three packets at 1 and 2 Mbit/s, the link again within two seconds of a route growing longer and within a second of a plain connection ending, and a lone forward at least 90% of a plain connection's (row 4). **Wired by the integrator**: the forward connection itself yields at both ends (`quic::forward::congestion` builds `Yields`; `yori-net`'s test `forward::both_ends_of_a_forward_connection_yield_and_a_terminals_connection_never_does`, which fails with the machine's end on CUBIC), and the slow tests type beside the forward connection itself, uploading and then downloading, against the same bounds; measured on it each way, direct, through the relay and at 1 and 2 ms: row 2's Built meanwhile. **A relayed forward that crawled** (T8f.1, after the build): through a relay a forward sometimes carried 1 to 3 Mbit/s for 5 to 20 s, for two reasons. The controller's: a measurement of a few samples (a window of 2 to 15 packets, over one round trip) took the relayed path's noise for a 1 to 7 ms queue, so probing ended at 10 to 15 packets, and a window at its least, its return to the window it held given up, never read empty again; now fewer than 32 samples tell only room (under a quarter of the target) or a queue over twice the target, and a queue between waits for 32. On the simulator, noise of 4 ms carried 40.8% → 55.5% of the link, its worst second from 2 s on 6% → 25% (the test `on_a_path_whose_round_trips_vary_by_milliseconds_a_forward_is_never_held_near_its_least_window`, which fails before); every other path as before but 1 Mbit/s, p99 24.8 → 29.6 ms (within its bound). The other is the connection to the relay's (row 9). Through a relay on the shaped link, 20 s each, debug builds on 12 CPUs: before (load 1.3 to 5.7), 2 of 14 runs under 5 Mbit/s and 5 of 14 with 5 s under 4 Mbit/s; with the measurement changed (load 1.6 to 3.4), 1 of 16 and 5 of 16, each held by a connection to or from the relay (row 9); with the machine's and the device's connections to the relay given a 1 MiB starting window too, 0 of 8 uploads (its least 5 s 4.9 Mbit/s and up). The slow tests now also hold a forward on the clean link to a fifth of the link over every 5 s from its start, which every run that crawled fails | gate, 2026-12-11 | "as small as possible"; the number, as recommended (2026-12-12): a 5 ms target, a keystroke waiting at most 25 ms at the 99th percentile behind a forward |
| 2 | A forward connection asks the other end to acknowledge every packet at once (QUIC's acknowledgement frequency extension, which quinn speaks at both ends): without it, an end waits up to 25 ms to acknowledge a lone packet, the yielding controller takes that for a queue once its window is small, and a forward crawled at 0.13 Mbit/s on the empty shaped link. A transport's acknowledgement frequency is fixed when the connection is made, and an accepting end chooses its transport before the handshake names the protocol, so it can't ask only on forward connections | A) **every connection, at both ends, asks for prompt acknowledgements** (recommended: on the forward connection as built, through a relay it carried more, and more evenly, with the asking than without, Built meanwhile; and one rule, no choice by protocol; a session's connection sends an acknowledgement for each packet rather than each second one, some 2% more bytes the other way during bulk output, and quinn's round trip and loss timing get sharper); B) only connections an end accepts, and forward connections it dials (two rules for one need); C) forward connections only, on a listener of their own (another port to open and find) D) no end asks (recommended after the controller's rework, before the forward connection was measured through a relay): since the controller's rework (row 1), each decision waits for a fresh measurement and takes its least sample, which a late acknowledgement doesn't move, and a forward without the asking carried 16.2 Mbit/s direct on the clean link, its queue's p99 10.5 ms, against 16.8 Mbit/s and 13.1 ms with it (simulated, acknowledged every second packet: 92.6% of the link, against 92.8%). The crawl was the earlier controller's, so A's reason is gone, and D spares every connection's acknowledgements; to be confirmed through a relay and at short round trips before the asking is taken out | A, in `yori_net::quic`'s `transport`, every connection's at both ends (`yori-net`'s test `forward::every_connection_asks_at_both_ends_for_each_packet_acknowledged_at_once`); `Yields::onto` sets the controller alone. Measured by the integrator on the forward connection itself (`yori-forward/1`, yielding at both ends through `quic::forward::congestion`), `yielding::measure_the_forward_connection_each_way`, the shaped link (20 Mbit/s, a 200 ms buffer), debug builds, the dev server at load 2 to 7; the forward's rate, then the keystroke's queue p99 where the forward sends: **without the asking (D)**: 60 ms direct, upload 7.9 Mbit/s 7.0 ms, download 16.8 Mbit/s 10.2 ms; through the relay, upload 1.3, 16.1, 9.4 and 15.6 Mbit/s (queue p99 0.9 to 7.4 ms), download 16.0, 13.4, 10.7 and 6.4 Mbit/s (7.2 to 9.6 ms); at 1 ms upload 18.2 Mbit/s 9.1 ms, download 18.2 Mbit/s 9.5 ms; at 2 ms 18.2 Mbit/s 9.0 ms and 18.1 Mbit/s 9.5 ms. **With the asking (A)**: 60 ms direct, upload 11.7 Mbit/s 7.4 ms, download 13.1 Mbit/s 6.9 ms; through the relay, upload 16.0, 14.5, 16.5 and 15.8 Mbit/s (7.1 to 10.1 ms), download 3.1, 15.8, 16.3 and 13.8 Mbit/s (5.8 to 9.4 ms); at 1 ms 18.2 Mbit/s 11.0 ms and 17.9 Mbit/s 11.9 ms; at 2 ms 18.3 Mbit/s 8.8 ms and 18.1 Mbit/s 12.8 ms. The queue holds either way (at most 12.8 ms at the 99th percentile, the most a keystroke waited toward the relay 2.0 ms); through the relay the forward carried a median 15.8 Mbit/s with the asking against 11.9 without, its least 3.1 against 1.3, so D doesn't hold there and A is built. Both still crawl now and then through a relay (3.1 Mbit/s once in four downloads with the asking), under the slow tests' floor of 5 Mbit/s: told to the coordinator | T8f.1, 2026-12-11 |  A, as recommended (2026-12-12). |
| 3 | Q5's 16 MiB stream window at the machine's end: a listener sets its transport before the handshake names the ALPN, so it can't give forward connections alone a bigger window per stream | A) every connection a daemon accepts allows 16 MiB per stream, and 4 MiB per connection until the machine lets a forward connection's key in, which raises it to 64 MiB (a `yori`, `yori-pair` or `yori-majors` connection opens one stream, held by the connection's window to the 4 MiB a stream held before; corrected 2026-12-12: as first built the connection window stayed at 8 MiB, which let that one stream hold 8 MiB). B) keep 4 MiB for every accepted connection: what a forward uploads to the machine is held to 4 MiB a round trip per TCP connection (about 160 Mbit/s at 200 ms). C) a listener endpoint of its own for forwards (a second port to tell, reach and relay). **Recommend A**: Q5's number both ways, nothing more held, no new port | A | T8f.1, 2026-12-11 |  A, as recommended (2026-12-12). |
| 4 | Q5's proof: the locked answer proves a forward's 90% by a throughput test over the shaped link. On the dev server it can't hold: the test process runs both ends and the link, its own scheduling reads to the controller as a queue, and the controller yields to that as Q4 asks (a lone forward carried 70%, 92% and 93% of the usual controller's bytes in three runs). So the 90% is judged where it can be, and the shaped link only catches a forward crawling | A) **the 90% judged on a packet-level simulation of the bottleneck, driving the controller through its quinn adapter as quinn does (each acknowledgement of an ACK frame, then their end, each loss), with quinn's pacing, against an ordinary window on the same simulated path, on a clean path, with acknowledgements every second packet, with 1 ms of noise and at 100 Mbit/s; and the shaped link holding a forward beside typing to a quarter of the link (0.25 Mbit/s with 1% loss), which a forward crawling (0.13 Mbit/s when its acknowledgements came late) fails** (recommended: the simulation is the same every run and judges the controller's own decisions; what it leaves out is quinn's loss detection and round trip estimator, which it approximates, and a real machine's scheduling, which the shaped link keeps); B) the shaped-link test on an idle machine kept for it (the soak has none); C) the shaped link's floor as Q5's number (a weaker promise) | A, in `yori-net`'s `yielding` tests (`quic::yielding::tests`, in `just check`; the floor in the slow tests). Simulated, a lone forward against a plain connection: clean 92.8% / 99.2% of the link; with every second packet acknowledged 92.6%, 1 ms of noise 92.4% and at 100 Mbit/s 91.7%, each at least 90% of a plain connection's on the same path; 1% loss 9.3% / 11.6% (held to three quarters); a 200 ms round trip 80.8% / 96.1% over 30 s (84%: probing takes some 4 s to find the path and the first slowdown 2 s more, after which it carries the whole link; held to four fifths, and to 95% of the link from 10 s on). On the shaped link, beside typing: 84% of the link direct and 53% through a relay, on a machine at load 5 to 18 | T8f.1's review, 2026-12-11 |  A, as recommended (2026-12-12). |
| 5 | Q9: which process's end starts a lookup of a terminal's ports | A) every process of the terminal: a watch on up to 4096 processes each, and a lookup after every short command ends. B) only a process holding one of the ports told (the lowest pid for each port): only its end can take a port away without output, and a port another process still holds is found at that lookup, which then watches it. **Recommended: B.** | B | T8f.2, 2026-12-11 |  B, as recommended (2026-12-12). |
| 6 | Q9: does the daemon look a terminal's ports up as it takes the terminal over (starts it, adopts it across a restart, or reaches its holder again), with no output yet | A) yes, once: a terminal adopted after an update or a crash has its server listening already and may write nothing more, so without it its ports stay untold until its next output. B) no: only output and ends. **Recommended: A.** | A; one it starts is looked at a quarter second after its start, as after output, since nothing listens yet at its first instant | T8f.2, 2026-12-11 |  A, as recommended (2026-12-12). |
| 7 | Q9: `yori ports [machine]` names the machine as its argument, where `yori ls` and the other commands take `--on <machine>` | A) as the gate says, `yori ports build`. B) `yori ports --on build`, as `yori ls --on build`: one way to name a machine across the command line. **Recommended: B**, for the one rule beside its sibling `yori ls`. | B, `yori ports --on build` (updated from A after the owner's answer) | T8f.2, 2026-12-11 |  B, `yori ports --on build`, as recommended (2026-12-12). |
| 8 | Q9: a terminal's processes without a cgroup (always on macOS), where the gate says "its terminal token" | A) every process of the user carrying the token: every one of their descriptors and environments read at each lookup, measured on a Linux machine with 670 processes holding 32,600 descriptors at 122 to 164 ms a lookup (7 to 12 ms with the 50 to 70 of an idle desktop), up to 4 a second for each terminal writing output; a process that leaves the program's tree (`(server &)`, `setsid`) is still found if it keeps the token. B) the program's process tree, walked from its pid: 0.28 ms a lookup on the same loaded machine (0.34 ms idle), so a terminal writing output keeps the machine idle; a process that leaves the tree isn't the terminal's, and the token is read only while the program's pid isn't known (its holder not answering). **Recommended: B**, for "an idle app uses no CPU" and a busy one little. | B | T8f.2, 2026-12-11 |  B, as recommended (2026-12-12). |
| 9 | A relayed forward's speed: each connection to a relay (a machine's and a device's, whose transport is `yori-relay-protocol`'s, and the relay's own to each) is congestion controlled by quinn's CUBIC from its starting window (about 12 packets), which grows only while that connection is full. A forward's yielding controller reads the small queue that window holds its packets in (1 to 5 ms, the least of 32 samples, with the link's own queue empty) as a queue, as Q4 asks, and grows a few percent a round trip; the connection to the relay grows only as the forward fills it, so both crawl: through a relay a forward carried 1 to 3 Mbit/s for 5 to 20 s in 5 of 16 runs on the shaped link (row 1). The transport is made inside the relay protocol's `handshake::quic::connect`, published from the relay's repository: nothing here can set it | A) **a release of the relay protocol, and of the relay, whose connections to a relay don't hold back the datagrams they carry, each a connection with congestion control of its own: a starting window big enough for what they carry (1 MiB, tried at a machine's and a device's end: 0 of 8 uploads crawled, against 4 of 8), or a controller that isn't held to what was last in flight; this repository then takes it by version.** B) the yielding controller grows on through a small queue under the target: where the queue is the bottleneck's, a keystroke then waits in more of it, against Q4. C) keep it: a relayed forward sometimes takes 20 s to carry the link. **Recommended: A.** | The measurement changed (row 1); `RelayCubic` built in `yori-relay` / `yori-relay-protocol` (`71a5038`, 1 MiB starting window and app-limited recovery, temporarily patched in `77ba589` until released); `87725d9` keeps small steady yielding windows growing under mild jitter; `0d26e23` optimises `quinn-proto` and `ring` in dev builds; the slow tests judge every 5 s and pass direct and relayed | T8f.1, 2026-12-11 |  A: a release of the relay protocol and the relay (2026-12-12). |
| 10 | Q11: how `Forward` finds whether anything listens at the machine's port without the try reaching its server as an error. The try was a TCP connection reset as soon as the machine took it: some servers log a reset, and one (a test's Perl server) died of writing to it, so the app's scenarios had to make their server ignore SIGPIPE | A) **end the try as a client with nothing to say ends a TCP connection: its stream finished as soon as the machine answered (the machine half-closes the TCP connection, as it does for any the forward carries), and what the server sends read and let go until it closes, within 10 s and 16 KiB, then reset** (a greeting is a few KiB at most; a port that streams on connect would otherwise cost up to 10 s of the link's bytes) (no protocol change, every machine of this release already does its part; the try reaches the port the way every later connection will, from the machine's loopback through its daemon, so it finds what they will find; a connection opened and closed with nothing said is what browsers' preconnects and load balancers' checks make every day). B) read the machine's listening socket table (as the ports code reads it, on Linux and macOS): no connection reaches the server, but it needs a new request on the forward connection that an older machine doesn't know (a fallback to the try, which then still resets), it reads a listener where a connection to loopback isn't taken (one bound to another address, another network namespace) and misses one a connection is (a port a firewall rule redirects), and `listening` would then mean something other than what a TCP connection last found (Q8). **Recommended: A.** | A: `ForwardStream::hang_up`; the daemon tests `major_one::forwards::the_try_a_forward_opens_with_ends_as_a_client_with_nothing_to_say_never_with_a_reset` and `…_hears_its_servers_greeting_out_and_ends_without_a_reset`, which fail with the reset, and `…_to_a_server_that_streams_as_it_is_taken_reads_little_and_resets_it_soon`, which fails reading for 10 s | T8f.1, from the app's review, 2026-12-11 |  A, as recommended (2026-12-12). |

## Changes to locked answers

| Q | Was | Now | Date | Why |
|---|---|---|---|---|
| Q5 | 90% of a plain QUIC connection proved over the shaped link | 90% judged on a packet-level bottleneck simulation; the shaped link holds a forward beside typing to a quarter of the link (0.25 Mbit/s with 1% loss) | 2026-12-12 | Row 4: the test process's own scheduling on a busy machine reads to the yielding controller as a queue, so the simulation judges the controller's own decisions deterministically |
| Q9 | `yori ports [machine]` | `yori ports --on <machine>` | 2026-12-12 | Row 7: one way to name a machine across the command line, beside `yori ls --on` |
| Q9 | Without cgroups, every process carrying the terminal's token | Without cgroups, the program's process tree walked from its pid (the token only while the pid isn't known) | 2026-12-12 | Row 8: walking the process tree takes ~0.3 ms instead of 122–164 ms reading every process's descriptors and environments, keeping an idle or busy machine light |
