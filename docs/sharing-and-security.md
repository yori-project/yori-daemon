# Sharing and security

Status: **Draft**. Roles and control on the local socket are **Built**, and
so are grants and the role table below, as the daemon enforces them
(sessions.md, Sessions). Device keys, fingerprints, the trust store and
grants by key are **Built**, and so are the QUIC transport between machines,
pairing with a code, with machines found on the LAN, and invites and key
codes. From M6: inviting to another machine's session, role changes,
asking and handing over, what a member learns and the session history; from
M7: the authority of a call from inside a terminal.

Sharing a terminal means letting someone run commands as you on your
machine. Every decision here starts from that. So, for one, any process of the
daemon's user may stop it (`yori stop` sends a signal, which the kernel
lets that user send): a program in a shared terminal could already kill
the daemon or read `device.key`, so a check in `yori stop` would protect
nothing. Its terminals keep running in their holders either way.

## Identity

- **Device key.** Every Yori home (`YORI_HOME`) has an Ed25519 key pair,
  made by its daemon on its first start and stored in
  `YORI_HOME/device.key` (PKCS#8 PEM, 0600): one device per home, so the
  app and the CLI of a home share it with its daemon. The
  public key is the device's identity and its network address (QUIC
  endpoints are dialed by public key). A key that can't be read turns
  networking off until `yori key --new` replaces it; a lost one is made
  again, and every machine that trusted the old one must pair again; there
  is no rotation.
- **Chat key and relay key**. The
  device key signs nothing of chat but two bindings, each once: a home's
  chat key, made and kept by its clients, and a relaying machine's relay
  key, its daemon's. Each binding signs a label that names the use and
  the key, so neither key passes for the other, and everyone in a chat
  checks it for every device added and for the chat relay
  (`crates/chat`). A chat key is trusted exactly as its device is.
- **Where a home's chat keys live**: in
  `YORI_HOME/chat/` (0700, every file 0600), which only the home's
  clients open, never a daemon: the chat key (made the first time a
  client of the home opens a chat), each chat's MLS state, the secrets
  of key packages not yet used, and what the home keeps of each chat, in
  plain text (whoever reads the home reads `device.key` and the chat
  key too). One client works the folder at a time: each step locks it
  (`chat/lock`) and lets go before anything it made leaves for the
  network, so the app and a `yori chat` never seal from one state (a key
  used twice). A step cut short (a crash, a failed write) leaves what it
  took to be taken again: the chat's state is written before the key
  package a join used is deleted, and a leaving is kept before the
  chat's state goes. A machine whose own clients never open a chat holds none
  of this (its `chat/` holds at most the devices its invites let in).
  After `yori key --new` the chat key is made anew and the old one's
  state deleted.
- **Usage ID** (`YORI_HOME/usage.id`, 0600). 16 random bytes for the app's
  anonymous usage counts, made the first time an owner's client asks. It
  isn't an identity: it proves nothing, is made from nothing (the device key
  included), and the daemon tells it only to the machine's owners, and sends
  it to no host. The same answer tells them the system the daemon was built
  for (`macos`, `linux` or `windows`), never its version. As with everything
  in the home, someone who can type in a terminal shared with them runs
  commands as you, so can read the file: they could then tell this machine's
  reports from others', or send false ones.
- **Fingerprint.** The first 8 bytes of SHA-256 over a fixed label and the
  public key, shown to people as four groups of four hex digits
  (`4f2c 91d0 77ab a91e`), or first and last four (`4f2c…a91e`). Shown by
  `yori key`, in member lists and presences (members' only: none for the
  local socket), in the first-run screen and the share dialog. It is a
  label: commands take a unique prefix of at least 8 digits, and TLS
  proves the key itself.
- **The trust store** (`YORI_HOME/trust.json`, 0600, JSON, `"format": 1`):
  `devices` (Owners of this machine), `members` (roles in some sessions),
  `machines` (whom this home dials) and `invites`, every entry by key.
  Only the daemon writes it, each change before it takes effect; a newer
  format, or one requiring a feature this release lacks (its
  `"required"`), lets nobody in (fail closed). What a later release wrote
  that this one can't read is kept and written back, and an entry holding
  it is never acted on: a key behind it isn't let in, and nothing it may
  grant is taken away for it. A device or a member that reaches this
  machine through its home relay has `through_relay: true`, and an
  invite made for someone outside its networks `anywhere: true` (both
  left out otherwise). Names in it are local labels, made
  unique here, never taken from what a peer says later,
  never read as a fingerprint or a key, and never this machine's own
  user's name. A `machines` entry is its key,
  name, the addresses it is dialed at, what it gives this home, since
  when, and four optional fields, absent when there's nothing to say (so
  the format stays 1, and a store written before them reads as none; what
  a build from before relays drops of them is kept in `trust-aside.json`
  and put back on upgrade, never to an entry that build removed or made
  again):
  `relay`, its home relay and whether this home dials it through it
  (`{ "at": "relay.example.org", "on": true }`; one this release can't read,
  written by hand or by a later build, is dropped from that machine alone,
  said in the daemon's log, and the machine tells its owners' homes its
  relay again as they connect), `refused`, what it said when it refused this
  home's key, `last_seen`, when a client of this home last reached it
  (seconds since 1970 by this daemon's clock, written at most every 30 s per
  machine), and `ssh`, its **SSH address** (`{"address": "alice@build",
  "port": 2222}`, the port only when one was given): how this home reaches
  it over SSH to open its folders in an editor, recorded by every `yori
  connect` that installs or updates it (the destination and `--port` it was
  run with) or set with `yori machines ssh` or the app's SSH address card
  (`MachineSsh`, on this machine's own socket only, never from the network:
  another device of the owner has its own home and sets its own). The daemon
  refuses one past 255 bytes; one with anything but printable ASCII
  (whitespace, control characters, and invisible Unicode such as bidi
  overrides, zero-width characters or a byte-order mark, which would show a
  person one address and give ssh another); one starting with `-` (never
  read as an ssh option); one made only of hex digits, 8 or more in pairs
  (an editor's remote authority, `ssh-remote+…`, may read such a host as
  hex-encoded settings, which could carry a leading `-` past the rule
  before); and port 0, changing nothing. A file holding one that can't be
  (written by hand, or by a build whose rule was looser) loses only that
  machine's `ssh`, said in the daemon's log, and is otherwise read as it is;
  the next write leaves it out. A build from before `ssh` ignores it, and
  drops it at its next write of the store. Nothing runs ssh with it but an
  editor this home's app starts on this machine, its `remote` form given the
  address, the port and an absolute folder each in one argument.
- **Account (optional).** A hosted account binds device keys to a person
  and to teams by issuing a short-lived **device certificate**: "key K
  belongs to user U, member of teams T, until time X", signed by the
  service. Daemons that opt in to account trust accept those certificates.

## How a connection gets a role

A daemon accepts a network connection only if one of these holds, checked
in this order:

1. **Paired device.** The peer's key is in `trust.json` with a role.
   Owners pair their own devices as Owner.
2. **Invite.** The peer proves it knows a live invite's key code, both
   people confirm the code on their screens, and its key is recorded as a
   member with the invite's role in its session, so later connections need
   no code again (until the owner removes them). Built (below).
3. **Account certificate.** The owner enabled "people in team T may join
   session S as role R" and the peer presents a valid certificate for T.

Anything else is refused before any session data is sent. Roles are never
taken from the client's messages. Built: a key in
`devices` is Owner of this machine (but for restarting the daemon and
adding trust, which only this machine itself may do), a key in
`members` has exactly the roles its entries give, a key in both is Owner
of the machine, and the grant changes live as the trust store does:
removing a session or a key cuts its connections off from it at once,
before the removal is answered.

