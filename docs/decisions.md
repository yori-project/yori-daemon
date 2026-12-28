# Decisions

Short records of lasting choices. Add one when you choose a technology, a
rule, or a trade-off that others must follow. Never edit an accepted entry's
decision; supersede it with a new entry.

Format: **D<n>. Title** (status, date). Decision. Why. Consequences.

---

**D1. Rust for everything shipped** (accepted, 2026-11-03).
Daemon, CLI, app and network code are Rust. One language, one toolchain,
memory safety on a network-facing daemon, and the best terminal and GPU
libraries. The hosted service may use something else.

**D2. The daemon is the authority; clients are views** (accepted, 2026-11-03).
Terminals, screens, members, roles and control live in the per-machine
daemon. This is what makes late join, crash safety and multi-user
enforcement possible. Clients never enforce permissions themselves.

**D3. Roles come from the transport** (accepted, 2026-11-03; refined by D18).
`Daemon::serve(r, w, role)` takes the role from whoever accepted the
connection. The protocol never carries credentials or claimed roles. Adding
a transport means adding verification, not touching session logic.

**D4. One driver per terminal** (accepted, 2026-11-03; refined by D26).
Simultaneous typing is out. The input path stays simple and predictable,
and "who typed that?" always has one answer. Revisit only with user evidence.

**D5. postcard over length-delimited frames** (accepted, 2026-11-03).
Compact, fast, serde-based. The cost: positional encoding, so every change
bumps `PROTOCOL_VERSION`. Acceptable because we control both ends and
negotiate versions at `Hello`.

**D6. Peer-to-peer QUIC dialed by device key (iroh)** (superseded by D22; proposed, 2026-11-03).
iroh gives end-to-end encrypted QUIC between public keys, hole punching,
a relay fallback that can't read traffic, and a self-hostable relay. It
fits "account-optional" exactly. Check the current 1.x API before building;
wrap it in `yori-net` so it can be replaced.

**D7. GPUI for the native app** (superseded by D21; accepted, owner, 2026-11-04; proposed 2026-11-03).
Accepted provided the toolkit spike passes on Linux
and on the Mac; if its rendering, input-method or key checks fail, the
owner chooses between GPUI with a workaround and our own UI on winit and
wgpu, and this entry is superseded. GPU-rendered, built for text-heavy
editors, Apache-2.0, with an input-method hook that supports marked text;
it draws with Metal on macOS and Vulkan on Linux (X11 and Wayland), and
part 1 runs on both. Alternatives considered: Iced (less
mature text), egui (immediate mode, weaker for dense text), Slint
(licensing), Tauri (web stack, slower terminal), winit and wgpu with our
own widgets (much more to build), AppKit (a second UI for Linux).
Consequences: the official `gpui` crate from crates.io, pinned exactly
(`=0.2.2`) and moved only on purpose in a pull request of its own; our own
few widgets on its primitives, no widget library; GPUI reached only from the
app's `ui` layer, so a change of toolkit rewrites the views, not the model,
the client crate or the terminal code. Risks: pre-1.0 API churn, rare
releases, no text field, weak screen-reader support (a later gate). The
decision entries `cargo deny` needs for GPUI (`cbindgen`, an MPL-2.0 build
tool, and an `ignore` for each unavoidable unmaintained crate) aren't made
at lock: they come with the spike's findings, before the app's first code.

**D8. VT parser: one family for daemon and app** (superseded by D14).
The daemon's screen model and the app's renderer must agree, or redraws
look different from live output. Candidates: libghostty-vt (MIT; very
complete, C ABI, needs Zig to build), alacritty_terminal (Apache-2.0; Rust,
widely used). `vt100` (MIT) is in the daemon today for milestone 1 and
should be replaced before the app ships. Decide in milestone 3 with a
comparison spike: correctness on a test corpus, speed, build cost.

**D9. Shared structure is a CRDT** (superseded by D23; proposed, 2026-11-03).
Tabs, splits and names are edited by several people at once. A CRDT
(Automerge or Loro, both MIT) merges concurrent edits; last-writer-wins
loses work. Terminal bytes never go in the CRDT.

**D10. No plugin runtime in 1.0** (superseded by D15).
An embedded scripting runtime that draws UI is a large, permanent API and
a security boundary that's hard to get right with multi-user sessions.
Ship a great fixed UI and a complete CLI first. Revisit after 1.0.

**D11. Permissive dependencies only** (accepted, 2026-11-03; bundled fonts: D20).
Yori may be sold and distributed closed-source. Allowed licenses: MIT,
Apache-2.0, BSD-2/3-Clause, ISC, Zlib, Unicode-3.0, CC0. MPL-2.0 only with
a decision entry. No GPL, LGPL or AGPL. Enforced by `cargo deny`.

**D12. Clean implementation** (accepted, 2026-11-03).
Yori is written from these docs. Don't copy code, text, names, icons or
visual design from other products. Learning from how other tools behave
is fine; reproducing their implementation is not.

**D13. Usage reporting is opt-in** (superseded by D35; accepted, 2026-11-03).
Off until the user turns it on, and it shows exactly what it sends.