### A call from inside a terminal

**Built**. This machine's own socket is open only to its user, so
a connection on it is **Owner of the machine**, as ever, with one
exception: a connection made by a process running inside one of the
daemon's terminals acts as that terminal's **starter**. The daemon reads
the connecting process's pid from the socket's peer credentials
(`SO_PEERCRED` on Linux, `LOCAL_PEERPID` on macOS) and that process's
environment from the system (`/proc/<pid>/environ`, `KERN_PROCARGS2`),
and takes the first `YORI_TERMINAL_TOKEN` there: when it is one of its
terminals' tokens, the connection has that terminal's starter's grant,
read from the trust store now (a terminal started on this machine's own
socket or by one of its devices: Owner of the machine; one Kai started:
Kai, with his roles in his sessions and nothing else), never more than
the socket's. A starter the trust store no longer knows is refused at
the greeting. Who a terminal acts as is kept with its token in its
record (`state/terminals.state`), written before its holder is asked to
start its program; a start whose record can't be written then is
refused, and nothing is started. So a token the daemon has a record of
is never taken for a process outside every terminal: a connection its
program makes before the terminal is listed waits for the start to
settle, and then acts as its starter (one still starting after 30
seconds is refused at the greeting, saying so, and may try again); a
terminal being ended, or whose start was given up once its program may
have run, acts as its starter; and a planned restart or a crash in the
middle of a start leaves the next daemon the record, which adopts the
terminal as its starter's for its life. A terminal's holder says its
token as a daemon takes it over (or reaches it again, if it answered
late), so a record lost, damaged or carrying another token is set right
from the holder's word, with the starter the sessions file names for
that token (its entry keeps the token's hash, so an entry found at the
terminal's address that is another terminal's is never taken for its
own); a terminal no file names a starter for has every call from inside
it refused, never taken for the owner's. A terminal's token, when its
program ends, is kept as an ended terminal's with its starter (the
newest 4,096, written down with the records, so a restart or a
hand-over keeps them): a process it left acts as that starter still.
And every token a daemon makes is signed with its home's token key
(`terminal-tokens.key`), so a token of its own that names no terminal
it knows (one that ended before the newest 4,096, or whose record is
lost while its holder isn't answering yet) is refused at the greeting,
saying so, never taken for a process outside every terminal. A token it
didn't make (another home's, a made-up one, or one 0.1.1 made, which
signed none) is outside, as no token is. No message names the caller: a token is read from the calling
process, never from what it sends. So an agent in Kai's terminal
(`yori run`, `send`, `keys`, `read`, `wait`, and every other command) can
do what Kai may do, and an Owner's agent what an Owner may.

`--on` from inside a terminal is refused by the command line: an
agent orchestrates its own machine, since another machine would see only
this home's key, not the caller's starter.

## Invites

Built (protocol.md, Joining with a key code).

- **An invite is a record** in the inviting daemon's `trust.json`: its id,
  session, role (Viewer, the default, or Editor; never Owner), expiry
  (10 minutes by default, 1 s to an hour), one use, joins taken, and its
  key code's verifier, salted for that invite. Nothing is signed: the
  daemon checks its own
  record, which revoking deletes. Only an Owner of the machine
  invites. At most 256 live invites.
- **Key code (local, no account):** three words from a list of 1024 written
  for Yori and two digits (`otter-lamp-49-river`, about 36 bits), shown once
  to the person who invites. The daemon keeps a verifier: a hash of the
  code with a random salt of that invite's own, so no table worked out once
  reads every invite's. The joiner never sends the code: it proves it knows
  it inside TLS (`yori join <code> --at <address>`, or without `--at`
  found on the LAN by a 16-bit tag of the code, which a machine announces
  only while someone waits on that invite), bound to that TLS session,
  and the daemon checks the proof in constant time. Anyone on the LAN can
  announce a tag and answer as the inviter: they learn the code, and the
  six digits both people compare still keep them out.
- **A code is revealed to whoever the joiner reaches.** The joiner can't
  know the inviting machine's key, so whatever answers its dial holds what
  the proof is bound to and can test every code against it offline, in
  minutes. Treat a key code as known to whoever answers the join (as a
  leaked or overheard code is): the six digits both people compare are what
  keep someone who learned it out, and an invite is short-lived and lets one
  join in. The verifier is as sensitive as
  the code (it is enough to make a proof): it is only in `trust.json`
  (0600) and goes with its invite, the moment it is used, expires, is
  revoked or taken away (one that expired while no daemon ran goes when the
  daemon next starts, before anything reads the store).
- **Leaving gives up access** (the
  owner's decision). A member who leaves a session for good (`LeaveForGood`:
  "Leave" on a "Shared with you" row) gives up their own key's role there;
  the daemon decides, and nothing else of theirs or anyone's changes.
  They are answered before the daemon, left with nobody to let in, stops
  listening. Joining again needs a new invite. Removed by an Owner instead, a
  member's open connections are closed saying why, at the transport too,
  so their app drops the session at once.