**D14. libghostty-vt is the terminal core, in the app and the daemon** (owner decision, 2026-11-03).
Supersedes D8. Ghostty's VT library parses, keeps the screen and
scrollback, reflows on resize, and encodes keys and mouse, in both the
daemon (screens for late joiners) and the app (rendering), so a redraw is
identical to live output. It is MIT licensed and has a C ABI. Consequences:
the build needs Zig; we write our own bindings and wrapper in a
`yori-vt` crate (D12: no copied wrappers), built first in M2 (owner);
`vt100` leaves the daemon in M2. Ghostty comes in as a git
submodule pinned to one commit, with Zig pinned to match.
Rendering on top of it is ours.

**D15. Users can add their own views** (owner decision, 2026-11-03).
Supersedes D10. Extensibility (adding your own agents and your own
views or viewports) is the **last** milestone (M10), looked at after
everything else; the rest of the app is not built on it. Open at its gate:
whether it ships in 1.0 or after (Q-EXT-1), the mechanism (embedded scripting, WebAssembly, or
declarative), what a view may access, how views behave in shared sessions
(whose code runs, and on whose machine), and how they're shared. The
app keeps them among its open questions.

**D16. A redraw is libghostty-vt's formatter plus our fixes, checked by round trips** (accepted, 2026-11-04).
A redraw (the screen sent to a late joiner, and to a member who fell
behind) is built in `yori-vt` from libghostty-vt's VT formatter, not by
replaying output and not by a serializer of our own. The formatter alone
assumes a fresh receiver and leaves gaps, so `yori-vt` adds: a reset of
the receiver first; the title, working directory, changed default colours,
changed palette entries and cursor shape; the primary screen while a
program is on the alternate screen (from a snapshot copy that leaves it);
soft wraps kept; a pending wrap kept away from the right edge too; and
any unfinished escape sequence last. The reset never
switches the receiver's screen or clears its scrollback, so a client's own
alternate screen and a person's terminal history survive, and never
touches the receiver's look (palette, default colours, cursor shape,
alternate scroll), so a theme set by escape sequences
survives; a redraw recreates the screen exactly on a fresh receiver, and
each client prepares its own. Why: the
formatter already knows every cell, style, mode and cursor detail and moves
with the library we pin (D14), so our part stays small. Consequences:
every gap fixed has a round-trip test in `yori-vt` (a terminal that
showed garbage gets the redraw and must then match, and keep matching
through more output, resizes and leaving the alternate screen); a
submodule update reruns them, and a new gap gets a fix and a test there.
What a redraw carries is listed in the daemon's doc on sessions
(Screens).

**D17. A planned restart saves each screen as libghostty-vt's snapshot** (owner decision, 2026-11-03).
When a daemon hands over (`yori restart`, `just install`), it saves every
terminal's full snapshot (`yori_vt::Screen::snapshot`: both screens and
all the scrollback) with the output offset it reflects; the next daemon
restores it (`Screen::from_snapshot`) and replays only the output after
that offset, so the screen is exact, scrollback included. Redraws (D16)
stay what joiners are sent. Why: the owner wants scrollback kept across
`just install`. Consequences: the snapshot format has no compatibility
promise across Ghostty builds, so each saved snapshot records its format
version and the Ghostty commit that wrote it; one that can't be decoded
(damaged, another format, another Ghostty build that doesn't read back)
falls back to the rebuild from the holder's output, marked approximate,
and never ends the program. Saving and restoring run off the async
threads, and a snapshot is read only up to `yori_vt::MAX_SNAPSHOT`.

**D18. Roles come from a transport grant** (accepted, owner, 2026-11-04).
Refines D3, whose rule stands. The transport hands `Daemon::serve` a
**grant**, not one role: *Owner of this machine* (the local socket; your
own devices from M4) or *a role in these sessions* (an invite from M4;
the harness's in-process mode now). A connection joins a session and is a
member with the role its grant gives there; one with no grant for a
session is refused before anything about it is sent. Why: an invite
grants a role in one session, while your own device is Owner of the whole
machine. Consequences: messages still never carry a role or a
credential, and adding a transport still means producing a reader, a
writer and a verified grant.

**D19. Every frame after `Hello` carries a channel** (accepted, owner, 2026-11-04).
From protocol version 4, the first frame stays exactly `Hello { version,
name }`, so every build can read another's version; after `Welcome`,
every frame is a channel number and a message. Channel 0 carries
requests, replies and events; each attached terminal has a channel of its
own, with its own byte credit. Why: one connection per machine shows many
terminals, and one slow terminal must never hold up another, on any
transport (the Unix socket, QUIC, a relay). Consequences: flow control is
ours, not each transport's, and closing a channel detaches.

**D20. OFL-1.1 for bundled font files only** (superseded by D32; accepted, owner, 2026-11-04).
Font files Yori ships may be under the SIL Open Font Licence 1.1, which
D11 doesn't list; code never may. Each bundled font is listed in
`THIRD_PARTY_NOTICES.md` with its licence text. Why: almost every good
monospace font is OFL, and OFL lets fonts be bundled with any software,
sold or not, as long as the font isn't sold on its own and keeps its name
and licence; it says nothing about the program it ships with.
Consequences: the app ships JetBrains Mono (regular, bold, italic, bold
italic) for terminals and IBM Plex Sans for the UI, as the designs do;
`cargo deny` is unaffected (fonts aren't crates); D11's list for code is
unchanged.

**D21. winit and wgpu for the native app, with our own UI layer** (accepted, owner, 2026-11-04).
Supersedes D7. The native app uses winit (windows, input, input methods)
and wgpu (drawing), with our own small UI layer and text rendering. Why:
the GPUI spike only partly passed on Linux:
GPUI 0.2.2 gives no physical key codes and no modifier sides (so no
application keypad mode, and no left and right Option on the Mac); its
X11 backend keeps a 60 Hz timer while a window is visible, against "no
timers while idle"; it can't render offscreen, so `shot` worked only by
reading the window back on X11 and not at all on Wayland; its X11 client
needed an app-side workaround to draw at all without a window manager;
and `cargo deny` found 16 errors in its graph, among them `option-ext`
(MPL-2.0) linked into the app, 12 unmaintained crates, and a forced
`libc` downgrade for the whole workspace. Consequences: we write our own
widgets (sidebar, tabs, panes, pane bar, Jump anywhere, settings), on a
small layout and drawing layer of our own over wgpu, with no widget
library, so the look is the design's (D12); text shaping, rasterising and
fonts come from a permissive library, named and licence-checked in the
second spike, and the glyph
atlas and cell placement are ours; the app is event-driven, with zero
CPU when idle: no timers and no frames when nothing changes; `shot` renders
the window or one pane offscreen to a wgpu texture, on every platform; winit
and wgpu come from crates.io, pinned exactly and moved only on purpose in a
pull request of their own. Both are reached only from the app's `ui` layer,
so the model, the client crate and the terminal code don't depend on them.
Risks: much more to build in part 1 (every widget, layout, the single-line
text field, the input-method plumbing); input methods and keys rely on each
winit backend (the second spike checks them on X11, Wayland and the Mac);
screen-reader support stays for a later gate.

**D22. QUIC by quinn, dialed by device key over raw-public-key TLS, direct paths only until M8** (accepted, owner, 2026-11-05).
Supersedes D6. Machines talk QUIC through quinn 0.11.12 with rustls
0.23.46 on *ring* (both pinned exactly, `=`, and moved only in a pull
request of their own, as winit and wgpu are, D21), behind `yori-net`.
Each side's device key is its TLS key, shown as a raw public key (RFC
7250), never a certificate; each side's verifier takes only an Ed25519
key, and the daemon decides by that key alone. TLS
1.3 only, no session tickets, no resumption and no early data. Two
ALPNs, `yori` and `yori-pair`, and one bidirectional stream per
connection carrying the Unix socket's framing. Only direct paths:
no relay, no hole punching, no port mapping, nothing published; a
connection uses exactly the address dialed. Why: its dependency graph is
a third of iroh's and `cargo deny` clean (iroh 1.4.1 needs a CDLA
licence exception and an `ignore` for an unmaintained crate); a
connection going only where it was dialed makes the harness's shim the
one path between two scenario machines and keeps M4 off networks it
must not touch; and `yori-net`'s API (dial a key at addresses,
accept and learn the peer's key, one ALPN each) is what M8 keeps either
way. Consequences: the relay and NAT traversal are designed in M8,
which may bring iroh in behind the same `yori-net` API; until then a
machine behind a NAT is reached over a VPN, the tailnet or a reachable
UDP port, and the dial error says so. Risks: quinn's limits are
ours to tune, and a lost packet holds up every channel of a
connection for a round trip (one stream), which S-037 measures.

**D23. Shared structure is ordered by its daemon, not a CRDT** (accepted, owner, 2026-11-06).
Supersedes D9. A session's structure (its tabs and splits) is kept by its
machine's daemon, and a machine's pins and groups by that machine's
daemon. A client sends an edit as an intent naming ids,
never positions (`Arrange`, `EditPins`), with the ids of what it makes
chosen by itself at random (that part accepted by the owner, 2026-11-07);
the daemon applies edits one at a time under the grant and
tells every subscriber each change as an event, numbered as every event is.
Two edits that both make sense are both kept (two splits of one pane at once
happen one after the other); one that no longer makes sense (splitting a
pane someone has just closed) is refused, saying what happened (`that pane
was closed on desktop`), so nothing is ever dropped silently. No CRDT
library. Why: the daemon is already the one hub between your devices and the
authority for its machine (D2), "the daemon decides; clients ask"
(D27), and the documents are small trees with a dozen kinds of edit; a
CRDT would put merge decisions in clients, bring a large dependency and a
merge rule we don't choose. Consequences: an edit needs the machine to
answer, so while it isn't answering its structure is read-only in the app
(an edit is refused at once, never queued), and the app keeps the last
structure it was told to show at launch; a tab travels flat, its parts in
preorder, so no side recurses on what the other sent; terminal bytes never
go in it (as D9 said).
*Amended (owner, 2026-11-12; built):* only a
**shared** session's structure is its machine's, as its daemon says
(`SessionInfo::shared`); a solo session's tabs and splits are each
device's own (`layout.json`), never sent, so its edits never wait for its
machine. The daemon still orders every edit of a shared one.

**D24. A program's own mark may name that program; D12 forbids copying interfaces** (accepted, owner, 2026-11-06).
D12 forbids copying other products' *interface*: their icons for actions,
their layouts, their look. Showing a program's own mark to name that
program, which owner requirement 8 asks for, isn't that. A mark is shipped
only if its owner's published brand terms allow that use, recorded in
the app's `SOURCES.md` beside its icons (where from, the terms, the date
checked), drawn unchanged but for size and the pane bar's dulling. Where
the terms don't allow it, say nothing, or haven't been checked, the
program shows **our own mark**: its letters on a rounded square in its
catalog colours. Program names appear only in the catalog file,
`SOURCES.md` and UI text that names a program, never in code identifiers
or docs prose. The first catalog shipped own marks for every entry, since no terms
had been checked; each official mark
comes in a pull request of its own, with its rasteriser crate checked by
`cargo deny` (D11). What "its owner's published brand terms allow that use" means is a
written check: an official source and the file's hash, terms
that allow naming the program at 12–16 px and allow scaling (and the
pane bar's dulling), quoted in `SOURCES.md`; a repository's licence is
never enough for a trademark, and unclear terms mean our own mark.
*Changed 2026-11-10 (owner):* the brand-terms
condition is dropped. Every catalog program shows its owner's own
published mark, taken only from that owner's site or repository (never
redrawn, never from a third-party icon site), converted mechanically
where it breaks the SVG bounds (a style sheet's rules
written as the presentation attributes they set, an editor's
bookkeeping attributes dropped; the same shapes and colours).
`SOURCES.md` still records each mark's source, its hash and the terms as
checked, so it's on record that they weren't met. Where an owner
publishes no file the app can draw (none at all, or one that breaks the
SVG/PNG bounds or draws nothing solid at 12 px), the program keeps our
own mark (since M5e a stroked spark in its catalog colour, not
letters on a square; an editor the generic code icon) until the owner of
Yori supplies one, or a file of their own in `$YORI_CONFIG_HOME/icons/`
(`.svg` or `.png`) is drawn in its
place. *Updated 2026-11-21 (owner):* marks may be bounded
PNGs (up to 256 KiB, 2048 × 2048 px, decoded with the already-pinned
`png` crate) as well as SVGs, and SVG bounds allow bounded `<mask>` and
safe `<filter>` primitives, unlocking official marks for every shipped
catalog entry.