- **Both people confirm.** The joiner and the inviter run the pairing
  exchange and compare six digits on their screens; the inviter's `yori
  invite` asks "kai (4f2c…a91e) wants to join pair as an editor: does their
  screen show 482 · 913? [y/N]", the joiner's `yori join` asks the same of
  the inviter's screen, and only two yeses let the joiner in. The joiner
  doesn't know the machine's key in advance, so this is what stops a man in
  the middle. If nobody waits at `yori invite`, a join is
  refused.
- **No oracle, and guessing is slow.** A wrong, expired, used-up or
  taken-away code is refused in the same words, with nothing recorded
  (and so, by the joiner, is any code at a machine with no live invite,
  which refuses it as a pairing); a salt taken with no
  proof back counts as a wrong code; after a wrong code an address waits
  10 s, and the machine takes at most 10 wrong codes a minute
  from everyone. An invite takes three joins, each written down once its
  key code is proved, before the joiner is given anything the six digits
  could be worked out from, and none given back however it ends: a joiner
  that hangs up, an inviter cut off and a daemon that stops cost one too.
- **Invite link (hosted, M8):** `yori.dev/j/<id>` resolves, after sign-in, to
  an invite the service holds for the owner's daemon; signed tickets may come
  with it. The link is useless without signing in.
- **Revoking** an invite (`yori invite rm`) deletes its record, refusing a
  join with it in progress; removing a member (`yori trust rm`) deletes
  their key from `trust.json` and ends their connections at once,
  each closed saying why. The removed member's home keeps what it was told
  with that machine (`refused` in its `machines` entry), so its CLI and app
  say that machine no longer trusts it and stop dialing it, though the
  machine, left with nobody to let in, may not even answer any more; an
  unknown key is told nothing it isn't told today.
  A session that ends takes its invites, and its members' roles there, with
  it; a member with no session left is removed.
- **Inviting to another machine's session.** An Owner of a
  machine invites to its sessions over the network too, as the protocol
  always allowed (`Invite` from an Owner of the machine): the app's Share
  dialog asks through the client it keeps of that machine, and `yori invite
  <session> --on <machine>` dials it. The key code is that machine's, the
  joins are asked about and confirmed where the invite was made (the app's
  dialog, the `yori invite` window), and the line the joiner runs names the
  address this home dials that machine at first (`yori join <code> --at
  <address>`, "or another address of studio they can reach"). Nothing new is
  allowed: an Owner device could already do this with the protocol.
- **The Share dialog and the key code**. The code shows
  in the dialog, and goes on the clipboard only when Copy is clicked (the
  app's own write, never a program's). It is never written to a log, the
  app's files or `layout.json`: the app keeps it in memory while it waits
  on the invite, and the automation socket's `state` (the user's own,
  0600) carries it for the stories. The dialog is drawn only where this
  home is an Owner of the session's machine, a courtesy: the daemon
  decides every invite, role change, removal and revocation.
- **Changing a role** (protocol 19, `MemberRole`). An Owner
  of the machine, from the Share dialog or `yori trust role <who>
  --session <s> viewer|editor` (`--on` another machine), changes a member's
  role in a session where they have one, never to Owner. It is written to
  `trust.json` first, then reaches every connection of that key before it
  is answered: lowered to Viewer while driving, they stop driving there
  and then, and every watcher is told. "Remove" in the dialog asks first,
  saying what it ends (`Untrust`'s preview), and removes them from that
  session only; "Revoke" takes an unused invite away without asking.
  The member's own clients are told their new role there (protocol 20,
  `Change::Role`, only to that member's subscriptions), and a driver
  lowered is told by whom, as every watcher is (`ControlMoved`): the
  Owner by name only if their device is in the session, else "an owner",
  so no device's name or fingerprint reaches a member who wasn't shown it.
  Who ended or removed a terminal is told a member otherwise: an owner
  is always named by this machine's name, whether or not their device
  is in the session, never by their device or fingerprint (protocol.md,
  A checked end); and a checked end of a member's counts the owners as
  one person by that name.
- **Who is told that who has access changed** (protocol
  20, `AccessChanged`). Whenever the trust store's devices, members or
  invites change (made, revoked, used, expired, a failed join counted; a
  member added, removed, renamed or given another role), the daemon tells
  every subscription of an Owner of the machine, and only those: an
  event with nothing in it, after which an Owner's client asks `Trust`
  and `Invites` again, which only an Owner may. A member is never told
  it, nor anything of who else has access beyond the sessions they see.
  An invite's time left is the machine's own count (`expires_in`), so no
  client decides by its own clock whether an invite still works: the
  daemon does.

## Pairing (no account)

Built (protocol.md, The pairing exchange).
Two machines find each other on the LAN (below) or are dialed by address,
and are paired by matching a six-digit code shown on both screens
(`482 · 913`):

- **A window.** An owner of the machine that will let the other in runs
  `yori pair` there (at the machine, or from another of its devices). It
  opens a pairing window for 5 minutes or one pairing: only then does the
  daemon take `yori-pair` connections, and listen if it didn't.
- **The dialer.** On the other machine `yori pair <address>` (or `yori pair
  --nearby`, picking one): its daemon dials with its own key, and the two
  run the exchange: a commitment, the other side's nonce, the reveal, all
  bound to that TLS session's exported keying material, so a machine in
  the middle (who holds two TLS sessions) shows as two different codes.
- **Both confirm.** Each screen says first what pairing lets in ("studio
  will let this machine in as its owner: it can run anything there as
  matt") and asks whether the other screen shows the same code; only `y`
  is a yes. Either no, or 2 minutes without both answers, refuses on both
  sides and nothing is recorded anywhere.
- **One way.** The machine with the window records the dialer as a device
  (an owner of it, `added: pair`), says `Paired`, and its window closes;
  then the dialer records the other as a machine it dials, as its owner, at
  the address it dialed. The window's machine keeps no entry for dialing
  back, so a compromised server can't reach the laptop that paired with it.
  `--both` makes it both ways (each records the other as a device and as a
  machine).
- **Who let it in** (the letter). `Paired` names the device
  whose client opened the window, and a `--both` dialer names the device
  that asked for the dial (`LetInBy`, a remote owner's client included);
  a join's `Joined` names the device whose yes let the joiner in. One
  run from inside a terminal on that machine names that machine's own
  device, whoever started the terminal (the person is at that machine,
  and another device's chat key isn't there), so the newcomer is offered
  the chat by the machine and a person accepts it, as for any invite run
  there. Each
  daemon keeps what the other side named with that machine's record,
  once both people said yes: it is that machine's word, authenticated by
  the six digits inside the TLS session, and whether it is that
  machine's own device is decided from the record's key, never taken
  from a client. A session's chat joins by itself only a first chat's
  welcome from that device (the continuity rule).
- **The continuity rule**. A home joins a chat's
  welcome by itself only when the device that added it (as MLS
  authenticated it) is one it knows for the session: its letter before
  it was ever in a chat there; afterwards a device it saw in the latest
  chat it was in; or one a person there accepted. Any other welcome is
  offered, shown with the adder's name and whole fingerprint, and joined
  only once a person accepts it. A welcome from the session's machine's
  own device is never joined by itself, whatever the home knows of it:
  a machine that ends the chat and opens the next as its own home,
  adding everyone, reads nothing unless a person at each home accepts
  it, and an acceptance lets in that welcome alone.
- **Limits**: one pairing at a time (another dialer is told another
  is in progress), at most one attempt from a source address per 10 s,
  10 s per message, and three attempts refused or failed close the window,
  as do ten that reached the exchange and showed no code (three from one
  address, which is then turned away).
  Nothing is locked for longer and nothing persists: an owner opens the
  next window at once from the machine's own socket, and the machine's
  devices connect on `yori` as ever, which these limits never touch, so
  nothing a stranger does locks an owner out of their own machine.
- The code, the nonces and the exported value are secrets: never logged
  (the scenarios scan the daemons' logs for the code and the key).

### Across the internet

Two machines with no network in common pair and join through a relay
(protocol.md, Transports, "Through a relay"; Version 38):

- **A window for anywhere.** `yori pair --anywhere` opens the window for
  a machine outside this one's networks: the daemon goes to its home
  relay while the window lasts and shows its **`y1:` address**, the
  machine's whole key and its relay (`yori pair
  y1:<key>@relay.example.org`). The other machine's owner runs that. The
  key in the address says where to dial and which key must answer there;
  it is not trusted for being typed. The six digits both people compare
  decide, as on the LAN.
- **What is recorded.** The machine with the window records that the
  dialer reaches it through its relay, and stays at its relay for it
  after the window closes; the dialer records the machine with its relay
  and no address, and dials it through the relay from then on.
- **Per machine.** The relay is a choice for each machine a home dials.
  One added with a `y1:` address is dialed through its relay. One paired
  from the LAN is dialed at its addresses only, with its home relay kept
  (the exchange told it), until its owner turns it on (`yori machines
  relay <machine> on`): the machine is asked first, lets that device in
  through its relay, and is at its relay from then on. `network.relay =
  "off"` in a machine's `config.toml` means that machine is reachable
  through no relay: it is never at one, whatever its trust store says.
  Reaching other machines through their relays stays each machine's own
  toggle in its home.
- **A daemon is at its relay only while it must be**: while it listens
  and a device or member reaches it through the relay, an invite for
  anywhere is live, or a window for anywhere is open. A machine that
  lets nobody in is at no relay, and nothing about it is there.
- **Invites** work the same way: `yori invite <session> --anywhere`
  prints `yori join <code> --at y1:…`, and whoever joins with it is
  recorded as reaching the machine through its relay.
- **The relay is trusted with nothing.** It passes packets it can't
  read between two keys that proved themselves to each other; who is let
  in is decided as on a direct path.
- **Direct when it can be.** Two machines that reached each other
  through a relay and can also reach each other directly move to the
  direct path on their own, and back to the relay if it goes quiet,
  without the connection ending (protocol.md, Transports,
  "Going direct"). They find it by telling each other their addresses
  inside the encrypted connection, never through the relay in the clear.
  Each path is a new connection, let in by the machine's daemon by its
  key as any dial, carrying on where the last left off; one gone direct
  lasts without the relay, and an owner's home dials the machine at the
  addresses it told too, so it is reached while its relay is down.

## Finding and adding machines

- **Automatic on the network** (owner requirement 16): daemons announce
  themselves on the local network (mDNS) with their name and key
  fingerprint, never anything else. They show up in Connect a machine, and
  adding one is a click plus the pairing code. Built: a
  daemon announces only while it listens (someone trusted, a live invite
  or a pairing window), its `announce` setting allows, and it listens
  somewhere a LAN can reach (never loopback alone): its name, its
  fingerprint and its port, and a live key code's tag. Browsing
  happens only when asked: `yori pair --nearby` (`Client::nearby`), for
  3 s, or while Add a machine's card is open (`Client::watch_nearby`), when
  the daemon browses for as long as the card is open, tells each machine as
  it finds it and as it goes, and stops when the card closes. Either keeps
  at most 64 machines; one picked is dialed with any key and must
  answer with the fingerprint it announced, and the code still decides.
  Machines without Yori aren't looked for (settled for M4).
- **Installing where Yori isn't** (owner requirement 17): given SSH access,
  Yori shows exactly what it will run and where it will install, and asks
  for confirmation. Only then does it install Yori for that user (no
  sudo), start the daemon, and exchange keys. Passwords and host-key
  prompts are answered by the person in a small terminal, never stored.
  Built (command-line.md, "The command line: servers by SSH"): `yori
  connect <user@host>` runs the person's own `ssh`, so their config and
  known hosts decide which host keys are accepted (never turned off here)
  and ssh itself asks at first contact; nothing is forwarded. The binary
  goes over the connection's stdin and is checked by its SHA-256 there
  before it is used (with the server's own `sha256sum`: that catches a copy
  damaged on the way, not a server that lies); this machine's key and name go over stdin too, never
  on a command line. The server lets this machine in as a device, added by
  `ssh`, and nothing more: one way, as pairing. Never `sudo`; lingering
  only on a yes, typed at a terminal; a fresh install that fails part way,
  and `--uninstall`, leave the server as it was, signalling only processes
  that home's own daemon named, and a fresh install's take-back stops only
  a daemon it started. Whatever the server says is shown with its control
  characters replaced.

## Roles and control

| Role | Watch | Drive when given control | Ask for control | Take without asking | Edit structure | Start or end terminals | Take a terminal private | Manage members |
|---|---|---|---|---|---|---|---|---|
| Viewer | ✓ | | | | | | | |
| Editor | ✓ | ✓ | ✓ | | ✓ | ✓ (own) | | |
| Owner | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |

- Each terminal has at most one driver, a **person** (D26): this
  machine's owners (its own socket and every key it trusts as a device)
  are one person, whose every window types; each member is their key.
  Only the driver's input reaches it. Input from anyone else is dropped
  by the daemon, not the client; who is a person comes only from the
  transport (D3), never from anything a client says.
- The first member who may drive becomes the driver when nobody drives:
  by attaching, or by their first key, which is sent.
- When the driver leaves, nobody drives until someone types, takes or is
  handed it. Nothing is held for a window that went, and a key whose
  trust is being changed never starts driving by itself.
- Handing back is the daemon's to decide: it keeps who drove before, one
  person per terminal, and gives control back to them only if one of their
  windows still watches and may start driving now, else to nobody. No client
  names whom.
- An Owner taking control always succeeds. Everyone in the session sees
  it, and from protocol 20 the terminal's watchers are told who took it,
  as every move of control is told (`ControlMoved`: who, from whom, how),
  to them only.
- **Taking a terminal private** (protocol 27): an
  Owner of a shared session, by the role their grant gives there (D3),
  takes one of its terminals into a new session of their own on that
  machine; the daemon refuses anyone else. Every other member stops
  watching it in the same step, before anything more of it reaches them
  (their channel closed, told nothing of why or of who moved it), control
  of it ends, and their subscriptions hear only a terminal removed, never
  where: the new session is one their grant doesn't give, so nothing of
  it is sent
  (sessions.md, Sessions, "Taken private").
- **A machine's files are its Owners' alone**: listing, reading, writing,
  creating, renaming and deleting them is decided by the connection's own
  grant (D3), so a member of a session there, an Owner of that session too,
  is refused before anything is looked at, and learns nothing of what is
  there (protocol.md, Exec, files and put). An Owner may name any path the
  user can reach, but for a delete: `/`, the user's home, the daemon's own
  (`YORI_HOME`) and every folder either is in are never deleted, whatever
  they are called and however they are reached. A delete is for good, so a
  client asks its person first.

### Asking

Decided by the daemon:

- Asks only from members who may drive (Editors; an Owner takes, or asks
  with `drive.ask`), on a terminal they watch; a Viewer's ask, a cancel
  with no ask, and a "Not now" from anyone but the driver are refused.
- "Hand over" names a member by connection id; the daemon checks they
  still watch and may drive when it arrives.
- The card shows the asker's name and fingerprint's ends, so a member
  named like someone else is told apart.
- Every ask and its end are told only to that terminal's watchers
  (`Present::asking`) and to the asker and the driver, never to other
  sessions, and never as an event.
- Bounds: one ask per person per terminal at a time; after "Not now"
  that person's next ask there is refused for 10 s; at most 16 asks wait
  on one terminal, the 17th refused; an ask nobody answers ends after 2
  minutes, on one timer per terminal that runs only while an ask waits.
- An Editor starts terminals in the session and ends only the ones they
  started: the daemon records who started each. Nothing is ever renamed
  (names are set once), and only the machine's owner (its own grant,
  not an Owner of one session) starts new sessions (Built).

### What a member learns

Presence is decided by the daemon, never by a client:

- A member learns, of the sessions their grant gives them only, who else
  is in them (each name, role and fingerprint, as `Presence` and the
  listing already say), which of those sessions' terminals each watches
  and drives, and, for a terminal they watch, who looks at it now.
  Nothing of any other session, not even whether the same people are in
  one.
- "Looking" is a client's report and decides nothing: a client that lies
  only misreports itself. The daemon takes a report only for a terminal
  the connection watches, at most 4 a second from one connection, and
  tells it only to that terminal's watchers, never as an event (D3: the
  roles still come only from the transport).
- Which members are "you" (`you`, protocol 20) is
  decided by the daemon for each receiver, from the transport (D3): the
  machine's owners are one person, each member their key. It tells a
  receiver only which of the people it already sees are itself. The
  role in each session's listing (`SessionInfo::role`, `Change::Role`)
  is the receiving subscriber's own, sent to it alone; the order of asks
  (`ask_order`) goes only to that terminal's watchers, as `asking` does.
- A member colour comes from a fingerprint the member was already sent,
  so it tells nothing new; two machines' owners who compare notes could
  already match a fingerprint.
- A pane bar never names the machine or session a person looks at
  instead: away from this terminal is all it says.

## The hosted service (optional)

Provides: accounts (passkeys, GitHub and Google sign-in), teams, device
certificates, invite links, a directory of which of your machines are
online, and the relay. Designed so that:

- **It never sees terminal content.** The relay forwards QUIC packets that
  are end-to-end encrypted between device keys. The relay is built
  (`yori-relay`, its own program since M9c), and so are passing a
  connection through one (protocol.md, Transports, "Through a relay") and
  reaching a machine by its key at its home relay ("Across the internet",
  above).
- **Losing it degrades, never breaks.** Paired devices, key codes and direct
  connections keep working if the service is down or never used.
- **It can be self-hosted** (the relay first; accounts later) for companies
  that need it.

## History and audit

**Built**. Each session's machine keeps an
append-only **session history** (sessions.md, "The session history"):
people joining and leaving (by name then and key fingerprint; the
machine's own socket is one person with none; a leave followed by a
return within a minute is a reconnect and recorded as neither), roles
given (an invite used), changed and taken away and who did it, invites
made, used, taken away, expired or failed, control moving on each
terminal (exactly the `ControlMoved` values its watchers were told: who,
from whom, how), and terminals started (by whom, their command), ended
(their exit code), lost, removed and kept, helpers started (by which
terminal, for which person) and each agent's `yori send` and `yori keys`
(who typed into which terminal, from which, how many times: one entry per
caller, terminal and minute). A
terminal taken into a private session is not recorded.
Input and
output are
**never** recorded (product.md: "History stores events, not
keystroke video"), and nor are titles, folders, who looks at what, asks
or "Not now". Nothing of a session's chat is recorded either: not that one
was opened, who is in it, nor that anything was said.

Only an **Owner of the session's machine** reads it, over the
network too, as `Trust`: in the app's history tab or with
`yori history <session> [--on <machine>]`, whose `--json` (one object per
entry) is the export. A member's request is refused exactly as a
session they may not see would be, and their subscription is never told
of an entry: the history names everyone ever let in, with fingerprints,
which members aren't told. It is kept on that machine only, private
(0600 files in a 0700 folder), bounded (10,000 entries or 2 MiB a
session, 64 MiB the machine), and kept 30 days after its session ends.
Typing entries are bounded on their own, the newest 500 a session, and
go first for the machine's bound: an agent typing all day can't push
out who came in, roles and invites (sessions.md, The session history).

## A forwarded port

A forward (`yori forward build:3000`, protocol.md, Forwards) opens a port
on one of this home's machines on this device. Who may: an Owner of the
machine alone, decided by the machine's daemon from the key the forward
connection proved (a member is refused: `only an owner of this machine
can open its ports`; a key that stops being an Owner has its forward
connection closed and every TCP connection on it reset, before the
change is answered), and asked of this device's daemon on its own
socket alone, never over the network. It gives an Owner nothing new: a
command run there reaches the same port. What it reaches: the machine's
own loopback, `127.0.0.1` then `::1`, at the port named, never another
address, so a machine never becomes a way into its network.

What the port here opens to is what matters:

- **Every program on this device** reaches it: this device's daemon
  listens on loopback (`127.0.0.1` and `::1`, never another address),
  where any process of any user here may connect, as to a server of
  their own on that port. Forward to a device whose other users you
  trust, and stop a forward you no longer need (`yori forward --stop`).
- **A browser shares cookies across ports**: cookies are kept by host,
  not port, so a page at `localhost:3000` here reads and sets the cookies
  of every other `localhost` page in that browser, and the forwarded
  server is sent them. A forwarded app's session shares a jar with your
  other local servers.
- **Recorded**: nothing in any session's history (a forward belongs to
  the machine's owner, not to a session); each daemon's log counts
  forwards opened and stopped, forward connections, the TCP connections
  each carried and their bytes, never an address, a port or what was
  carried.

## Threat model (summary)

| Threat | Mitigation |
|---|---|
| An agent strips its terminal token and gains local Owner access through MCP (C1) | Require a token before connecting. Check live `Caller` at startup and before each list or call. Pin the terminal id across reconnects and the connection for each operation. Otherwise expose zero tools and refuse calls. |
| An agent bypasses shell approval through MCP (C2) | Default discovery and dispatch permit only display and status tools. Execution, typing, screen reads and waiting require explicit `--orchestrate`. Setup grants no approvals. |
| A member, paired machine or runaway helper triggers unwanted opens | Only local machine Owners may ask. Recheck grants at delivery. Each terminal gets four opens, refilling one per second, and the machine gets sixteen, refilling four per second. Only opted-in Owners receive paths. No logging or session history. |
| A mistaken or misled client deletes what it shouldn't | Only an Owner of the machine deletes. The user's home, the daemon's own and every folder either is in are refused before anything is touched, known by device and inode as well as by path, and again for each folder met on the way down. A folder with things in it goes only when asked for with everything in it. |
| Someone swaps a folder for a symlink while a file is created, renamed, uploaded or deleted | Each acts on a name in its folder as opened once (`openat`, `mkdirat`, `renameat2`, `linkat`, `unlinkat`), never on a path twice; a delete goes down by `O_NOFOLLOW` and back up only to the very folder it came from. Nothing at the destination is ever replaced: a new file is linked to its name, which fails if anything is there. |
| A stranger on the LAN connects | Unknown keys are refused after the handshake on `yori`, before anything is served; `yori-pair` is refused unless a pairing window is open (or a key code is live); handshake limits; no early data. |
| A man in the middle when pairing | The code comes from an exchange that commits first and is bound to each TLS session's exported keying material: two sessions show two codes; both people confirm; in a window an owner opens on purpose, three tries that show a code and ten that break off before. An invite takes three joins, each written down before its joiner can work the code out. |
| A paired server is compromised | Pairing is one way by default: it can't reach the machine that paired with it. The SSH bootstrap is one way too. |
| A server reached by SSH isn't the one you meant | Your own ssh checks its host key, as it always does, and asks you about one it doesn't know; the bootstrap never turns that off. It forwards nothing (no agent), and sends only a public key and a build whose SHA-256 is checked there. |
| Someone on the LAN learns who's around | Announcements only while listening, and only where a LAN can reach; name, fingerprint and port only. |
| A leaked invite link | Needs sign-in, expires, limited uses, revocable; the role is in the signed ticket. |
| Someone learns a machine's addresses as it goes direct | Nothing is told or probed until the machine's daemon has let the other end in on the client protocol, by a key it trusts; a pairing, a join or a refused key gets nothing, so whoever has a `y1:` address learns no address of the machine's. Then the two ends tell each other their addresses (local and public) inside that connection's encryption, in datagrams only `crates/net` reads: the relay and the network see none of them, only the probes that follow, between the addresses tried (D30). |
| Someone makes a connection take a path of their choosing | A path is taken only when a pong comes back from the address its ping went to, carrying the ping's random challenge, tagged with a key the two ends export from their TLS session: a stranger, or the relay, can't make one, and not even the other end can answer for an address it doesn't get the ping at. Where a ping came from makes nothing a path, and what comes from an address is heard only by the connections dialed straight there, which are let in again by their key; an address another machine's connection is at is never taken. An address a relay lies about, or a machine tells, becomes a path only if whoever is there passes the two ends' own probes between them, and then it carries packets it can read nothing of, as the relay does; once it stops carrying the connection's own packets, the connection goes back through the relay within 3 s. |
| Someone uses going direct to flood an address | A try pings each of at most 12 addresses three times; one try runs at a time, and one asked for by the other end (new addresses, a ping from a new place) waits until 30 s after the last; an address that never answered is pinged again only at the 5-minute retry, or once a ping comes from it. A pong is the size of its ping, answers each challenge once, and goes at most 32 times a second for a connection. |
| Someone follows a machine from network to network | Each path a connection takes is a QUIC connection of its own, with its own handshake and connection ids; what names the connection it carries on is exported from the TLS session and sent inside the new one's encryption. quinn never carries one to another network (its migration is off for these at both ends, and a straight one sends only from the local address it started on: checked on Linux with a real address taken away, `just root-tests`; on macOS not yet checked); a probe's id is its pair of sockets', a socket of a new network having ids of its own; a direct path stays on the network it was found on, its keepalives on its own connection, from its own socket and address, by the ids that network saw (never on another session's connection there, nor from another network), and once the machine moves away from its address the path stops and the connection goes on from where the machine is now. A machine's own connection to its relay is never carried to a new address either (the relay's migration is off): from a new network a new connection takes its place over, and the one left behind sends nothing from there (each connection to the relay keeps to the local address it was heard on). An observer on two networks sees unrelated connections, as of separate dials, beyond what the addresses, timing and ports say. A dialing machine's port doesn't link them either: its place at a relay has a UDP socket for each local address within each epoch of that address's interface, bound to that address alone, so everything it sends (its connection to the relay, over TCP bound to the same address, its probes, what it dials straight) goes from there; and once a look sees that interface's epoch end (its carrier changed, a gateway replaced, a router's hardware address differing: the process's looks, the system's word only waking one), the interface gone or the address left, the socket closes silently, its gate shut before anything else, so not even a close of a connection on it leaves. A socket bound since, for the network the machine is on now, carries on; a network that leases the machine the address it had gets a new socket and port. A change on one interface touches only that interface's sockets: the connection to the relay moves only when its socket closes, the send rule fails for its pair, or the relay stops answering. On Linux a Wi-Fi roam within one network that drops the carrier (a driver may, on a roam without fast transition) is taken as a new epoch: the cost is a new socket and a take-over, nothing linked. One send rule decides every flow at both ends, the listener's too: a flow goes on a pair of a local address and a destination only while the address is still on the machine and both the route for new traffic there and the route a packet from that address takes leave by its interface (a policy by source included); at the look that finds it failing, every transmit on the pair is discarded, in every socket wrapper, whatever flow it belongs to (a closing connection's close and a straight connection's reply among them), before anything else is done, so nothing goes around a tunnel the person turned on past that look, and a pair not yet evaluated sends nothing. What is still open: for up to 50 ms and 250 ms after a change, until the look it wakes (on macOS, which drops what a routing socket doesn't read in time without a word, until the next look, at most 5 s; a switch to another Wi-Fi network is seen by its link's time of last change, which the owner's check on a Mac is to confirm moves with the carrier), a socket of the old epoch may still send; and the resets of a connection to the relay over TCP (below). A direct path on an interface that didn't change goes on. Checked on Linux in network namespaces (`just root-tests`); on macOS built and linted, not yet run. All of this is a dialer's: a listener keeps its one socket, its connections to the relay each sending only from where they were first heard, as its port is its own to show (below). Checked on Linux in network namespaces (`just root-tests`: every datagram the dialer's sockets send recorded as sent with the socket that sent it; after a link that drops and comes back with its address, none of the sockets from before sends from it once the move was seen, and the connection goes on through the relay and direct again from a new socket; after a route moves, none sends pinned to the first address); on macOS built and linted, not yet run. A listener's port does, where no router rewrites it (IPv6 with no NAT, as most is): it is the port the listener listens and tells its peers on, and its connection to its relay shares that socket, so the same port number shows on each network it is on (D31). |
| Someone sees a machine on two networks at once | A dialer's place has a socket and port of its own on each of its addresses, so what it sends on one network shares no port with what it sends on the other, and a change on one touches nothing of the other's. Its connection to the relay goes out of one socket, for the address the system reaches the relay from; a probe out of the socket for the address the system reaches its destination from; it tells the address of each. The addresses it tells are the ones it is reached at, told only to a key its daemon let in; each pair of sockets has probe ids of its own, so a probe on one network carries no id the other network sees, and a socket pings only once the other end has the generation naming it. A listener's one socket answers on both, its port shown on both. |
| Someone sees the resets of a dead relay connection over TCP | A connection to the relay over TCP whose socket's epoch ends is closed there and then with `SO_LINGER` 0 (the one thing a move sends that could link two networks, accepted by the owner): one reset leaves its old port, and one more in answer to each segment of the relay's still in flight, each back only to where that segment came from (by the old route, when a VPN took the route); nothing else of the old connection, no FIN and no ACK. A reset carries the old port and no QUIC id or key. The same close ends a connection a take-over replaced. |
| Someone on the local network moves a machine, or passes as its old network | Rogue router advertisements or ARP and neighbour replies can make a gateway seem replaced or a router's hardware address change, ending an interface's epoch as often as every look (250 ms), and advertised prefixes can fill the address caps (64 interfaces, 16 addresses each): denial of service only, a take-over and a new socket at most every 8 s (each interface's settle gap), paths lost, no socket past the caps. One who knows the old router's address and hardware address can make another network, reached without a carrier change, pass as the old one: the old sockets, ports and ids go on there until the relay stops answering or the paths go quiet. A rogue router advertisement's NAT64 prefix (PREF64), or a DNS64 answer for `ipv4only.arpa`, points what a relay written as an IPv4 address is reached at, from an IPv6-only network, where it likes: the relay's handshake then fails its certificate check or gets no answer, denial of service only. It reads and changes nothing, and the same party can already drop the machine's traffic. |
| Someone follows a listening machine across a move that keeps its address | A listener keeps its one socket and port on every network, so its port already shows on each (above). After a move that keeps its address (a network that leases it the address it had), its old connection to its relay and its direct connections keep their connection ids on the new network until the take-over replaces the first (whose close may go out there) and the other end the rest, for longer than 3 s while they still work there: an observer on both networks can link the listener by those ids as by its port, and reads nothing of what they carry (D31). |
| Someone moves a connection onto a path of their own | A move is a new connection that proves the other end's key in its own handshake, and the daemon lets it in by that key as any dial, before it may carry anything on; it carries on only a connection of the same key, which the daemon let go direct, named by 16 bytes exported from that connection's TLS session, which nobody else has. A key the daemon stopped trusting is refused, as on a fresh dial (D30). |
| Someone plants an address for a machine to be dialed at | Only the addresses the machine itself told, inside a connection that proved its key, are passed on, and only those another machine anywhere could reach (or where it was reached straight); only a home that is an owner of it keeps them, at most 8, each an address and port going direct would use, checked again as the trust store is read. An address is where to try, never who answers: a dial there gets in only if the machine's key answers. |
| Someone forges a reset to end a machine's connection | A QUIC stateless reset counts only with the token the machine's endpoint gave for that connection id, made under a key its daemon derives from its device key: nobody else can make one, the relay included. The daemon that holds the key, started again after a crash, is the one that sends them, and only for connection ids its own endpoint would have made (D31). |
| A network reads a machine's encrypted traffic | A proxy that ends the machine's TLS with a certificate of its own (one the machine's system trusts, as some offices install) gets nothing through: the relay's pin doesn't check, or the relay doesn't take a proof bound to the proxy's session. The machine says so plainly ("something on this network reads encrypted traffic; the relay can't be reached through it"). Yori never goes through a web proxy, so a network that lets traffic out only through one reaches no relay, and is told so. |
| Someone between a machine and its relay | The relay's TLS (its web certificate checked against the system's roots, or its pinned key) hides which keys talk from the network between them. Whatever that check says, the content is protected by the device keys inside. |
| A session's machine is compromised, and reads the chat | It relays and holds only ciphertext, and no daemon holds a chat key: messages are sealed by MLS between the clients of the people in the chat. It can't add a device: every device and the chat relay refuse a commit that adds one no device in the chat proposed, and a chat key its device key didn't sign (`crates/chat`). It can't hand a device a chat of its own making in place of one that device has: a welcome for a chat the home's store holds is refused. **What it can do:** see who is in the chat, each one's device key and chat key, and when that changes (it follows the chat's public state to order changes); ask for a device to be removed, which shows to everyone as the relay's doing; and withhold, delay or drop messages and changes. A message or change it reorders or alters is refused; but a commit it alters past its header (in what it seals to each device) is one each device can't take and gives its chat up for, and is let in again, or, every owner's device among them, the chat ends and is opened afresh: it can make the chat start over, as it could by withholding, never read it. |
| A newcomer is given a false chat history | History is taken only from the device that added the newcomer, in pieces that device's chat key signed for that newcomer, sealed so only the newcomer opens them: the session's machine and other devices in the chat can't make, alter, replay or reorder a piece. Each message in it is signed by its sender's chat key, bound to its device key, so nobody's words are changed or put under another name. **The honest limit:** which messages were passed on and in what order is the adding device's word (a hole between two of one sender's messages shows; a cut at either end doesn't), and for a sender no longer in the chat, so is that it ever was in it. |
| Someone with no role posts to a session's chat, or takes what is held for another | Every chat request is decided by the connection's grant, and the device it speaks for is the key its transport proved: a key with no role in the session is refused as for a session that doesn't exist, a device that isn't in the chat can post nothing to it, and what is held for a device is passed only to a connection that proved its key. A role taken away ends delivery at once, and the machine asks the chat to remove the device, again after every commit until it is gone. A call from inside a terminal uses chat only as the machine's own user. The machine's relay key (`chat-relay.key`, 0600, never logged) signs only those requests: whoever steals it can ask for removals in the machine's name, which a device in the chat must still commit and everyone sees, and can read nothing. |
| A session's chat that ended comes back live | Its items counted from 1, so a client could take the next chat's items for its own. A chat's end is recorded first, by one rename of its folder out of place and a sync, before it leaves memory or anyone is told; a disk that can't record it leaves the chat live and answering, the end tried again at its next tend. A chat's id begins with 16 random bytes the session's machine keeps in memory and chooses anew after every end, and ends with 16 the opening device draws, so no honest device ever opens a chat under an id used before, whatever the machine names. **The honest limit:** a power loss after a sync that failed can lose a change told in that boot, an end among them, and have the chat read back as it was; and `NotKept` trusts a rename's report, which network filesystems don't give truthfully (`state/` on one isn't supported for chat). A machine's old device key put back from a backup after a key change whose folder removal failed has the old chat pass the identity check again. |
| A member's client makes commits other devices can't take | The chat relay checks a commit's public part (who it adds and removes, the signatures, the rules), never what it seals to each device, so a changed or broken client of a member's can make a commit the relay orders and some devices can't take. Each such device's home gives the chat up (keeping what it set aside: as not sent, it took everything ordered before) and says so to the session's machine (`ChatCannotFollow`), which asks the chat to remove that device as one behind; the client that let it in adds it again and passes it the chat, so nothing is lost and nobody acts by hand. Should no owner's device of the machine be left in the chat (they too fell out), nobody in it could let anyone in: the machine ends that chat, every home keeping what it has of it, and the next owner's device to open chat starts a new one and lets the others in as usual. A device is believed of itself alone: the request names no device, the one asked out is the one its connection's transport proved (D3), so nobody gets another device asked out this way; and only of an order since that device was last let in and before the next item's, so no device that can't follow is left in the chat however long ago the commit was; a report naming a chat that ended changes nothing of the one opened afresh, and a chat that ended is never opened again (its id begins with the session's `next`, chosen anew after every end, and ends with 16 random bytes of the opening device's own). The machine notes in its log, naming the session, once two or more devices in the chat report one of its latest 64 commits, the device that signed it and how many reported it; if the chat ends it says what it saw of each cause (how many owners' devices said they couldn't take an item, naming the last, and its signer only if it is a commit two or more devices reported; how many fell behind; that no other device in it is an owner's): counts and a fingerprint, never content, one device's word never naming another, and only as good as the reports, which the devices making them could make up. **What a member can still do:** make other devices fall out and be let in again, as often as it commits (each costs a removal, an add and a history passed, and shows to everyone as leaves and joins), and, making every owner's device fall out, end the chat, which an owner's device then opens afresh; a home can make its own device fall out the same way. The note says whose commits did it, for a person to take that member out; the machine takes nobody out for it. |
| A device you chat from is taken over | It holds your chat key and the chats' state, so whoever has it reads your chats there and writes as you until the device is removed; after the commit that removes it, it reads nothing sent. A machine you only run sessions on holds none of this. What a home keeps of its chats is plain text in its chat folder, as readable as its `device.key`. |
| A session's machine hands a client a welcome, or history, it shouldn't take | A client takes a welcome only while it waits to be let into that session's chat (it gave key packages there and holds no state of it), only from that session's machine, and only to the chat the machine named for the session; any other is refused and nothing of it kept. It takes history only from the device whose commit added it, until its own first commit. A client adds a device by itself only when a client of its home let that device in (an invite it confirmed, or a machine it paired), for exactly the device key the machine proved and named to it (`JoinAsked`'s `key`, the pairing code's peer); any other waits until a person at an owner's device adds it. Only a device of an owner of the session's machine opens a session's chat, takes a key package or commits an add, and the machine enforces it (`OwnersOnly`): a member can't let anyone in. A device a device took out of a chat isn't added there again on the record that let it in. **The honest limits:** the joiner doesn't know which device invited it, so it can't require that device to be the one that adds it; and the session's machine decides who is an owner of it, so a compromised machine can name its own key an owner's, which lets it open a chat that nobody else is in yet, never add itself to one that has someone in it. |
| A malicious member types something harmful | Only the driver types; Viewers can never drive; Owners can take control back at once; the session history (on the session's machine, read by its owners only, kept 30 days after the session ends) shows who drove what, when, and who let them in. |
| An agent's output tries to instruct another agent | The daemon never types into a terminal on its own: no report reaches a parent agent as input. An agent learns about its helpers from `yori wait`'s output, as data; one agent's words become another's input only when an agent sends them (`yori send`), as its starter, under the same rules as that person's keys. |
| An agent in a member's terminal reaches for more | A call from inside a terminal acts as its starter, found from the calling process: Kai's agent can do what Kai may, no more (his sessions, his own terminals), and never takes control from a person (D26). **The honest limit:** Kai's programs run as this machine's user. One that clears its environment, or carries another terminal's token (any process of the user may read another's environment), or reads `~/.yori`, reaches the socket as the machine's owner (or as that other terminal's starter). A process left over from an ended terminal (one the sweep didn't end; one that left its Unix session and cleared its token is outside already) acts as its starter while the daemon keeps its token among the newest 4,096 ended ones (a start its holder refused keeps none), across restarts and hand-overs; past that, or with the terminals file lost, its token is still the daemon's own, signed with the home's token key, so its calls are refused, never taken as the machine's owner's. The exception is a token made under a key the daemon no longer has: `terminal-tokens.key` deleted or replaced, or one that couldn't be read, so that the daemon signed with a key of its own until it stopped. Such a token, once it is past the ended list or its record is lost, is outside, and acts as the machine's owner. The terminals file keeps the key's fingerprint (a hash, never the key), and a daemon that finds another key in the home says so in the log as it starts. The key tells this home's tokens from others; it is no secret from a process of this user, who can read it, as they can any terminal's token. A running terminal's starter is carried across a restart by its record and by its entry in the sessions file: if `state/terminals.state` is lost, damaged (set aside) or left alone because a later release wrote it, or a record in it is one this release can't hold (kept whole, never acted on), the terminal's holder says its token as the next daemon takes it over, and its record is made again with the starter its sessions entry names; with no entry there either, calls from inside it are refused. An entry found by the terminal's address alone counts only if it carries the hash of that token; one that doesn't (another terminal's, or one of a build before that kept no hash) names nobody the daemon can know. A holder of legacy says no token, so a terminal of one with no record has it made again from the token its running program carries: its environment, read again while it shows none (a program in the middle of an exec), else the one token the other processes of its Unix session carry; with none to be had, every call from its program's Unix session is refused while it lasts. That is the window of an upgrade from 0.1.1: a start the hand-over overtook has no record, and 0.1.1's sessions entries keep no hash, so such a terminal is started by nobody known (refused, never the owner's) and its member can't end it; a process of it that both left its program's Unix session and carries no token is outside every terminal, as the sweep's accepted escape is. 0.1.1 signed no token and kept no ended ones, and a token it made stays unsigned for as long as its terminal runs. So a process left over from a 0.1.1 terminal that ended before the upgrade carries a token nothing names, and reaches the socket as the machine's owner; and a 0.1.1 terminal still running at the upgrade keeps its unsigned token, which acts as its starter only while a record or the ended list names it: once it has ended and its token has fallen off the newest 4,096 ended ones, or the terminals file is lost, damaged or left as it is, a process left over from it is outside, the machine's owner, not refused. Nothing tells such a process from a process of another home (it was handed to the user's service manager when its program ended, so its ancestry names no holder; `yori.slice` holds every home's holders, and the terminal's own cgroup ended with it; nothing in its environment names a home). A process that left the program's Unix session carrying the unsigned token of a 0.1.1 terminal that no record names, and whose Unix session showed no token, is outside too, the machine's owner: nothing ties it to that terminal. Tokens of 0.1.1 that a record or the next daemon's ended list names are known as any. Restarting the machine after the update ends every 0.1.1 terminal and every process left over from one, which closes both these windows; only a token key deleted, replaced or unreadable opens one again. What is still open there: a sessions entry that names nobody is taken as a terminal of a build before M4, which only the owner could start. A terminal nobody can be known to have started is kept so in both files, so later restarts, a lost records file or a kept one coming back after a reboot refuse its calls still; the machine's owners, and Owners of its session, may still end, keep or remove it, and no member counts as its starter. This keeps agents to their starter's rights; it is no wall against a hostile member, who already has a shell as this machine's user. Give members you don't trust no terminals on a machine that matters. |
| Another local user reads the socket | Socket 0600 inside a 0700 home. |
| A member, or a stranger, opens a machine's ports | The machine's daemon lets a forward connection in only from a key it trusts as an Owner of the machine, and closes it the moment that changes; a forward reaches only the machine's loopback. Forwards are asked of a device's own daemon on its socket, never over the network. |
| Another program on this device uses a forwarded port | It can: a forward listens on this device's loopback, open to every local process and user, as a local server is. Nothing listens on another address. A browser sends a forwarded page the cookies of every `localhost` page (A forwarded port, above). |
| A client claims to be someone else | Identity is the connection's verified key; display names are labels, never trusted. |

The threats to a relay itself, what it sees, a relay that misbehaves and
attacks on one, are in the relay's own threat model.

## Rules for code

- Every network-facing code path has a test that a connection with too
  little authority is refused.
- Secrets (private keys, tickets) never appear in logs, errors or panics.
  Print fingerprints instead. `yori_net` wraps them so `Debug` and
  `Display` print `[secret]` (`Secret`, `DeviceKey`), keeps the key's PEM
  in memory that is wiped when dropped, and a damaged key file's error says
  nothing of what it held. The daemon's soft `RLIMIT_CORE`
  is 0, so a crash never writes its memory (the key in it) to a core file;
  its holders, and every program they run, get back the limit it had
  (`yori_daemon::platform::dumps`). On Linux it is also not dumpable
  (`PR_SET_DUMPABLE` 0), which a piped `core_pattern` (apport,
  systemd-coredump) honours where it ignores the limit, and which keeps
  same-user processes from ptracing it; it resets at exec, so holders and
  programs are unaffected. Its `/proc/<pid>/environ` and `fd/` are root's
  then; nothing in Yori reads them.
- `device.key` and `trust.json` are opened without following a symlink,
  `config.toml` (no secret, and often a dotfile manager's link) following
  one; each without waiting (a FIFO never holds the daemon up) and without
  taking a controlling terminal, then checked to be a regular file of at
  most its limit. A home others may read is said in the log, never changed.
- `Admission::keyed` (a transport in this process choosing its own keys,
  which can make an Owner of the machine as the local socket is) is built
  only with `yori-daemon`'s `harness` feature, which only the scenario
  harness enables: a network transport has `Daemon::admit` alone.
- Use well-reviewed crates for cryptography (`ed25519-dalek`, the QUIC
  stack's TLS). Never implement crypto primitives.

## Microphone pass-through (Linux)

- **Authority (D3, D4, D18, D26):** Only Owners and driving Editors may
  pass a microphone into a terminal. Viewers, non-driving Editors, and
  in-terminal callers (`YORI_TERMINAL_TOKEN`) are refused; starting the
  microphone never silently steals driving from another person.
- **Immediate cutoff:** Each stream is bound to the terminal's
  `control_generation` and originating channel. On control handover, role
  downgrade, channel close, terminal exit, or stream loss, the daemon
  revokes the stream and instructs `yori mic` to flush all buffered audio
  immediately (zero post-cutoff bleed).
- **Per-terminal isolation and honest same-user limit:** On every
  connection to `$YORI_HOME/mic/<terminal-id>.sock`, `yori mic` verifies
  `SO_PEERCRED` and `/proc/<pid>/environ`'s `YORI_TERMINAL_TOKEN` against
  that terminal's token hash, blocking accidental cross-terminal capture
  and casual `PULSE_SERVER` pointing. Socket limits cap clients (8),
  record streams (4), PulseAudio packet size (1 MiB), and jitter buffer
  (100 ms). Because all terminals on the host run as one OS user, a
  hostile same-user process with shell execution can still read another
  process's `/proc/<pid>/environ` or attach via `ptrace`; `MicStarted`
  therefore reports `shared_machine_editors` so clients can warn when
  other people hold Editor shell access on the same machine.
- **No speech cadence leakage to relays:** Opus runs at constant bitrate
  (24 kbit/s) with DTX disabled so every 20 ms datagram is constant-sized
  under QUIC encryption.
- **Audit:** Session history records coalesced `Happened::MicUsed`
  metadata (who, which terminal, count, timestamp) and never audio
  content.

## Pinned browser tools package (T10h.2)

- **No `npx` or system Node.js:** `yori browser mcp` runs only the pinned
  runtime and tool server verified under `$YORI_HOME/browser-tools/<id>/`
  (`yori-browser-tools`, SHA-256 verified against the package manifest and
  release `SHA256SUMS.minisig`). It never falls back to `npx` or a system
  Node.js installation, and clears inherited Node.js loader variables
  (`NODE_OPTIONS`, `NODE_PATH`, `npm_config_*`, `HTTP_PROXY`, `HTTPS_PROXY`).
- **Telemetry off:** The tool server is always launched with
  `--no-usage-statistics` and `--no-performance-crux`.
- **Update respect:** Automatic background fetching of missing browser tools
  runs only on release builds when `check_for_updates = true`, and never when
  bundled beside `yori` or opted out.
- **Linux ABI boundary:** Browser tools require glibc >= 2.28 on Linux and do
  not run on musl/Alpine.