**D25. Releases are signed with minisign; a build trusts only the key built into it** (accepted, owner, 2026-11-10).
A release's `SHA256SUMS` is signed with the owner's minisign key (Ed25519,
prehashed), its trusted comment `yori <version> <commit>`; every build of
`yori` carries the public key (`release.pub`) and installs
nothing whose list it doesn't check, nor a build whose SHA-256 the list
doesn't give, nor a list signed as another version than asked for. Where a
release is fetched from is never trusted: a stand-in folder or a mirror
is checked the same. Verifying uses `minisign-verify` (MIT, no
dependencies, D11); the tests sign with `minisign` (MIT), the pipeline
with the `minisign` tool. A key change ships in a release signed by the
old key.

**D26. Driving is between people, not windows** (accepted, owner, 2026-11-10; refines D4).
D4's one driver is one *person*. Every connection of a machine's owners
(its own socket and each key it trusts as a device) types into a
terminal, and the terminal takes the size of the one that last typed or
resized: on your own there is nothing to take, ask or wait for. With
other people there, one person drives at a time; an Owner takes, an
Editor asks, the driver hands over or back. When the driver goes, nobody
is waited for: the first key from anyone watching who may drive takes
it. Rules that held a terminal for a client that might come back are
removed: each was right for its case, and together they left one person's
own windows locked against each other. "Who typed that?" still has one
answer: a person.

**D27. What the daemon, the client crate, the app and the command line each own** (accepted, owner, 2026-11-11; refines "the daemon decides; clients ask").
The daemon is Yori's lowest layer, running on every machine one person
has. It gives the tools Yori runs on, and stays light. The app builds the
complete experience on it. Each layer owns:

- **The daemon owns four things, and nothing else.**
  1. *Authority:* every permission and every decision about who may do
     what (roles, driving, invites, trust). A client may hide what it
     knows will be refused; only the daemon refuses.
  2. *Facts only it knows, stated plainly:* who did something, what
     became of a request and why, the current state of each session,
     terminal and person, and each change of them, sent to everyone
     entitled to hear it. A client never has to guess, time out or poll
     for them. It sends facts and outcomes as structured values, never
     sentences: the client words them.
  3. *State that must outlive any client:* terminals and their
     scrollback, the trust store, invites, each session's history as raw
     events.
  4. *Settling races between clients:* two first keys at once, the order
     of asks.

  Its cost follows what happens in its terminals, not what a client
  shows. It sends events only when something changes and never polls. It
  has no timers for display and keeps no state for one client's UI. Its
  memory is bounded.
- **The client crate** is the plumbing every client shares: the protocol
  and its versions, reconnecting and subscribing again, and turning
  events into a model. Anything the app and the command line both need
  lives here, so the two can't disagree (a member's colour from their
  key, for one).
- **The app** owns the experience:
  - what a person sees and does: wording, layout, how long a note
    stays up;
  - workflows (holding a question until nothing else is open, a guard
    before "Let in" takes a click);
  - preferences and layouts;
  - searching and grouping (the history view);
  - combining several machines into one view: each daemon knows only
    itself.
- **The command line** offers the app's capabilities, built on the client
  crate.

Where something goes is the first of these that answers yes:

1. Could a wrong value in a client let someone do more than they may?
   The daemon decides.
2. Does only the daemon know it, or know it for sure? The daemon sends
   it as a fact.
3. Must it outlive the app, or be the same for every client? The daemon
   keeps it.
4. Would the app and the command line disagree if each worked it out?
   The client crate.
5. Is it how something looks, reads or flows? The app.

**D28. The relay is Yori's own: QUIC datagrams to it, TLS over TCP where UDP is blocked, keys proved in the protocol** (superseded by D33; accepted, owner, 2026-11-17).
Carries on from D22, which left the relay to M8. M8 chose a
relay of our own over bringing iroh in: `yori relay`, a part of `yori`
whose code is the `yori-relay` crate, speaking a protocol of ours
(the protocol and a machine's end of it are `yori-relay-protocol`). A
machine holds one QUIC connection to its relay (ALPN `yori-relay`) and
each relayed packet goes in a datagram, so a lost packet holds up
nothing and is sent again only by the QUIC inside; the same frames go
over TLS on TCP when UDP gets no answer within a second.
The relay's TLS is a web certificate or a pinned key, never a device key:
a machine proves its device key in the protocol, by signing the relay's
challenge with bytes exported from that TLS session, which works the same
over both transports. The relay passes packets only between the two ends
of a dial, by numbers that mean something on one connection only, so it
needs to read nothing of a packet. Why: the dependency graph stays small
and `cargo deny` clean (three crates added to what ships: `tokio-rustls`
for TLS over TCP, `rustls-native-certs` for the system's roots, and
`rustls-webpki`, which rustls already used, named for reading the key in a
certificate; `rcgen` in tests only), and the relay is small enough to run
anywhere. D22's "direct paths only" stands until `yori-net` sends QUIC
through a relay, whose design (a socket of our own beneath quinn) is that
task's to record: D29. Amended (owner, 2026-11-17/18;
relay protocol 2): TLS over TCP starts as an HTTPS
request upgraded to the frames (HTTP/1.1's ALPN, `GET /yori-relay`,
`Upgrade: yori-relay`, `101`), inside TLS the relay ends, on its own
machine with nothing in front of it, so a firewall that doesn't decrypt
sees ordinary HTTPS. A key's proof names the relay as the machine
checked it (its name or its pin), which a relay takes only for itself,
and stays bound to the machine's own TLS session with the relay over
TCP as over QUIC. A machine never goes through a web proxy, and says so
plainly where nothing gets out, as it does when something on the
network reads encrypted traffic (owner, 2026-11-18: keep the networking
simple). A relay given no certificate makes and keeps a key of its own
and signs a certificate for it, so `rcgen` ships now (MIT or Apache-2.0,
ring only, pinned exactly), and the request is read with `httparse` (MIT
or Apache-2.0, no dependencies, pinned exactly).

**D29. A relay is reached beneath quinn: one QUIC connection between two device keys, whichever way its packets go** (superseded by D34; accepted, owner, 2026-11-17; the design as built, for the owner's review).
Carries on from D22, whose "direct paths only" ends here; everything else
in it stands. `yori-net` gives quinn a socket of its own. quinn sends to
and hears from one stable address for each machine reached through a
relay (240.0.0.0/4, which is no machine's), and the socket sends each
packet to a direct address or through the relay: the handshake, the
device keys, the ALPNs, the limits and the timers don't know. A listener
reaches its relay from its one UDP socket, through a second endpoint
beside its own, so the relay sees the address its direct traffic comes
from (which going direct, needs) and a listener that closes can
still say so through the relay. A dialer holds one connection to each
relay, with one dial to each machine there; each connection it dials has
an endpoint of its own on a socket that sends on that dial, as a direct
dial has one on a UDP socket, so a connection ends the same way on either
path. A dial races every direct address and the relay, each its own
handshake, and keeps the first to finish. A connection made through
a relay keeps to 1200-byte packets for good. `yori-net` doesn't depend
on `yori-relay-protocol` (which depends on it for device keys): it asks
for a relay through a trait, `relay::Relay`, that the machine end there
implements, and whoever dials or listens hands one in. Why beneath quinn
rather than a second endpoint and quinn's own migration: quinn moves a
connection only when the dialer's address changes, so a listener couldn't
move one; here the path is the socket's choice at both ends. A relayed
connection that goes direct is a new connection on that path (D30).

**D30. A connection through a relay goes direct by probes only its two ends can make, on a new connection for each path** (the owner's answer; built).
Carries on from D29. Once the daemon at the end that accepted a
connection through a relay lets the other end in on the client protocol
(D27; never a pairing), the two ends tell each other every address they
have (their interfaces' at the socket's port, and the one their relay
sees them at) in QUIC datagrams of the connection itself, which
`yori-net` alone sends and reads: inside the encryption, never through
the relay in the clear, and never seen by the daemon. The end that
dialed tells nothing until it hears the other's. Each end then pings the
other's addresses, a few rounds at once, straight over UDP from the
socket that reaches the relay; the first address whose pong comes back
is the path. A ping from an address the other end didn't tell is tried
too (its network's address toward this end, which it can't know).
A probe is tagged with HMAC-SHA256 under a key both ends export from the
connection's TLS session, so a relay or a stranger can't make one, and
an end never takes its own sent back. A ping carries a random challenge
that its pong must carry back from the address the ping went to, so a
pong proves the other end got the ping there: a path is never taken on
the word of where a ping came from, whose source anyone can make up,
not even the other end's own word. Why probes of our own rather than
QUIC's path validation: quinn validates a path only for an address it
sees change, and a connection through a relay has no address of the
other end's at all (D29).

**Each path is a connection of its own.** The end that dialed moves the
connection by dialing the path anew: straight to the address, out of the
socket whose probes found it, or back through the relay; a full
handshake with the two device keys, on the ALPN `yori-move`, let in by
the other end's daemon by its key exactly as any dial (D27: the daemon
decides; nothing a fresh dial wouldn't get). On it, the connection it
carries on is named by 16 bytes both ends export from the first one's
TLS session. Nothing changes until the end that dialed hears the other
end answer there: a move turned away, unanswered or on a path that dies
is given up, and the connection goes on where it was. Then it carries
on on the new connection and says so; the other end switches and closes
the old one (a close from the end that dialed could overtake that word).
A move has places of its own and inherits the one it takes over, so a
key with every place taken still moves. Each data frame says where in
the stream it is, so bytes sent again after a move are passed over and
none is lost; a stream that carries what none does ends its
connection. Beneath the client protocol, `yori-net` frames the one stream
so each end keeps what it wrote until the other acknowledges it, and writes
again after a move from the first byte the other lacks: what was on its way
on a path that died arrives too, and nothing twice. The daemon and the
client crate see one connection: nothing reconnects, no attachment ends, no
key is lost. Why a new connection rather than moving one beneath quinn, as
first built: a QUIC connection keeps its connection ids whatever path it
takes, so an observer on two networks could tell it was the same one (the
owner chose this on that ground); a new connection shares nothing on the
wire with the last, and needs no change to quinn. Why below the client
crate's reconnecting rather than through it: a reconnect ends attachments
and drops what was typed meanwhile, which a change of path must
never do. Each connection keeps to one path for its life (quinn's migration
is off for these at both ends; a straight arrival is taken as a move only
from where its pings came): one through the relay sends at most
1200-byte packets, and one dialed straight looks for bigger ones (path
MTU discovery), sends only from the local address it was first heard
on, and has connection ids tagged as its own, so what comes back to one
socket from one address reaches the connection it is for. A probe's id
is that of the pair of sockets it goes between, so no ping leaves a new
network with an id another network saw, and a path's ids can't change while
it lasts; a path whose address the machine moved away from stops, and the
connection goes on through the relay and on a new connection from where it
is now. While direct, the path is pinged every second; once no pong has come
back for 3 s, or the connection's own packets go unacknowledged that long,
the connection moves back to the relay. A try starts every 5 minutes while
relayed, and when either end's addresses change, never sooner than 30 s
after the last; an address that never answered waits for the retry. A
connection gone direct needs nothing of the relay and outlives it (the
owner wants it done the right way); and a home that is an
owner of a machine first reached by a `y1:` address keeps the addresses it
told and dials it there too, so it is reached directly while its relay is
down. Those addresses are where to try, never who answers: TLS proves the
key.

**D31. A machine's connection to its relay follows it to a new network: a new connection takes the old one's place by a secret only the two hold; each keeps to where it was heard** (the owner's answer, 2026-11-18; built).
Carries on from D28 and D30. The relay never carries a connection to
another address (its migration is off), so before this a machine that
moved lost its place at the relay until its connection was given up as
silent, and every connection carried through it ended. Now each
connection a relay takes is given a secret in `Proved` (32 random bytes,
the relay protocol's version 2). A machine whose own addresses change
connects again from where it is now and proves, with its key, an
HMAC under that secret over bytes the new TLS session exports; the relay
hands that connection's place, its listening and every dial with its
numbers, to the new one and hangs the old one up, and the machine's end
swaps the two beneath the connection's holders. A listener's place and a
dialer's alike: nothing through the relay ends, and nothing above the
relay protocol notices. Why a secret per connection rather than the key
alone: the key may hold several connections at a relay (a daemon, the
app, each `yori attach`), and only the one that was there may be taken
over; why an HMAC over exported bytes rather than the secret
itself: a proof is good only on the connection it was made on, to the
relay whose certificate the machine checked there, so nothing seen or
replayed takes a place, and a secret is never sent twice. The place
keeps its key's count, so a key at its limit still moves. Each
connection to a relay, at the machine, sends only from the local address
the relay's packets for it came to first (told apart by the ids in its
handshake packets, since every connection to the relay shares one
socket), so the connection left behind sends nothing from the new
network and an observer there sees only the new one (as in D30).
And a daemon that comes back on its port without having closed its
connections (it crashed) is felt at once: its listening endpoint's
stateless-reset key and connection-id key are made from its device key,
so the daemon there now resets each old connection the moment its peer
sends, where quinn's random keys made it drop them as noise and the peer
waited out its quiet time.
A take-over lost before its machine heard `Proved` (its network gone
again, a crash, a reset) ends nothing either (the
owner's answer, 2026-11-18): until the new holder says `HoldsSecret`
the relay takes the place over with the secret before too, and keeps a
place whose holder went quiet for its grace (about 90 s, told to the
machine in `Proved`), while one whose
machine said `Leaving`, or whose holder the relay hung up on, ends at
once; the machine makes its take-overs again with the
secret it holds, gives up one under way when it moves again, and keeps
its connection through one that came to nothing. Each take-over is
numbered, and a place is taken only by a higher number, so a take-over
the machine gave up on that reaches the relay late never takes the
place from the one after it. Why not the old secret for exactly one
more take-over: the one made with it can be lost too, and a second move
mid-way is the case to survive; the secret before lets in nobody new,
as only the machine and the relay held it and it counts only beside a
proof of the key. And what the old connection was told and the machine
never heard is put right, not left to time out: right after `Proved` the
relay says what the place has (`Place`: its listening and every dial as
it is), the machine squares what it knows with that, nothing is taken
back at a take-over, and a place's dial rate and dials' answer times go
with the place whichever connection holds it, while a connection whose
place another holds acts on it no more. One rule, for every gap a move
leaves (review of the hand-over, 2026-11-18). A dialer's place takes a fresh
UDP socket on each network too (the owner's
answer, 2026-11-18), so its port links no two networks; a listener keeps
the one it listens and tells its peers on. Since 2026-11-24 that is a
socket for each local address within each epoch of its interface, bound
to that address alone: the process's looks find each interface's epoch by its
fingerprint (its carrier, a gateway of a family replaced, a router's
hardware address), the system's word only waking a look, and a
socket whose epoch ended, whose interface went or whose address left
closes silently at the look that sees it, gate first, its connection to
the relay over TCP closed with one reset (the one thing sent that could
link two networks, which the owner accepted). Why a socket
per address and not one moved off: a socket bound to one address can't
send from another, so nothing need be pinned, stopped or checked
afterwards; and a change on one interface touches only its sockets, the
connection to the relay moving only when its own socket closes, the send
rule fails for its pair, or the relay stops answering. A
direct path's keepalives go on the path, out of the socket that proved
it, by that pair of sockets' ids, so it lasts while it works (the
owner's answer, 2026-11-18), and a path whose socket closed goes back to
the relay at once. Since 2026-11-24 one send rule decides every flow at both ends, on a pair of a
local address and a destination: the address still on the machine (a
dialer's socket's in its epoch), and both the route for new traffic there
and the route from that address leaving by its interface; a pair failing
it is silenced at that look in every socket wrapper, the listener's
too, before anything else is done, so nothing goes around a tunnel the
person turned on. Why the interface and not the address the system
prefers: one interface holds several addresses (IPv6 privacy addresses
rotate daily), and the preferred one changing moves nothing. Why the
route from the address as well as the route for new traffic: a policy by
source sends a bound address's packets elsewhere than the system's
choice for new traffic, and only a lookup by source and destination sees
it. Why one filter of pairs in each socket wrapper and not checks in each
sender: every transmit passes it, whoever made it (a closing
connection's `CONNECTION_CLOSE`, a straight connection's reply), so no
sender can forget it; and a pair not yet evaluated sends nothing, so
nothing goes before the rule has been asked. Why the system's word is
heard once for the process, by a handle its entry point makes and passes
in (the daemon, `yori`, the app through the client crate's options),
never one found in a module: it is one machine's networks, a socket a
watch is no better than one read, and the system sits at the edge like
the network and the clock, given to what needs it; a test gives its own,
or none. A network that never settles is backed off, its new sockets and
take-overs no sooner than a gap after the last, growing to 8 s, well
inside the 30 s a relay keeps a quiet place at the least.
A listener is the exception to keeping each connection to where it was
heard, as it is to the fresh socket (the owner's answer,
2026-11-19): after a move that keeps its address,
its old connection to its relay and its direct connections keep their
connection ids on the new network until the take-over replaces the
first (whose close may go out there) and the other end the rest, for
longer than 3 s while they still work there; the end that dialed moves
a path that stops working. Why: the listener's port, which it keeps on
every network, already links its networks, so those ids show nothing
more of it, and what they carry stays encrypted.

**D32. OFL-1.1 for bundled font files only** (accepted, 2026-12-05; supersedes D20, whose rule it keeps, with the fonts the app ships now).
Font files Yori ships may be under the SIL Open Font Licence 1.1, which
D11 doesn't list; code never may. Each bundled font is listed with its
licence text in the app's notices. Why: almost every
good monospace font is OFL, and OFL lets fonts be bundled with any
software, sold or not, as long as the font isn't sold on its own and keeps
its name and licence; it says nothing about the program it ships with.
Consequences: the app ships JetBrains Mono (regular, bold, italic, bold
italic) for terminals, Manrope (regular, medium, semibold) for the
interface by default, and IBM Plex Sans (regular, medium, semibold) for
the interface as a setting and for the outline of the app's icon;
`cargo deny` is unaffected (fonts aren't crates); D11's list for code is
unchanged.

**D33. The relay is Yori's own program: QUIC datagrams to it, TLS over TCP where UDP is blocked, keys proved in a contract of its own** (accepted, 2026-12-05; supersedes D28, whose decision it keeps, with the relay's crates as they are now).
The relay is a program of our own, `yori-relay` (the `yori-relay-program`
crate, running the relay library, the `yori-relay` crate), not something
brought in. It speaks a contract of ours: the frames, the handshake, the
key rules, pins, ids and packet size are `yori-relay-protocol`, which
depends on no Yori crate, and a machine's end of it is
`yori-relay-client`. `yori relay` runs the same program
until the hosted relay runs `yori-relay`, then says where it went.
A machine holds one QUIC connection to its relay (ALPN `yori-relay`) and
each relayed packet goes in a datagram, so a lost packet holds up nothing
and is sent again only by the QUIC inside; the same frames go over TLS on
TCP when UDP gets no answer within a second. TLS over TCP starts as an
HTTPS request upgraded to the frames (HTTP/1.1's ALPN, `GET /yori-relay`,
`Upgrade: yori-relay`, `101`), inside TLS the relay ends, on its own
machine with nothing in front of it, so a firewall that doesn't decrypt
sees ordinary HTTPS. The relay's TLS is a web certificate or a pinned key,
never a device key: a machine proves its device key in the protocol, by
signing the relay's challenge with bytes exported from that TLS session,
which works the same over both transports, and the proof names the relay
as the machine checked it (its name or its pin), which a relay takes only
for itself. A relay given no certificate makes and keeps a key of its own
and signs a certificate for it. The relay passes packets only between the
two ends of a dial, by numbers that mean something on one connection
only, so it needs to read nothing of a packet. A machine never goes
through a web proxy, and says so plainly where nothing gets out.
Why: the dependency graph stays small and `cargo deny` clean
(`tokio-rustls` for TLS over TCP, `rustls-native-certs` for the system's
roots, `rustls-webpki` for reading the key in a certificate, `rcgen` for
the relay's own certificate and `httparse` for the request, the last two
pinned exactly), the relay is small enough to run anywhere, and a relay
that stands apart from the daemon can be released, run and changed on its
own. D34 records how a machine reaches it.

**D34. A relay is reached beneath quinn: one QUIC connection between two device keys, whichever way its packets go** (accepted, 2026-12-05; supersedes D29, whose decision it keeps, with the crates' edges as they are now).
Carries on from D22, whose "direct paths only" ends here; everything else
in it stands. `yori-net` gives quinn a socket of its own. quinn sends to
and hears from one stable address for each machine reached through a
relay (240.0.0.0/4, which is no machine's), and the socket sends each
packet to a direct address or through the relay: the handshake, the
device keys, the ALPNs, the limits and the timers don't know. A listener
reaches its relay from its one UDP socket, through a second endpoint
beside its own, so the relay sees the address its direct traffic comes
from (which going direct needs, D30) and a listener that closes can still
say so through the relay. A dialer holds one connection to each relay,
with one dial to each machine there; each connection it dials has an
endpoint of its own on a socket that sends on that dial, as a direct dial
has one on a UDP socket, so a connection ends the same way on either path.
A dial races every direct address and the relay, each its own handshake,
and keeps the first to finish. A connection made through a relay keeps to
1200-byte packets for good. `yori-net` takes the relay's contract
(`yori-relay-protocol`) for the key rules, pins, ids and packet size a
machine at a relay keeps to, and asks for a relay through a trait,
`relay::Relay`, that a machine's end of the relay (`yori-relay-client`)
implements; whoever dials or listens hands one in. Why beneath quinn
rather than a second endpoint and quinn's own migration: quinn moves a
connection only when the dialer's address changes, so a listener couldn't
move one; here the path is the socket's choice at both ends. A relayed
connection that goes direct is a new connection on that path (D30).

**D35. Usage reporting is anonymous, and on until turned off** (owner decision, 2026-12-23).
Supersedes D13. Only the app reports, to Yori's own private collector, and
its setting turns that off. The daemon reports nothing: it keeps one random
usage ID for its machine and tells it to the machine's owners, so a machine
reported by several installs counts once ([M9f](gates/M9f.md)). The ID is
never made from, or linked to, a name, address or key.

**D36. MPL-2.0 and Blue Oak 1.0.0 for the separate browser tools package only** (accepted, 2026-12-28; gate [M10h](gates/M10h.md); extends D11).
The pinned browser tools package (`yori-browser-tools-<os>-<arch>.tar.zst`,
containing the official Node.js runtime and `chrome-devtools-mcp`) may include
`axe-core` (MPL-2.0, bundled inside `chrome-devtools-mcp` for Lighthouse
accessibility audits) and `minimatch` (Blue Oak 1.0.0, bundled inside Node.js),
neither of which is in D11's default crate list. Why: shipping the official,
unmodified Node.js runtime and `chrome-devtools-mcp` removes Node.js as a user
prerequisite while preserving the full official tool surface without maintaining
a fork. Consequences: both components ship strictly unmodified inside the
separate out-of-process browser tools package, never linked into Yori's Rust
binaries; the package carries their full licences and upstream source links in
`licences/NODE` and `licences/NOTICE`; D11's crate policy and `cargo deny`
remain unchanged for all Rust code.
