# Testing the daemon

The daemon's layers of tests, its interfaces for tests (what tests outside
the daemon reach a machine through), the chat's settings for tests and its
property and fuzz targets, and what its tests keep to and how they run,
besides the rules every test here follows, which are
[testing.md](testing.md)'s.

## Layers

| Layer | Where | Speed | Proves |
|---|---|---|---|
| Protocol | `crates/proto` tests | ms | Every message round-trips on its channel; the hello and a refusal keep the encoding every older version reads, and the restart messages encode as 0.1.1 reads them; bad frames are refused. Property tests (`tests/frames.rs`, `PROPTEST_CASES` for more): arbitrary bytes, and arbitrary streams through the frame reader, never panic it or the decoders (channel frames, the greeting), and whatever decodes is on a channel that exists and encodes back to itself; a frame over `MAX_FRAME` is refused from its length alone; no channel past 256 is sent or read; a sample of messages (`Subscribe`, `Attach`, `Input`, `Resize`, `GiveControl`, `Credit`, `Close`; `Output`, `Screen`, `Attached`, `Error`, `Done`, `Closed`, `Missed`, `Resumed`, `Event` with each kind of change) with arbitrary fields round-trips on any channel; and a valid frame of every client and daemon message variant and every kind of change an event carries (a compile-time match keeps the lists whole), mutated one to three times by a flipped bit, a cut, inserted bytes or a splice with another frame, never panics the decoders or the reader, and decodes sanely or not at all. Exec, files and put: every new message round-trips, the variant lists stay whole, transfer bytes count against credit and only the four last messages end a transfer, and a stamp reads back as written (`lib.rs` tests). |
| Terminal core | `crates/vt` tests | ms | Parsing, reflow, screen text; a screen's history round-trips onto a fresh receiver (its scrollback row for row, the newest kept past the bounds, the primary screen's behind an alternate one, soft wraps reflowing; `history/tests.rs`); every redraw gap round-trips onto a terminal that showed garbage (D16), and the receiver's own look (palette, default colours, cursor shape, alternate scroll) is left as it was, and the app's default cursor and colours are set again on a screen rebuilt after a failed resize; the C declarations match the linked library. The clipboard filter (`clipboard.rs`, `tests/clipboard.rs`): every read form libghostty-vt acts on (any selection, ignored control bytes, 0x9D openers inside other sequences, OSC 5522 reads) is a read to a terminal that counts them (`Screen::counting_clipboard_reads`) and never is after the filter, split at every byte; writes pass unchanged; a joiner at every byte gets no read and the same screen; and a property test mixes random reads, look-alikes and hostile bytes, split anywhere, for members and joiners alike. |
| CLI client | `#[cfg(test)]` in `crates/yori/src/attach/` (`tests.rs`, and each module's own) | ms | `yori attach` against the client crate's fake daemons (`yori_client::fake`, of every version from 17 to this build's: what each key asks each version, and who has control as each version's daemon tells it, played from the client crate's scripts (`yori_client::fake::control_script`), whose askers and control news are asserted as the same literal sequences the app's pane is asserted to say in its own test) and a `crates/vt` terminal standing in for the person's: the status title, focus reports taken out of the keys and a window seeing each turn of its agent once while it has the focus, a cropped window (exactly the cells in view, a property test; following the cursor; switching both ways), the person's look asked for, its answers kept out of their keys however they are split (keys exactly and in order, a property test), clipboard reads taken out, and only what the session changed put back. |
| Identity | `crates/net` tests (`#[cfg(test)]`, `tests/props.rs`) | ms | A device key made once (0600), read back with the same public half and fingerprint, never written over, a damaged one left as it is with an error that holds none of it; fingerprints against fixed vectors (worked out apart from the code); keys as base32, read back in either case, a weak or off-curve one refused; `trust.json` round-tripping with its format first, a newer format told apart, a damaged one moved aside, its limits (1024 devices and members, 256 invites, 4 MiB), names made unique, fingerprint prefixes of at least 8 digits and an ambiguous one refused; atomic private writes that leave nothing behind; secrets printing `[secret]`. Property tests: arbitrary bytes, arbitrary JSON and a store mutated byte by byte never panic the decoder, and what it reads it writes back the same. The daemon's side, `crates/daemon/tests/identity.rs`: its key made on the first start (0600 in a 0700 home) and the same after a restart, a new one only when an Owner of the machine asks; an unknown key refused before anything is served, and every key while networking is off (a damaged key: the local socket still works); a member's grant exactly its sessions, its name its trust entry's (never `Hello`'s), its fingerprint in member lists and presences; a paired device Owner of the machine (exec and files too) but refused `Handover` and `TrustAdd`, which a member is refused along with exec and files; trust added, named uniquely, renamed by name or fingerprint prefix, written down; an Editor ending what they started from another connection with the same key and after a restart, another Editor refused; at most 16 running terminals a member started per session; a session taken away closing its channels there (and nothing more of it reaching them after `Done`), a key removed closing every connection with it and refused after, a lowered driver stopping at once; a member's own numbering with no gaps, and member ids that count nothing; `config.toml` read and what it ignored in `Net`; and no log holding the private key. Its unit tests check `config.toml` (`settings.rs`) and the identity it loads (`identity.rs`). `crates/yori/tests/restart.rs` checks `lost (kept)` with a real holder dying, and `crates/yori/tests/remote.rs` `yori key`, `yori net` and `yori trust`. The QUIC transport (`crates/net/tests/quic.rs`, every socket on 127.0.0.1 or ::1, ports the OS picks): a dialer reaches a listener by key and each side learns the key the other proved, one stream carrying bytes both ways; an address answering with another key refused, saying so; of several addresses the one with the right key winning and a dead one reported (`no answer`, and that its UDP port must be reachable); a refusal's reason reaching the dialer with the close; an ALPN not offered failing the handshake; a ninth connection with one key refused saying why, another key let in, room again once one closes; a second stream never let open, either way; a peer showing a P-256 key, no key, or someone else's public key it can't sign for failing the handshake (a genuine Ed25519 key of its own getting in the same way); a client offering early data getting a full handshake and no ticket, twice; an idle connection kept by keepalives past its idle timeout; a port in use said; IPv6 loopback where the host has it; on Linux, a dial to a port nothing listens on, IPv4 and IPv6, failing at once and saying so (`nothing listens there`) with a minute of patience left, and a connection whose machine stops listening without a word (a relay in between that goes, its port then refusing) (and a listener let go of to restart saying so to every other end, `Ended::Restarting`, one let go of for good saying nothing) saying so at its next keepalive and staying open (a 60 s idle timeout), ending as `Ended::NotRunning` only when its holder ends it, over IPv4 and IPv6; a "port unreachable" for a connection whose machine lives ending nothing, bytes still carried both ways; a dial being "nothing listens there" only when every address said so, and silence, a daemon that takes none now, a name that doesn't resolve, no socket and another key each told apart; one closed here ending as closed though its machine refuses the close; a connection carrying bytes on while a hundred errors for another address reach its socket (which each become the error of its next read: what a quinn upgrade must keep reading past); and, in `platform/icmp.rs`'s own tests, only ICMP's and ICMPv6's "port unreachable" counting, only for the address and port dialed (IPv4 mapped into IPv6 the same), addresses read as the kernel writes them, "port unreachable" for another address saying nothing, and the socket asked for its errors only while something reads them. After an outage (`crates/net/tests/heal.rs`, a relay of its own on loopback, 150 ms each way, bounded): a window's worth written into a 12 s partition, on a connection cut just after connecting and on one settled, and a few keys, each arriving within 2 s of the dialer hearing the other end again, the accepting end's output too with the cut 1, 2, 3 and 4.5 s after the last exchange (wherever it falls among that end's keepalives), and 4.5 s after it with a key from the dialer half a second before the cut, so the accepting end's last packet before it only acknowledges and is acknowledged only after the heal, by a packet that acknowledges nothing sent into the outage, and one way only, output with only the accepting end's way cut as within 2 s of the dialer hearing it again, and so on a link whose delay varies 100 to 400 ms each way (a fixed sequence, so every run alike) with a key a second from the dialer through the cut, so the accepting end sends no keepalive into it and loses only output written 2.5 s before the heal, keys with only the dialer's way cut within 6 s of the heal (the dialer, hearing the other end all along, waits for its own loss probe); an idle link never told it is heard again nor let past its window; with the dialer's transport counts printed before and after (`Path::stats`); the client crate's `keys_queued_during_an_outage_reach_a_far_machine_soon_after_it_heals` does the same through the harness's shim with real daemons, the keys let go into the partition before it heals. Unit tests: the handshake limits (4 from one address, Retry past 8, 32 in all), the reopening grant (shrinking by what is acked, ended in time, shared by the controller's clones), the first acknowledgement after 10 s with none (counted from the last one, whatever was sent since), with something in it that waited 2 s or three round trips, whichever is longer, or what was sent meanwhile found lost (quinn's persistent congestion), or anything found lost when the first packet needing an acknowledgement since the last one waited that long (output written into a cut of its own way shortly before the heal; a lost keepalive on an idle link, or packets that only acknowledged, never), an acknowledgement of only packets that needed none, after 10 s, leaving the silence to the next one (which reopens) unless a loss is found with it, reopening and telling once, a packet told as needing an acknowledgement when quinn asked for the window since the time it sends it at, and an idle link's keepalive acknowledged within a round trip after 10 s and a round trip with none, nothing lost, never taken for the other end heard again, at 300 ms and at 2.5 s a round trip, refusals said once a minute with a count, raw keys read back only from an Ed25519 SubjectPublicKeyInfo, the server's TLS issuing no tickets and taking no early data, addresses parsed and an IP address never looked up, the machines a home dials (named uniquely, found by name, key or prefix, addresses merged, bounded). The daemon's side, `crates/daemon/tests/network.rs`: it listens only once someone is trusted, on loopback as `config.toml` says, before the trust request is answered, and stops when nobody is left; the last member leaving for good over QUIC answered `Done` while it still listens, which it stops only once that connection has closed; a port in use said and taken once it is free, never swapped; a device over QUIC is Owner of the machine but refused `Handover`, `TrustAdd` and `MachineAdd`, and listed in `Net` by its trust name, fingerprint, loopback address and round trip; an unknown key refused before anything is served, told why, and `yori-pair` refused while no window is open. Settling the protocol major: `crates/daemon/tests/settling.rs` (a preamble answered with major 1, its hello welcomed with the role, capabilities and build and an unknown request answered `Unsupported` naming its field, the connection carrying on; a preamble sharing no major, or malformed, refused naming the side to update and closed; a legacy hello read whole after the four bytes that tell it apart; a client's settling with a real daemon; a connection on `yori/1` saying hello in major 1), `crates/net/tests/majors.rs` (the listener's order choosing the newest major both offer, `yori-majors` only when nothing else is shared and its frame's empty release, the dialer told which machine to update), and `yori-proto`'s `settle` and `m1` unit tests with golden bytes for the preamble, the answer, the majors frame and major 1's first frames. `crates/yori/tests/remote.rs`: `--on` and `yori machines` between two real daemons (exec in the other machine's home with its exit code, a file written and read there, `ls --all`, an unknown machine refused listing the known, a machine that doesn't trust this one saying so, an address with another key refused, this machine's own key refused as a machine). |
| Chat | `crates/chat/tests` (in-memory devices and a chat relay; no network, files or sleeps) | ms | Two and three devices chat both ways, each message read exactly as sent with its sender, counter and time; a text over 4 KiB refused and control characters kept; a device can't open its own message or one twice; a message another device sealed under someone else's signed words refused.  A message that arrives after its sender was removed is refused. A removed device reads nothing sealed after the removal, also after a restart; a chat key its device didn't sign refused on add and, from a changed client, by devices and the chat relay on its commit; only the device let in added; the chat relay's removal committed, its add left out of an honest commit and a commit that carries it refused. Of two commits in one epoch one ordered, the other refused as stale and built again; a second commit waiting for the first or its withdrawal; a request dying with its epoch; the chat relay going on from the state each step hands back, its own request included; a chat joined and followed only with the relay it names; a sealed change refused. A welcome for a chat the home's store holds refused, open or closed, the chat unchanged after a restart; joining saying which device added this one. A commit from outside the chat, a commit carrying an add a newcomer asked for itself (left out of an honest one) and a commit that changes the chat's relay each refused by devices and chat relay. History reaching the newcomer alone, saying which senders are no longer in the chat; pieces in any order, bounded, none taken twice, an empty history one piece; taken only from the device that added the newcomer; a piece with a changed message, a renamed sender, a signer not in the chat (under its own name or the adder's), made for another newcomer, or out of place refused; a hole reported and a cut end not; none opening after the newcomer's first commit. A device reloaded from its store reading, writing and committing on; a key package and a waiting commit surviving a restart; nothing returned when the store refuses the state, that copy of the chat then answering nothing until it is loaded again (a commit taken while the store failed is told after the reload), and the next message sealed with the next key after a stop straight after sending; a chat open once in a home. Keys never printing their secret, nor a message its text; a binding holding only for its device, key and use; a key package added only within its lifetime by the adder's and the chat relay's clocks, and an ordered commit taken whatever a device's clock says. `support/rogue.rs` is the MLS library used directly, as a changed client or a compromised relaying machine would. |
| Daemon integration | `crates/daemon/tests` (in-memory duplex connections; holders in the test process on real sockets under a scratch home) | < 1 s | Rules across several clients: roles, control, late join, exit; history before attaching at its bounds (before anything else, the newest lines, 10,000 lines and 4 MiB, in pieces within the credit, shared per screen state, only where the screen goes; `tests/history.rs`); agents' status in the listing: told to the machine's owners and the session's members, attached or not, and never to a member of another session, with who started it (`you` for their own person) and how long its state has held, and a tool's records gone once it has ended from a shell whose own report stays (`tests/agents.rs`); each person's seen turn: raised only as far as the turns counted and never lowered, the machine's owners one person and a member their key (two connections of each), told to that person's connections and to nobody else, not even as an event that changes nothing, a report on a channel not attached dropped, written to the terminal's record with the turns counted then, and forgotten for someone no longer trusted (`tests/agents.rs`), the next daemon after a planned restart reading it back from the record (`restart.rs`), after a crash the turns counting on from those written (`agent::tests`), and in the event log, one person's seen turn going only to their subscriptions, the owners' numbered with no gap and kept for resuming, a member's numbered their own way (`events::tests`); clipboard reads never reaching a member or a joiner (one joining while the start of a read is held back), writes reaching both, as a terminal that counts its clipboard reads sees them, and a 1.2 MB input in one message, more than a holder frame, reaching the program whole and in order with the holder still connected (`sharing.rs`); a bounded flood (17 MiB in pieces of 1 MiB, the first starting a bracketed paste, then the paste's end and a few more) at a program that reads nothing until told: at most 16 MiB and the paste's end wait for it, the 17th MiB refused whole with one notice and what follows refused without another, the paste ended by the daemon, another owner who takes over told once, the program reading exactly the 16 MiB sent before the refusal and `ESC [201~`, then both told input is delivered again, and it is; and a member who floods four terminals of their session to the holder's 64 MiB bound (topped up to exactly that) stopping nobody typing or pasting 60 KiB into a terminal of another session, where more than 64 KiB at once is refused with the notice of one input refused, naming only that terminal, and typing straight after gets through (`sharing.rs`); a holder telling its daemon every byte of input it wrote (`holder.rs`); and the bound's accounting itself (`link::tests`: exactly the bound fits, a frame always fits when nothing waits, refusing until all is written, each connection told once a latch and all of them when it is let go, a notice that input is taken again owed until it reaches the channel, a paste the latch cuts short ended once, paste markers split anywhere followed, the holder's bound never refusing a terminal below the 64 KiB floor and a latch let go when its own queue drains, one with nothing of its own waiting refused that input alone (its paste ended) with no latch, a connection that stops watching told nothing more, a `Watch` (a delayed one when it goes) starting the count and the latch again, never wrapping, a holder of legacy before revision 6 unbounded); no other notice the daemon makes reading as input taken again (`terminal::tests`); and the client crate turning only that whole notice, for its own terminal, into `Event::InputTakenAgain`, which drops a refusal kept as why and cuts no paste in the app, and the notice of one input refused into `Event::InputRefused`, which cuts a paste going out and is shown only until keys go again, while a latch's refusal stays shown (`attachment.rs`, `workspace/tests.rs`); sizes held at the ceiling and only the driver's reaching the terminal; one redraw built per screen state however many join or fall behind, counted with `Daemon::redraws_built` (a test-only count), and a member who falls behind redrawn with the latest screen (`sharing.rs`; its ignored `time_joiners_on_the_alternate_screen` measures the shared redraw); protocol version 4 (`sharing.rs`): a client of any other version told the version the daemon speaks, a channel per attached terminal that closing detaches (its number free again, 256 at most, a terminal once per connection), every request answered once with its id on the channel it came on (and refused on the wrong one), a stalled channel holding up no other and redrawn with the latest screen once it catches up (sent no more than its 1 MiB of credit meanwhile, and after the redraw only its `Presence` and the live echo), a grant that lands just as a channel falls behind still catching it up (a test hook, `Daemon::pause_when_behind`, holds that moment open; multi-threaded), a slow request (an attach held by `pause_after_join`) holding up no channel and requests answered in order, a client that reads nothing never holding up the program, and a program that ends while its channel is behind drawn as it ended before `Exited`; control per terminal (`control.rs`): two members each driving one of a session's two terminals, each one's keys reaching only their own; one member driving two at once; each terminal following its own driver's size (a watcher's window changing neither, handing over taking the new driver's); closing a channel stopping driving that terminal only; `Leave` closing every channel in that session (each `Closed`, before its `Done`) and none in another, and hanging up leaving every session; asking, handing over, taking and handing back per terminal; a Viewer never driving (not even first, nor when handed it); an Editor asking, and taking only a terminal nobody drives; every control refusal (a viewer taking or handing over, an editor handing over what they don't drive, handing to a viewer or to someone not watching, a zero size, leaving or joining a session with no grant) changing neither the member list nor any presence; a role the grant changes reaching every terminal the member watches (a driver made a Viewer stops driving and is refused control, a Viewer made an Editor may take it); `Leave` closing a channel whose terminal ended with its session; a `Leave` whose session ends as it is left still closing its channels there (`Daemon::pause_in_leave` holds it); a terminal attached after its program ended, before it leaves its session, saying who is here (driven by nobody) and `Exited`, and refusing to be taken or handed over without an event (`Daemon::pause_before_removing_ended` holds it there); and the member list's and each presence's watch and drive state, a member who joined but watches nothing included; what the tests say about members read from an owner's subscription (its snapshot and events), which must come to equal a fresh snapshot, and every change of control (taking, handing over, a driver detaching, a role refresh demoting a driver without ever showing a Viewer driving, `Leave`, and the terminals ending) an event, two subscribers' listings ending as a fresh snapshot's (`every_change_of_control_is_an_event_and_the_events_add_up_to_a_fresh_snapshot`); driving between people, not windows (D26): two connections of this machine's owners both typing, the size following the one that last typed or was resized while looking at it; an owner's device whose connection dropped while driving driving again at once on its next connection, nothing held; a member's two connections both only watching while the owner drives, their keys going nowhere, then both typing once handed it; with the driver gone, an Editor's first key taking it and being sent, a Viewer's never; and asks: an ask seen by every watcher and ending handed, turned down (its 10 s refusal saying when), or cancelled, both sides told; an ask moved to an owner who takes, and ended by the asker detaching or by nobody driving any more; one ending unanswered after its wait (`Config::ask_wait`, 600 ms); each refusal (a Viewer asking, a "Not now" from anyone but the driver or for someone not asking, a cancel of no ask), an Owner's `AskControl` asking without taking, and the 17th ask refused, room made by one going; no state file written into a home whose `state/` is gone, nor at all once the daemon has stopped writing (`restart.rs`). Exited and kept terminals (`sessions.rs`): an exited terminal stays listed, read-only (ending, keeping and driving it refused, nobody drives it), until an Owner or the Editor who started it removes it (a Viewer, another Editor, or a running terminal refused); a session keeps at most 32 exited terminals, the first to exit going first; `keep` on `Create` and `Keep` later, by who may, said in the listing. The state files themselves (`state::tests`): each file in every format a build wrote (`sessions.state` 5 and 6 migrated with no terminals and 7 with none pending, `restart.state` 1 to 8, `terminals.state` 2 to 11, formats 5 to 11 read with nothing seen, and 12 round-tripping each person's seen turn and the turns counted), a huge command or folder cut on a character boundary and marked, the file within its write limit with 32 exited terminals in each of many sessions (those that exited first left out, never a kept one; kept ones alone too many is an error), exited screens in files of their own (0600 in 0700, pruned once no exited terminal names them), and temp files of processes gone cleaned up, this one's left. Persistence across daemons (`restart.rs`): a `Remove` that comes as its terminal exits leaves no screen file (once `Daemon::last_screens_settled` says its exit's writes are done), and a program that exits as a daemon starts keeps its screen however the start's pruning falls (held with `Config::before_pruning`); a program that exits just after the handover's last write (`Daemon::pause_after_sealing`) is listed exited, with its code, by the next daemon; a `Keep` overtaken by its terminal's exit (held between its write and its change, `Daemon::pause_before_applying`) is refused and nothing says kept; a kept start is answered only once `sessions.state` says it started (no other write landing meanwhile: `Daemon::pause_before_writing`), and one whose start can't be written (a read-only `state/` after its pending write) is refused with nothing left running; a kept start refused (its program missing) is taken out of `sessions.state` before the refusal and doesn't come back after a crash, nor does an entry left pending; a start (kept or not) answered only once its record is written (`Daemon::pause_before_writing_records` holds the write, as a slow disk: no answer meanwhile), and a kept start whose record can't be written (a folder in its place) refused with nothing left running while one not kept still starts; terminals whose records never landed before a crash (one started in a session of several, still pending, and a kept one alone in its session) come back by their addresses in `sessions.state` with their ids, sessions, numbers, names and keep flags, the kept one only once, and are attached by id; with no records and their holder silent but able to answer later (its socket made unreachable, mode 0; skipped as root), a kept one isn't brought back as a fresh shell and comes back once as itself when it answers, or is listed `lost (kept)` under its id when that holder dies (and removed like any lost kept one), one not kept is held in the sessions file and comes back as itself when it answers, even after another crash meanwhile, and goes (its session too) when that holder dies; something in `holders/` that accepts and hangs up holds back nothing with no record (the kept one comes back at once as a fresh shell under its id, the other is dropped); one on the holder's socket that accepts and keeps every connection open, never speaking, holds both back through more than one hello timeout (nothing listed, no fresh shell, nothing `lost (kept)`, both held in the sessions file), and once the real holder's socket is renamed over it both come back with their ids, the kept one still kept; a later release's sessions file, or a damaged one moved aside, costs no exited screen; a daemon that handed over refuses `Remove` and `Keep`, execs, file requests and puts (nothing run, read or written) and writes `sessions.state` no more; a read-only `state/` refuses `Keep`, `Remove` and `Create` with memory and file both unchanged (the file read once `Daemon::last_screens_settled` says the exit before them is written down; skipped as root); a kept terminal whose holder isn't answering after a crash waits for it, unlisted and never started afresh, then is adopted still kept; a program that ended while no daemon ran is listed exited, drawn as it ended. Keeping, removing and a full session letting go of the first to exit are events adding up to a fresh snapshot (`events.rs`). A kept terminal lost while the daemon runs comes back as a fresh login shell when it next starts, and after a simulated reboot (the daemon and its holders killed) one that came back takes `yori exec`, `yori file write` and `yori put`, the put landing in its own folder, while an exited one listed again refuses a put (`crates/yori/tests/restart.rs`). Events and snapshots (`events.rs`, and `events::tests` for the log itself): a snapshot and its events hold only the sessions the grant gives (nothing about another's reaches it, by name or id, and its seqs jump the gaps); each kind of change is one event with the next seq, a program's end says exited, and the terminal leaves only once it is removed, and the events rebuild exactly what a fresh snapshot says; a reconnect resumes after its seq while the events are kept, and is sent `Missed` and a snapshot from another epoch, a seq never reached, or once more than 1024 have happened; a subscriber that stops reading is sent `Missed` and a fresh snapshot, never a backlog; a program setting its title 300 times is told at most once per 100 ms, the latest last; the seq carries on in the same epoch across a planned restart (resuming from before it refused), changes the old daemon makes after its handover never let a client resume onto the next daemon's events (its log is sealed), and a crash starts a new epoch (`restart.rs`); a viewer granted another session while away has it after resuming (a session grant is always sent a snapshot); and a subscriber with a backlog of 600 unread changes is told a terminal exited before its channel says `Exited`, also when it subscribes again on that connection resuming from before (its first batch counts as sent, not everything queued); a subscription of one session never resumes; a seq from a subscription of one session resumes only that, on another connection too (its derived epoch); a seal keeps nothing, a resume during it ends where a fresh snapshot is once unsealed, a channel waiting while sealed is let go by unsealing whatever its subscription sees, a terminal that changes while sealed is listed past the sealed seq, and a handover that fails to save carries on in a new epoch (`restart.rs`). A holder on its own (in major 1, saying its release without the commit in its hello: a daemon's legacy hello told nothing and logged, a preamble of later majors refused in words; `holder.rs`), and a message past the frame limit ending its connection and logged, as the daemon's link does in either major (`holder::claimed`'s and `link::connect`'s unit tests); holders of each major adopted when a daemon starts and driven (input, output, a resize and the exit): major 1 by its `.major` file, after a crash with no record and also over an older holder's record of legacy left for its pid, and by its terminal's record once the file is gone, and legacy at revisions 9, 5 and 1 by having neither, then after a planned restart, sent nothing past its revision, and one whose `.major` file names a major this daemon doesn't speak, or no number, reported and left running; a starting daemon removing a `.major` file with no socket and a dead holder's beside its socket, but not one newer than the socket, and a holder of major 1 whose terminal list passes the 16 MiB a daemon gathers refused, logged and reported (`restart/holder_majors.rs`, and `holder::major_file`'s unit tests: written 0600 before the socket is bound); a holder of major 1's terminal list in pieces: 300 terminals with the longest folders split into frames within the limit and gathered whole, a hang-up between pieces reached again with none of it adopted, and a list past the bound refused (`holder::m1`'s and `link::greet_one`'s unit tests, and its golden bytes); a real holder process's `.major` file there until it exits, and gone with its socket when it is killed (`crates/yori/tests/restart.rs`); handing over, adopting, exact and approximate screens, the forward-only rule, a holder of another generation left running, a holder that isn't answering (its terminals unreachable, then carrying on exactly when it answers) or keeps hanging up (tried again with a growing wait), an approximate screen nudged so a full-screen program draws it again, and a nudge the holder finishes after its daemon has gone (its program seeing the smaller size, held there by the test-only `Holder::hold_nudges` until it has, then its own: a busy shell would otherwise see both resizes as one); what a program started ending with it (a job in a session of its own, a disowned job, a daemon that forked twice), a process that clears its environment but stays in the session (ignoring hangup) ending with it, the accepted escape without a cgroup (`env -i setsid`), and nothing without the exact token or the session ever signalled; without cgroups, a user already near the per-user cap (a count given, no processes started) getting no cap, told why in `Status` and the log; no output lost before a daemon watches (deliberately 500 ms late): a new terminal's first 3 MB, several created at once, and a planned restart's flood before the new daemon watches, each screen exact, even when it watches 10 s late; a terminal the daemon can't show released at once (`Release`), and one a daemon never watches or releases freed by the hold cap (30 s, shortened for the test) (`restart.rs`, `holder.rs`). When each of the command line's restart and stop tests ends, its scratch machine (`crates/yori/tests/restart.rs`) stops every process whose command line names its folders, its test's daemons and holders and any it never learned of, such as a successor `yori restart` started that is still waiting for the home, looks again until none is left, and fails the test if one outlives that. A successor left alone takes the home once the daemon handing over is stopped, and runs on after the home is removed, reachable by nobody. Taking the home (`restart.rs`, and `lock`'s unit tests): a home removed and made again while a successor waited, with a daemon started in the new one, the successor refusing once its lock is let go and the new home's daemon still answering; and a socket something answers on left as it is, the daemon refusing to start. Exec, files and put (`remote.rs`): a viewer, an editor and an Owner of one session are each refused exec, read, write, edit and list, the refusal naming no session, id or path, and nothing ran or changed; a put to a terminal outside the grant is refused exactly as one that doesn't exist (by name and by id), an editor not driving and a viewer are refused, the driver and an owner may, a second file of one name takes the next, and the folder goes with the terminal; an exec's output never takes more than its channel's 1 MiB of credit until it is granted back, then comes to exactly the 1 MiB bound, cut; closing an exec's channel ends it and its background job; an upload past its size or its credit fails and leaves no file, temporary or not. An exec that fails to start (a folder it can't enter) leaves no holder behind; a child an exec left in a session of its own (`setsid`; found by its token, there being no cgroup in-process) is gone by the exec's end; reading a FIFO is refused at once and channel 0 carries on; a put whose sender stopped driving meanwhile is refused as it ends, with nothing left. The files module also tests that removing a put folder never follows a symlink on the way down (nor makes anything), that in two bounded races (2000 tries each, a thread swapping `yori-<uid>` for a symlink to another folder and back) neither a removal nor a put ever reaches that folder, that a base others may write to is refused unless it is sticky, the private runtime folder is preferred, a read-only file is refused, a stamp tells a replaced file from the one read, and a long name of 4-byte characters still gets its temporary file; `holder::spawn` tests the login command built for POSIX shells, fish and the rest, and runs it through each shell installed. The files module's own tests (`files::tests`): paths checked and resolved, atomic writes keeping the mode and leaving nothing behind (also when cancelled), only-if-unchanged refused after a change or a removal, writes through a symlink, edits in order or none, listings, and put's private folders (never over a file, a symlinked folder refused). The structure documents (`tests/structure.rs`, and `structure`'s unit tests; each test of a session's structure shares it first, as a solo session keeps none): two homes: a solo session keeping no structure and every edit to it refused, another of the owners' devices sharing nothing; a session shared once a member has a role, said by an event, its first tabs only from an Owner (an Editor's edit refused until then), and solo again once the member leaves for good, told before its tabs go and the file keeping them no more, a fresh snapshot agreeing; a solo session's tabs dropped from a structure file of before two homes when the daemon starts, a shared one's kept, the file written again; edits told to every subscriber so a snapshot plus its events equals a fresh one, a Viewer refused and an Editor not, a member sent no pins and no other session's structure, a pin's folder as resolved, a pane going with its removed terminal and a structure with its session, the structure and pins across a planned restart, a newer file and one needing a feature this release lacks left alone (every edit refused, saying why), a damaged one moved aside, and a later release's pinned item and field written back around an edit, the item in its place; the file's body (`structure::body`'s tests): read back as written, a later release's file written back byte for byte, a pane's and a pin's later fields following them through closing a pane, a split, grouping and ungrouping, a tab holding a later part or an axis this release doesn't know, nested past the bounds however deep, past the tabs' or pins' bounds, or whose parts aren't one layout kept unseen and written back as it was (in its place when the tab before it goes), a group holding a later item kept with its pins, a session whose own entry isn't understood written back by the keeping helpers alone, a file needing a feature refused before the rest is read, nothing a write left out coming back in the next, and a session dropped and back before the write lands written with nothing of its old entry (the sessions dropped since a write noted until one takes them in, `structure::dropped`); what a kept tab or item holds taken from every edit (`structure::tests::kept`: no `Begin`, `AddTab`, `Split`, `Show`, `Pin` or new group taking a kept id, terminal or path, and a pin unpinned and pinned again by a daemon written with nothing of before); a session keeping its kept tabs when its last shown tab closes, written with only those, and losing them going solo (`session::tests`); its golden files (`structure::tests::golden`): 0.1.1's read as 0.1.1 read them (their `Debug`, kept beside them) and written at the file major before a starting daemon answers anyone, and this file major's written and read; every edit and every refusal, two splits of one pane both kept, each bound, what went remembered within a bound, and a property test that any order of 120 edits (300 seeds) leaves a valid structure and a refused edit changes nothing; the events' pins only to an Owner subscribed to every session, and their weight bounds; an edit caught by a handover's last write refused (never answered and lost), every edit answered after its event, and the pins stopping at 256 KiB (folders with paths of about 4000 bytes). Over QUIC (`crates/daemon-scenarios/tests/structure.rs`, the run's loopback network): a Viewer by key code refused changing a layout in the daemon's words and sent no pins, an owner's other device sent them. Foreground programs (`events.rs`, `holder::program::tests`): an interactive `sh` listed as its program, then `sleep` typed in it, then `sh` again after Ctrl-C, nothing once it has ended, the events adding up to a fresh snapshot; a `python3` script run from the shell with a secret argument listed as `agent.py`, `python3 -c` code as no script, and no argument or folder in anything a subscriber is told; the script picked past options and their values (`bun run`, `deno run -A`, `--`), never code or a module, separate, joined, clustered or after `=` (`-c`, `-cCODE`, `-Ic`, `-ne`, `--eval=…`, `-mMOD`), standard input or anything that isn't a file, and never an option's value (`--env-file .env`, `--title`, `-C`, `--cwd`, `--cert`), nor anything after a long option it doesn't know (`--env-file-if-exists .env`, `--check-hash-based-pycs always`: the scan fails safe); a title a program gave itself (npm's) bringing none of its arguments; a slow read given up after 200 ms and none made until it is done, a process seen unchanged keeping its script meanwhile and another never getting it; a name cut by the kernel made whole never past the executable's own (`exec -a …-S3CRET`); names without bidi, tag or other format characters, made so again by the daemon (`yori_proto`); versioned interpreters (`python3.12`); the name a program was started as, made whole when the kernel cut it, from the executable or an `argv[0]` that starts with it only; names bounded, without control characters; nothing read outside the terminal's session. The machines this home dials (`tests/network.rs`, and the event log's unit test): added, renamed, a refusal kept and cleared, removed, each one `Change::Machines` to an Owner of the machine's subscription (one of a single session too), none when nothing of them changed (added again as it was, the same refusal again, a device trusted), and none ever to a member's. Orchestration (`tests/orchestrate.rs`): a call from inside a terminal is made by a real process in it, this test binary started again as the terminal's program (`a_client_in_a_terminal`, ignored on its own), connecting to the daemon's socket; the caller's authority (the owner's terminal, a member's, outside every terminal, a token carried by a process elsewhere), helpers ending with their parent and bounded, and typing that never takes control, waits for a pause, is refused while another person drives and is encoded in the program's modes. The private move (`tests/private.rs`): an Owner's move in one step (control ended and said how, the Editor's and the Viewer's channels closed after `TakenPrivate`, their subscriptions told it left with nowhere named and nothing of the new session, the Owner's told the new session first, a fresh snapshot equal to what the events add up to, the pane gone from the shared session's tabs and an edit naming it refused saying why, the Owner's channel carrying on and typed into, nothing after the move reaching the others, and the old session's history recording the move after the control it ended); every refusal (an Editor, a Viewer, a solo session, an ended terminal, a session's only terminal, an unknown one) changing nothing; a client of 25 told it as `TerminalRemoved` and in words, never sent what it can't read; the terminal in its private session after a planned restart and after a crash; and an agent's helpers going with it (`tests/orchestrate.rs`: in the same step, still its helpers there, control of one Kai drove ended and his channel closed saying who, an ended one going too, still ended and its helper, and Ana's pane on it closed saying who), and a helper alone refused. |
| CLI integration | `crates/yori/tests` (the real binary, scratch homes and scratch copies of the binary) | ~1 s | What needs real processes: restarting onto a new build, a crash, a holder dying (lost), a holder stopped (SIGSTOP) across a restart (unreachable, then exact once it runs again), `yori attach` reconnecting, and `just install` run from inside a Yori terminal (`restart.rs`); holders running from their build's copy (an old one after `just install`), a running daemon keeping its build when its binary is replaced, a missing or damaged copy made again or reported, a drained build's copy removed; each terminal's own token, which the daemon and holders don't carry, and neither `YORI_BIN` nor `YORI_APP_YORI` in a terminal or an exec of a daemon started with both (nor in an exec that asks for one), and what a terminal started ending when its holder dies, even while no daemon ran; against stand-ins for daemons older than 0.1.1 (one from before holders, and one of the last build before 0.1.1), each asked nothing and left running, `restart` and `holders` exiting with 3 and every command saying to stop it (`restart.rs`). The daemons' copies go on disk too (the scratch home's `builds/` links there), not in `/tmp`. A debug `yori` is about 100 MB, so `restart.rs` makes each build it needs once per test process (removed when it exits) and links it into each machine, and puts a build's copy in the home, linked, before it starts a daemon of it itself, as if one had run there already; only `a_daemon_keeps_its_build_and_its_copy_when_its_binary_is_replaced` (and daemons that `yori restart` starts) make the copy. The client contract tests, `remote.rs`, `limits.rs`, `connect.rs`, `orchestrate.rs` and the scenario harness do the same with the one binary they run: one copy per test process (per run, for the harness) under the target dir, linked into each home before its daemon starts (`yori_daemon::holder::builds::Shared`), removed when the process exits. The app's smoke checks don't: they reach the daemon only as a program, so each of their daemons copies its own build, as one a person starts does (no slower). The build hash is its own crate, `yori-build-id`, optimised even in debug builds, and a daemon hashes its binary as it copies it (one pass): a daemon in a fresh test home listens in about 0.1 s (0.3 s with 12 starting at once), where hashing and copying a debug build took 0.7 s (3.8 s). The harness waits up to 60 s for a daemon to listen, not a check's 10 s. Every wait there is for something to happen, with 60 s at most, and a daemon that exits before it listens fails the test at once with what it said, so a busy machine (two copies of the suite at once) slows the tests but doesn't fail them. Built-in limits (`limits.rs`): a terminal with a test cap of 32 whose bounded loop tries to start 100 `sleep 30` stops at the cap, `yori holders` says it hit it, and ending it ends them all; a chain that keeps re-forking (at most 300 generations, each with a cleared environment in a new session, so only `cgroup.kill` reaches it) ends with its terminal, and so does `env -i setsid` (no escape with a cgroup), even when its holder is killed (the daemon kills the recorded cgroup); without cgroups, a process that cleared its environment but stays in the session ends when its holder dies (the daemon's own sweep, by the recorded session); the slice's memory guard read back from `memory.max` (80% of RAM when nothing set it, even with another runtime setting on the slice; the user's own setting kept, even `MemoryMax=infinity`); without systemd, `RLIMIT_NPROC` read back with the shell's `ulimit` and `yori holders` saying "per user" and "no memory guard". The cgroup tests make their own slice (`yori_tests-<random>.slice`), stopped and reverted at the end, and say "skipped" without a user manager. `yori exec`, `yori file` and `yori put` against a real daemon in a scratch home (`remote.rs`): both outputs and the exit code passed on, the folder it runs in, input only with `--stdin`, 124 at a timeout, `--json`; write, read, edit and list, an edit refused as a whole, a write with a stale stamp refused; a put to a terminal that isn't there refused. Orchestration's exit codes and `--json` (`tests/orchestrate.rs`), `--on` refused from inside a terminal (its token in `yori`'s environment). The install script's guard (`tests/trial_install.rs`: the script with this build's `yori` and `YORI_TEST_REAL_HOME` and `HOME` one scratch folder): a real install lands in the stand-in's `~/.local/bin`; the install folder or `YORI_HOME` moved alone, a link to the real install folder, a home inside the real one, a relative folder, a moved `HOME` with its defaults and a `yori` from before the check are each refused with their exact line, writing nothing and connecting to no stand-in daemon; `--real` installs outside the defaults. `yori update` checks its own folder the same way first (`tests/update.rs`). |
| Relay, at a machine's end | `crates/relay-client`'s `tests/` (a machine's end against the relay program, started for the test by `yori-test-relay`); real relays on 127.0.0.1, ports the OS picks, a certificate made for each test | ms to seconds | `dial.rs`: a dial asked of a relay that is gone failing at once, and one given up after the relay opened it hung up. `limits.rs` and `proof.rs`: what a machine makes of each of the relay's limits (`Busy`, `AddressAtLimit`, `TooFast`, and `KeyAtLimit` in `proof.rs`). `tcp.rs`: one whose UDP gets no answer for a second reaching the relay over TLS on TCP at the same port number, by the HTTPS request upgraded to the frames, and one whose first packet is lost still reaching it over UDP within that second. `unreached.rs`: each case a machine that reaches no relay is told, by its type: behind a proxy that ends the machine's TLS and reads it, a machine that trusts the proxy's certificate is refused its proof (`Intercepted`) and one that pins the relay refuses the certificate (`NotItsCertificate`); a wrong pin over TCP alone names both causes, and with UDP answering is `Unreachable`; a network that lets nothing out is `Blocked`, saying Yori doesn't go through web proxies; a relay that refuses over UDP at its cap is `Busy`, never `Blocked`; a name with no address is `Unresolved`, over UDP and over TCP alone; in paused time, `src/open/race/tests.rs`: a lookup that outlasts UDP's second and finds nothing is still said as that, since the second runs from the first handshake sent, never from the lookup, ending at the take-over's limit when that comes first, and a lookup that answers with no time left sends nothing; `src/open/tests.rs`: a lookup with no answer in its time (a take-over's limit, or TCP's 10 s) found nothing, TCP takes the connection's one lookup of the name rather than looking it up again, and a name with no address over TCP is `Unresolved` when nothing answered over UDP; an expired certificate is `Expired` over UDP and TCP, naming the clock; one that takes TCP and says nothing has `Stalled`, naming the relay or a box on the path (its 10 s waited out). `attempts.rs` (sockets of the test's own on ::1 beside a relay on 127.0.0.1): a refusal over UDP at one address said though the other kind never answers; TCP to an address of each kind at once, so one that drops everything (a listener whose queue is full) never holds up the other; and a QUIC handshake whose stream comes after the UDP wait still UDP. Taking a place over: unit tests (`client/tests.rs`, a relay by hand on an in-memory stream), a take-over whose dials' packets come ahead of its `Proved` taken, its holder hearing them first and in order, and a take-over lost before its `Proved` leaving the connection going for the next, which proves the secret before as a later number and says it holds its own; a connection whose old transport ends after a take-over was given up waiting for the next, shown on the reader itself, and only until the relay was last heard its silence ago (paused time); a dial answered to the old connection answered from the place, one ended while the machine was away ended, one made meanwhile told and accepted; squaring what an end knows with a place (`client/dials/tests.rs`); a refusal other than its place being gone ending nothing, at the machine and in `crates/net` alike; a place's word heard outside a take-over, or past 1024 dials, ending the connection; a dial asked as a take-over moves the connection counting as asked where it went; through a machine's end (`tests/take_over.rs`), the holders keeping listening and every dial from a new address, and a take-over refused for a place the relay gave up ending the connection at once. `crates/yori/tests/relay.rs`: `yori relay`, whatever it is given (none, the relay's own arguments, `--help`, ones it never took), saying in one line on stderr where the relay went and exiting 1, printing nothing else and making no home. |
| Reaching a machine by its key | `crates/net` unit tests (`relay/address.rs`, `relay/key_address.rs`, `trust/relay.rs`, `pair/tests.rs`), `crates/daemon/tests/home_relay.rs` and `crates/client/tests/home_relay.rs` (daemons on loopback and the relay program, started for the test by `yori-test-relay` with a certificate made for it), unit tests beside the code in the daemon, the client crate and `yori` | ms to a second | How a relay and a `y1:` address are written and refused; `network.relay` (the hosted default, a port, a pin, `"off"`, unreadable is off); what the trust store keeps (a machine's relay and its toggle, who reaches this machine through its relay, an invite for anywhere; nothing written until there is something to say); a daemon at its relay only for a window for anywhere, gone when it closes, and never for one on the LAN; a machine with no relay refusing; two daemons pairing both ways by a `y1:` address through the relay and both staying at it; a machine paired on the LAN kept with its relay off, an owner on another machine told the home relay and turning it on and off (`ReachMe`), the home's entry following (`MachineRelay`); through the client crate, a home keeping what a machine told of its relay and `Client::set_relay` at both ends; protocol 38's bytes, shape fields and capability; and in `crates/net/tests/relayed.rs`, a dial through a relay alone that isn't reached (a name with no address, a port that lets nothing through) ending with the relay's case as a value (`DialError::RelayUnreached`). |
| Going direct | `crates/net` unit tests (`relay/direct/`: `probe.rs`, `replay.rs`, `prober/tests.rs`, `going/tests.rs`, `paths/tests.rs`, `send_rule/tests.rs`, `pair_filter/tests.rs`, `exchange.rs`, `own.rs`; `quic/moving/`: `frame.rs`, `pump/tests.rs`), `crates/net/tests/direct.rs` (the relay program, started for the test by `yori-test-relay`, and a network of the test's own between the two machines on loopback, `tests/network.rs`, that can be cut, made slow or pass probes alone; what tests give the machines to tell as their addresses comes with `yori-net`'s `test-hooks` feature), `crates/net/tests/moves.rs` (a move held up, given up or cut short; places; closes as a process exits; hearing; migration and new addresses; who may carry on), `crates/net/tests/relay_dials.rs`, `crates/net/tests/new_network.rs` and `address_gone.rs` (a test network of the tests' own whose machines' addresses come and go, `tests/host.rs`: what is sent from an address that is gone fails as the kernel's sends do, nothing arrives for it, and every datagram that leaves is recorded), `crates/net/tests/restart.rs`, `crates/net/tests/send_rule.rs` (the send rule at a listener, its relay on another loopback address), `crates/net/tests/namespace.rs` (`just root-tests`: network namespaces, the wire captured), the trust store's and `crates/daemon/tests/home_relay.rs` for told addresses, `crates/daemon/tests/moved_in.rs` (a move let in as a fresh dial), S-082, S-133, S-134 | ms to a few seconds | A probe's tag is its maker's key and end, any changed byte undoing it, and only a datagram of exactly a probe's size with its mark read as one (a QUIC packet with its fixed bit greased and the mark after it isn't); its id changing with either end's addresses and the session; a ping answered once, at most 32 a second, and a pong counting only with the challenge of a ping sent to where it came from, within the quiet time, so neither a stranger, an end's own probe sent back nor the other end itself can make one for an address it didn't get the ping at; where a ping came from making nothing a path, and an address another machine's connection is dialed straight to never taken; what comes from where a connection was dialed straight to being its while it lasts; probes taken out of batched datagrams with the rest kept in order; a try's rounds, its bounds, the retry, a change of addresses tried at once but never sooner than `direct_try_least`, an address that never answered left until the retry, a ping from it, or the other end telling it again after leaving it out, and a socket of this end's the other end newly has running the try again at once, a path left when quiet or when the connection's packets go unacknowledged; the address exchange told again until had, stale changes ignored. The stream beneath a connection that moves: frames read back as written, too big or broken ones refused; bytes both ways and the finish; a move resending from what the other end delivered, through a dead path and through many moves, in order and once. Over loopback: going direct once let in, on a new connection that finds bigger packets than a relay carries, and back to the relay when cut without the connection ending; bytes written through every move arriving once and in order; a move to a path slower than the relay never ending the connection; a connection gone direct outliving its relay and its listener leaving it; a path that passes probes and not QUIC left for the relay; a path back taken again at the retry; an address told later tried at once; nothing told or probed before the daemon's word, nor ever for a pairing; an address that answers as nobody can never taken, pinged three times in its try. A dialer's place at a relay keyed by how the relay is checked; the addresses a machine told kept by an owner's home only, replaced when it tells again, and dialed too. A move with every place of its key taken; a daemon too slow to answer, an answer that comes after the dialer gave up, and a path that dies before the move is finished, each leaving the connection going and losing nothing; the old connection closed by the end that accepted; a move back through a relay that restarted; a stream that carries what none does ending its connection; closes heard at once as the dialer's process exits, moved or not, and for a pairing; a hearing made before a move hearing what carries the connection now through an outage; a dialer heard from a new address carried on a new connection, never by quinn's migration; a dialer whose addresses change re-dialing straight; a look asked for done at once; only moving connections taking datagrams; connections straight to one address each hearing their own; only addresses another machine could reach, and where it was reached, told on, and kept within bounds as the store is read; a stranger's move and one of a key no longer trusted refused as a fresh dial is. A listener and a dialer that move to another network keeping their place at the relay by a take-over, every number typed arriving once and in order, and no id of the old connection to the relay leaving the new network; a listener whose take-over is lost with its network before its `Proved` came taking its place over again from a third network with the secret before, and one that moves again while its take-over can't finish taking it over from where it is now, over UDP, every number arriving; a dial ended while its dialer is away ended there and its next connection made at once; a dialer's relay connection from a new port after a move and a listener's from the port it had; a socket the place moved off sending from a later network nothing but what was heard there, a straight path from it carrying both ways past the quiet time while its replacement's handshake is held up, sockets closed once unused, a socket that can't be bound tried again soon with nothing sent meanwhile and said once, nothing a place sends as it goes direct leaving a network it hasn't seen yet, and a move to a network that gives the same address going on from a new socket (`sockets.rs`); a pong from the address its ping came to (`paths/tests.rs`); a listener's connections to its relay each sending from where it was first heard (`sent_from.rs`); the process's networks by state, from recorded readings: an interface gone from the link dump and back with the same index a new epoch, a carrier blip one, a router advertisement and DHCPv4 two seconds apart one, a route deleted and added back none, a gateway replaced in its family's set one and a second router none, a router's hardware address changing one and one unknown never compared, a new network's old routes still usable at its first look one extra epoch at most for each family and a stale neighbour entry remembered for none, the first look settled, a veth with no default route coming and going touching no other interface, the caps (`system_networks/epochs/tests.rs`); a bridge's physical port, a bond's under it and a VLAN's link moving its carrier, a veth, a tap or a link into another namespace never, nothing below four levels (`system_networks/carrier.rs`); settling once quiet with a gateway, at the most from the first change, a flapping carrier settled no more often than every 8 s (`system_networks/settle.rs`); an address left only when still missing a quiet time later, a tentative one neither missing nor new (`system_networks/held.rs`); a thousand words a second from the system making at most four looks, a look asked for begun after it, a snapshot published only when something changed, networks that can't be read said once (`system_networks/looks/tests.rs`); the links, addresses, default routes (every table but the local one, multipath next hops, none dead or whose link is down) and neighbours of Linux's dumps, and macOS's default routes (scoped ones ranked after) and link-layer entries (`platform/network_state/`); words the system dropped only waking a look (`platform/network_events/`); a place's sockets: one on each preferred address another machine reaches of the settled interfaces with a default route, a port of its own each, told in the binding order, none on a tentative, deprecated or link-local address nor on an unsettled interface; a change on one interface closing only its sockets, gate first, the relay's only with its own, an address leaving or an interface going closing its; a socket bound on demand told ahead of eager ones and closed once unused for the idle time; one a flow wanted before its interface settled bound and told at the look that finds it settled, and forgotten once its address leaves; at the cap nothing more bound, the relay's kept, said once (`relay/place/sockets/tests.rs`); the order at the cap, a socket displaced only by one ranked higher, and no two displacing each other in turn (`relay/place/ranking.rs`); a transport connection to the relay that this machine cut waiting for a take-over rather than ending (`relay-protocol`'s `client/tests.rs`), one over TCP cut with a reset (`client/cut.rs`) and bound to its endpoint's address (`client/open.rs`, Linux); a take-over under way made again once the relay is reached from another address (`relay/follow.rs`); a test's listed addresses answering a datagram's source as the system would (`own.rs`); a socket moved off under the same address sending nothing from it while its connection to the relay waits for the take-over (`sockets.rs`); what `yori`'s dials say going to an attached window while it holds the terminal, never over another note, and written to stderr once it lets go (`crates/yori`'s `saying.rs`, `attach.rs`); a pin on one of two addresses of one interface holding whichever the system prefers (`paths/pins/tests.rs`); a pong proving a path by its ping's ids and a path keeping its ids and the other end's from there until it is left (`prober/tests.rs`); the open dials waiting for a place looked for (`place/places.rs`); squaring with a place of exactly 1024 dials taking it over and accepting each, 1025 ending the connection, a squaring a later take-over overtook saying nothing, and frames said all at once waiting their turn, leaving room for a frame said meanwhile and holding up nothing the relay sends (`relay-protocol`'s `client/tests.rs`, `link/tests.rs`); a socket on another port no other network; a session ending at once as the connection it moved to is reset, its old path still open; a socket's connections to its relay forgetting the one that sent least recently, never the one that carries its place; the root test removing the namespaces a killed run left (its capture stops by itself, and the test, not a side without this user's groups, moves the near side); a dialer whose address disappears while direct going back through the relay (counted as it is put back, however soon a path from its new address takes it again) and direct again from its new address, with nothing of the old connection, and no probe with an id from before, leaving the new address, even before it has looked at its own addresses again (on the test network, and on Linux with a real address in network namespaces); on Linux in network namespaces, a dialer whose link drops and comes back with its address, and whose route to the far side moves to another link while the address stays, going on from a new socket each time, none of its sockets sending anything from the first address once a look begun after the route moved is done, staying relayed as typing goes on past a retry, so the far listener has tried the near side's new socket, with nothing from the far listener's port on its second link, and, the far listener bound to every address as a daemon's is, going direct again over the second link (`namespace/same_address.rs`); the send rule's root tests and the reset of a relay connection over TCP judged from when a look begun after the change was done (`SystemNetworks::looked_again`), nothing but resets on the old pair after it (`namespace/send_rule.rs`, `namespace/per_address.rs`); and a link dropped and back ending its epoch (twice when a look falls between the drop and the return), a router swapped for another at the same address ending one with no carrier change (`namespace/epochs.rs`); in network namespaces too, a link deleted and made again with its name and address sending nothing from the old sockets once seen, a connection to the relay over TCP whose epoch ends sending one reset from its port and nothing else, never a FIN, and a carrier flap on a second network moving nothing on the first, nothing of the first's socket crossing the second (the far listener bound to every address, so on both networks, and the second answering nothing at the near side, so the path is on the first) (`namespace/per_address.rs`; what a place's sockets send recorded as they send it, `namespace/recording.rs`); test dialers and the tests' listeners on loopback telling no address of their own (`relay_support::on_loopback`, and the scenario harness's clients a file never written), so no socket bound on the host's own networks reaches around a test's network, and no change of the host's own networks while a test runs reaches a test listener's log; a place's pong only where the route back leaves from its ping's address, a listener's wherever, and a route found moved stopping what goes there from its address until found back (`paths/tests.rs`); addresses not yet had told again on the connection that carries a session next; a listener that starts again felt at once, by a reset, straight and gone direct. A relay that stops answering: an early `Ping` after a send unheard for `relay_ask_after`, the answer wait growing with the measured round trip, said once until heard again and never while a take-over is under way or just proved, against a deterministic model of the transport (a relay dropping the machine's source port found within 5 s typing and 13 s idle, ten minutes at one in ten lost and a 300 ms round trip saying nothing; `relay-protocol`'s `client/answering/tests.rs`, `client/tests.rs`); the unanswered backoff (`relay/follow/unanswered.rs`, `relay/follow.rs`); a place whose NAT forgets its mapping taking its relay over from a fresh socket, losing nothing (`tests/unanswered.rs`, and behind a masquerading router in `namespace/rebinding.rs`). A take-over's time budget: attempts doubling to `take_over_retry_most`, at once on a move, none past `take_over_least` before the place's deadline (`relay/follow/schedule.rs`, `relay/follow.rs`), an attempt's waits cut to the deadline (`client/tests.rs`); the race of a relay's cached addresses, the first handshake taken and every other dropped, a lookup joining, at most 8 of each family (`client/open/race/tests.rs`); a listener losing IPv4 taking its dual-stack relay over over IPv6 and UDP after one proof (`namespace/dual_stack.rs`). A straight move dialing from the socket its proof names while open, even replaced, and refused once it closed (`relay/place/tests.rs`). A long-lived place: the public address told only while the relay connection is proved on an open socket, none while reconnecting and no leave said then (`relay/place/tests.rs`); a dialer's place back at a restarted relay by itself and a direct session moving back through it, a process's places given up and waited for as it ends, and a listener going to another relay closing what came through the old one with code 3 before its leave (`tests/long_lived.rs`). Resuming: the resume backoff, kept across resumes (`relay/direct/resume.rs`); a relayed session resuming through its relay restarting, losing and doubling nothing, one that resumed three times and then went direct moving back to the relay when that path is cut (a resume is begun once for an underlying connection, named by the number of the move that made it, never by quinn's `stable_id`, which a later connection can share), one whose relay stays away past its idle time ending with it, a direct one whose path dies while the relay is down moving back through it once back, one whose path dies with its relay gone for good resumed once and idling out, and one whose listener closes to restart taking the restart (`tests/resume.rs`); a move its daemon refuses leaving the connection to move again, one straight from where no ping came turned away for now (`tests/moves.rs`); a starter's and the relay connection's pair held past the filter's bound, a relay connection over TCP cut inside the look, and a listener bound to one address sending from it alone, never pinned to where the system would send from (`pair_filter/tests.rs`), a socket acting on looks past one whose lookup failed (`on_networks/tests.rs`), and a connection over TCP dialed only where its pair holds (`relay-protocol`'s `client/open.rs`); a stranger's move and one naming no live session answered "no such session" (`tests/moves.rs`). |
| Harness | `crates/scenario/tests` (the core's, on process machines) and the daemon's end's `crates/daemon-scenarios/tests` | < 1 s | The harness itself: checks fail with what was seen, the scenario limit, cleanup, the catalog matches the code, every scenario that reaches a server is tagged `ssh`, a killed harness leaves nothing behind, a deliberately broken expectation leaves a failure report to fix it from, a pass keeps its story and summary in its own folder, the last five failures and the last five passes of one id are kept apart even when runs finish together, an in-process machine's daemon logs to its home with tagged lines, and a run of a `fast` scenario said to have taken the whole 5 s budget (its time is set, nothing waits) is flagged but still passes. The network shim (`tests/net.rs`, against plain UDP on loopback, each test sending a fixed, small number of datagrams paced by the link's own counts): a clean link carries datagrams both ways through its fronts (loopback, never a port below 10000, never the far end's own address); latency delays each way and jitter never reorders; a 30% loss at one seed drops the same datagrams of the same traffic every time, and another seed others; a partition drops everything, both ways or one, until it heals, and loses what was still queued; a way's queue holds 1024 datagrams or 4 MiB and drops (and counts) the rest; each sender has its own flow, the oldest dropped past 32; no end may listen at the network's own sockets (a front, another link's, a flow), so nothing loops, and what comes from or goes to one is dropped (`net::tests`); a flow passes back only what its end sends, a stray refused; on Linux, an end whose port refuses makes its front refuse (the OS answers "port unreachable" at the front's address, the link seeing none of it) until the end listens again, when the front does too, where it was; a cut link, both ways or the end's own, says nothing though the front refused before it, takes what is sent into it, and refuses again once healed; a sender whose path died hears nothing from a front that refuses another; the first refusal takes the link's round trip; what an end sent before it stopped listening arrives ahead of its refusal; a refusal still on its way when the end listens again refuses nothing; a timed partition puts back a one-way cut it found; an end that listens nowhere is unreachable; only loopback is ever a target, and every condition (latency or jitter that would overflow too) and the number of links is bounded; jitter varies each delay and never reorders; a seed that isn't a number stops the run; a network taken down frees its ports; a run's story says its seed and what each way did; and an in-process machine, like a process one, runs with the harness's `config.toml` (its settings in effect, not only the file) and keeps its key on disk; once the transport exists nothing waits for it, and a scenario that failed a step before saying it was pending fails (`pending.rs` tests that only a scenario `MAY_PEND` lists may be pending, only for its own task, and only while that task is in `UNBUILT`). `machine.rs` tests that a daemon saying it listens beyond loopback fails the run and the `config.toml` every machine gets. Test-only scenarios live in these files, outside the catalog, and write their reports to their own temp root. |
| Scenario | `crates/daemon-scenarios/scenarios` | seconds | Real processes, real PTYs, several people and machines, end to end. See scenarios.md. |
| Client crate (built on protocol 3, then version 4, then 5 and 6, then 7, then version 8, then version 9, version 10, version 11, version 12, 13, 14, 15, then 16, 18, 19, 20 and 22, 21, 23 to 25, 26, and now 27) | `crates/client/tests/contract.rs`, unit tests in `crates/client/src` | ~20 s | One suite through the crate's public interface only, so a protocol change inside the crate is proved by the same tests (moving them to version 4 took two changes: a terminal is attached once per client, so a second watcher is a second client; and the watcher that falls behind does so by its credit), each test against a real daemon that the client itself starts in a scratch home. The `yori` it runs is built first: the suite runs `cargo build --workspace --bin yori` (the one the test build made: "One build") into the target directory it was built in and takes the binary cargo reports (`YORI_BIN` names another instead), so a stale `target/debug/yori` is never what is tested. The client gets a wrapper around it that counts each daemon start, and a clean environment, so never the user manager or the real `yori.slice`. It covers: connecting starts the daemon and a second client reaches the same one; start and list; attach, the size before the redraw, typing and seeing output; a late joiner's redraw; resizing while driving (and a watcher's size and keys reaching nothing until it takes); a watcher that reads nothing falling behind (a bounded 8 MB fill takes its channel's credit) across 3000 resizes of rows only, hearing the new size before its redraw; taking and handing back control, and handing over to someone watching; control and presence per terminal (two drivers in one session, each terminal's driver and watchers on its channel and in the list); ending, which holds up no other request; an exit code, then removing; an exited terminal listed exited when its attachment hears `Exited` (never before), attached again showing its last screen with nobody driving, and listed until removed; keeping from the start and unkeeping; leaving a session ending its attachments without an exit; detaching and attaching again at once; refusals that change nothing; several terminals in one session; a client held away (`Client::hold_disconnected`, only with the crate's `test-hooks` feature, which its tests turn on) while another starts, ends, removes and keeps terminals, coming back to exactly a fresh client's list and carrying on with the next event; the client driven from a plain thread with no runtime (as the app's executor does); `yori restart` reconnected by itself with a redraw, no second daemon started; a daemon stopped for good started again (once), with requests answered at once meanwhile. Its panes feed a `yori_vt::Screen` and call `fed`, as the app's do. A wait that times out says what it waited for and what it had seen; a failing test prints its daemon's log. Every daemon and holder of the home is stopped on drop, failing test or not. Unit tests: the waits (100 ms doubling to 2 s), the daemon lock read without being held, where `yori` is looked for, the listing turned into the app's sessions (ids, folders, titles, each terminal's driver and watchers, an exited one listed until removed, a terminal found by id or address), the messages turned into events (a redraw after catching up held for its size, an unreachable notice told once, who asks to drive named), the resumed seq moved only by the replayed events applied (`Resumed` leaves it), a gap asking for a fresh snapshot and ignoring events until it comes, unread changes of driver and size keeping only the latest, driver first, an ask to drive waiting once per member and at most 16 errors, and credit granted for exactly what was fed, each message's 64 once all of it was, nothing for a channel that went. On version 6, against two real daemons over loopback QUIC: `machines()` and `key()`, an unknown machine refused listing the known, `connect_to` starting, attaching and typing on the other machine with the same interface (its owner there seeing it), and a machine that stops trusting this home's key ending the connection (`Reconnecting`) and then saying why (`Error::NotTrusted`). On version 7: two machines paired through `open_pairing` and `pair` (the same code on both, both confirming, then `connect_to` online with its round trip), `nearby` against a loopback stand-in for the LAN, and a machine that goes quiet behind a relay: `NotAnswering` after 10 s, at most 64 KiB of keys passed on and the rest refused (`Error::KeysNotSent`), what was passed arriving on the same connection once it heals. On version 9: a session's first tab and a split made by one client shown exactly so by another (its session shared first, as a solo session keeps no structure: a member joined by a key code from a machine of their own), each call returning once the list shows it, an edit that no longer fits refused with the daemon's reason, and a pin made by one client seen by another, its folder as resolved; unit tests turn the flat parts into trees (a tab that isn't one left out) and the app's edits into the protocol's. On version 26: whether a session is shared (`Session::shared`, `Feature::Shared`) as its daemon says, solo (an edit refused, saying so) until a member joins, shared then (an Editor's edit refused until the owner's device gives its first tabs), solo again once they leave for good, with no tabs there; a unit test reads it from the listing and none from an older daemon. On version 10: each terminal's foreground program listed (`Terminal::program`, `Feature::Program`), following `sleep` started from a shell and the shell again after it. S-051's outage: through the harness's network shim (`yori_scenario::Net`, a dev-dependency) at 150 ms each way, 64 KiB typed into a partition of about 12 s (the 9th 8 KiB input refused, keys not sent) reach a program that reads them within 3 s of the machine being heard again. Against a daemon the test plays on an in-memory connection (`v15::fake`): 5,000 single keys queued while the machine isn't answering arriving as one message, in order, once it is heard again, then Ctrl-C and the lines after it going one message each; merged keys never crossing another call or a signal key, and a full 8 KiB message going at once; an exec's output kept to 1 MiB whatever the daemon sends (said cut), a channel closed before its exec ended leaving nothing closing and sending no `Close`, and an exec given up on while 1024 frames wait still closed. On version 14: `machine_list()` following a machine added, renamed and removed at the command line (another client of the same daemon) without asking, and one removed while the client was held away once it is back; `close_now()` on a client of another machine while a slow exec there is under way and another holder keeps the client: the exec answered `Closed`, the far machine's `yori net` listing nothing from this home within 2 s, and the next request `Closed` too. On version 15: an SSH address set with `set_ssh` in every client's `machine_list()` (`Machine::ssh`), one set at the command line (`yori machines ssh`) heard without asking, a bad one (a leading `-`, a space, empty) refused saying why, here or by the daemon, changing nothing, a machine not dialed refused, and one cleared gone. On version 24, against fake daemons of 23 and 24 (`v17::fake`): each terminal's agent's seen turn read from a daemon that keeps it, and every turn counted as seen from one before, so it shows Idle, never Finished, the agent state shown from it (`agents::State`: the words from state, turns and seen, and most urgent first, in its own unit tests), and `Attachment::seen` sent only to a daemon that says `"seen"`; 300 invitations each dropped before its invite is revoked, every invite still made (a dropped one closes its channel; a connection has at most 256). Against a daemon of major 1 the test plays: an event whose change the client can't read has it subscribe again at once, its listing the fresh snapshot; an answer it can't read, and a request case no release has, which that daemon says it doesn't know, leave the request not answered (`Error::NotAnswered`), never the daemon's refusal, which a value it refused by itself is; nothing at a listing's or a read's path told as a value is `Error::NotThere` with the path, told in words by a daemon without `not-there` is `Error::Refused` with them, never read as "not there", and a refusal that refuses no listing or read is not an answer to one. Against a real daemon: nothing at a path is `Error::NotThere` in major 1, in the words a legacy client of the same daemon is told (`major_one/files.rs`); and `yori restart` under a connected client is told through `Client::connection()` as made again once (`Serving { nth: 2 }`), after which a request is answered at once (`connection.rs`). Real git in a scratch repository (`git::testing`): files named `*`, `[ab].txt` and `:(top)x` staged and unstaged by name only, a Latin-1 hunk staged to exactly the file's blob, a NUL past 8000 bytes and forged markers splitting no section, new files with a quote, a backslash, a newline or a tab in their names shown, and a file named `HEAD` counted. On Linux, through a relay that can refuse, go quiet and cut one sender's path, with a flow of its own for each sender: a machine that stops listening is offline, never not answering, and its connection is ended once a fresh dial has been refused too, then reached again with its terminal once it listens; a machine whose daemon restarts (`yori restart`, its port kept) dialed again and got into a second time without once being said to be offline, one that says it restarts and never comes back saying connecting for a handshake's time from the close and then offline, once, and one that stops (SIGTERM) saying offline at once; a "port unreachable" that isn't true, three times over, keeps the connection each time (the fresh dial reaches the same daemon), one dial each and nothing attached again; one told while the network is cut says offline at once, bounds the keys typed (64 KiB), and leaves the connection to its timers when the fresh dial has heard nothing, what was typed arriving once the network is back with no dial since; a fresh dial that reaches another daemon (the first killed and started again, the old connection's path cut) takes the connection's place with no third dial, its terminal attached again; a command line's own connection (`reach::end_if_not_listening`, against a plain listener) ending once a fresh dial is refused too and never on a word alone. |

## Safety

The scenario harness and the daemon's tests keep these besides
testing.md's, "Safety":

- **Each scenario machine is capped too:** with a user manager the
  harness gives every process machine its own slice
  (`yori_scenarios-<run>_<machine>.slice`, 1024 tasks, 2 GiB), runs its
  daemon in a scope there (and `yori restart`'s new daemon), and its
  holders start there; the slice is killed, stopped and its settings
  reverted when the machine stops, or by the watchdog if the harness dies
  (the watchdog test checks the slices are gone). All machines share the
  parent `yori_scenarios.slice`, capped at 4096 tasks and 6 GiB, so
  parallel jobs can't add up past the host; that setting stays until the
  next boot (`systemctl --user revert yori_scenarios.slice` drops it).
  Without a user manager, programs get Yori's `RLIMIT_NPROC` fallback.
- **Tests never touch the real `yori.slice`:** a test that wants cgroups
  sets `YORI_SLICE` (or `Systemd::find`'s environment) to a slice of its
  own, and a daemon with a clean environment (no `XDG_RUNTIME_DIR`), as
  every existing test starts one, finds no user manager and uses the
  fallback.
- **Tests never put files in the real runtime folder:** a daemon puts
  files under `XDG_RUNTIME_DIR`, which a scenario machine's daemon keeps
  (its systemd user manager needs it). So every test daemon's put folder
  is in its scratch home: process machines and the CLI tests set
  `YORI_PUT_BASE` (`yori_daemon::PUT_BASE_VAR`; a production daemon
  honours it too, with the checks every put base gets) to a
  folder there, an in-process daemon (`Launch::InProcess`) never uses the
  runtime folder (its home instead, else `TMPDIR`), and one started in a
  test process with `Launch::Process` is given `places.put`. The scenario
  runner fails a command whose runs made anything under the real
  `/run/user/<uid>/yori-*`.
- **Never the real network**. Machines in a scenario reach
  each other only through the harness's network shim, a userspace UDP
  proxy with no
  root, no traffic control, no firewall rules and no namespaces (the
  root tests alone make network namespaces, their own, joined only to
  each other, and remove them: "Where tests run"): every
  socket it opens is on loopback at a port the OS picks (never below
  10000), it takes datagrams only from loopback and sends them only to
  loopback, and its queues, delays, senders and links are bounded. Every
  machine's `config.toml`, which the harness writes, says `listen =
  ["127.0.0.1"]` (in-process machines read it too, through their `Config`),
  and the run fails if a daemon says it listens on anything else, or is up
  and doesn't say: asked after every start of a daemon and again at the end.
  No end may listen at one of the shim's own sockets, so no datagram loops.
  Shim tests send fixed, small amounts, paced by the link's own counts; none
  floods.
- **Nothing is announced or browsed on a real network**. Every scenario
  daemon is given the run's LAN (`YORI_TEST_LAN`, or its `Config` in
  process): a loopback socket of the harness's that relays announcements
  between the run's machines only, never mDNS. A library `Config` has no LAN
  at all, and `yori daemon` started by a test with no `YORI_TEST_LAN` (the
  CLI and client tests' daemons) has none either ("Settings for tests");
  every test home but the scenario harness's (and the client crate's
  `nearby` and nearby-watch tests and the daemon's watch test, which each
  stand in a LAN of their own) says `[network] lan = false` in its
  `config.toml` too, so none relies on trusting nobody; a daemon only ever
  announces where a LAN could reach it (never on loopback alone). Real mDNS
  is never run in a test here: this host has no unprivileged network
  namespace to run it in. The client crate's `nearby` test stands a loopback
  socket in for the LAN. So the mDNS half of a watch of the machines nearby
  is tested against a stand-in for the responder's browse
  (`Mdns::watch_with` in `yori-net`: no responder is
  started): one looking begun by the first watch, shared, kept as services
  resolve, change and are removed, stopped with the last watch, and ended
  for every watch when the responder goes. The responder itself (mdns-sd on
  a real network) can only be tried by hand on two machines.
- **SSH only to the run's own container**.
  S-036's server, and the harness's ssh tests,
  are Docker containers the harness makes for one run, from its own image
  (`fixtures/sshd`), each on a network of its own that reaches nothing
  outside the host (no masquerading), with `--memory 1g`, `--pids-limit
  512`, `--cpus 2` and no new privileges, never privileged nor on the
  host's network, their ports published on `127.0.0.1` only, and removed
  at the end (by the watchdog if the harness dies). Every `ssh` a test
  runs is the run's wrapper: `ssh -F` with a config, key and known-hosts
  file of the run's, no agent, never `~/.ssh`; host keys are checked, the
  first one answered in the PTY. Nothing a test does runs `sudo`,
  `loginctl enable-linger` or a user unit on the real machine: the
  container has no user manager, and the user-unit test puts stand-ins for
  `systemctl --user` and `loginctl` inside it. Without Docker, these are
  skipped, saying so, unless `YORI_SCENARIO_NEED_DOCKER` is set, which
  makes a missing Docker a failure (set it on the dev server, so S-036
  can't pass by not running). Docker names start with `YORI_SCENARIO_DOCKER_PREFIX`
  (`yori-scenario-` otherwise).

## Waiting in tests

The waits the rules ask for (testing.md, "Rules") use these here: a
condition waited for with a timeout (`until_seen("hello")`,
`until_driver(Some(id))`); polling with the crate's one helper,
`eventually` in the daemon's, `yori`'s and the client crate's test
support, `wait::poll` in the scenario harness; a test-only hook
(`Daemon::last_screens_settled`, `Holder::held_back`) or a log line the
test already reads (`the asker of a restart in place no longer under way
hung up; carrying on`); and, to show that something does *not* happen, a
mark typed through the same terminal (`marks` in `control.rs`).

## Timers in tests

The daemon, its holders, `yori` and the client crate run their timers
short in tests (testing.md, "Timers in tests") by one mechanism:

- **One table**, `yori_proto::timers` (its rows and their two sets of
  values in its `timers` modules): every
  product timer a test could wait out, each with its real value and its
  short one, and beside each short value why it is safe: far above what
  the work it bounds takes on a loaded machine (load around 15 on the
  dev server), so only a test waiting for it to fire sees it fire. The
  code reads every one of them from the table (`timers::get()`); there is
  no other copy. Its unit tests check that the real table is every value
  as it was before the table (so nothing changes for users), that the
  short one keeps every order the real one has (a keepalive well under
  not answering, under the idle timeout), and that no short value is
  longer than its real one.
- **One switch**, `YORI_TEST_TIMERS=short`, for tests only, like
  `YORI_TEST_ANY_PORT`, and never in `config.toml`; `yori daemon` takes it
  only when a test started it ("Settings for tests"). Without it every
  timer is exactly its real value. A process reads it once; a daemon on
  the short timers says so in its log. A test whose daemon, holders or
  client run in its own process calls `timers::use_short()` before
  anything reads a timer (an in-process daemon, `Launch::InProcess`, does
  it itself: only tests and the harness run one), which sets the table
  without touching the environment, so no thread races a variable being
  set. A process on the short timers passes the switch to the `yori`
  processes it starts (its holders; the daemon a client or `yori` starts),
  and `timers::short_env()` gives a test the variable for the processes
  it starts itself.
- **Every harness sets it:** the scenario harness (`World::new`, and every
  daemon, `yori` and app it starts), the client's contract tests
  (`Machine`), `yori`'s tests
  (each command and daemon), the daemon's and the holder's tests, and the
  net crate's pairing and heal tests.
- **A test about a timer reads it from the table**, never a copied
  number: it asserts the timer fires, and what follows, on whichever
  table it runs (`yori_proto::timers::get().not_answering`, say). Where two
  timers must fire in a set order, the short values keep it. A
  `Config` field stays only where one test needs a value of its own:
  `pair_spacing` and `pair_answer_time` (zero and minutes for the pairing
  tests that aren't about them), `pair_hello_wait` and `let_go_wait`
  (lengthened by the tests that must never be late past them),
  `ask_wait` (an ask ending in 600 ms), and the holder's
  `set_kill_grace` (a grace no load could pass for).
- **Where a short value can't hold the test's meaning, the test says so
  and runs on the real one.** The net crate's heal tests place their
  outages by the table, 5 s past not answering: what they prove (output
  lost in an outage arrives within 2 s of the client hearing its machine
  again, not at the transport's backed-off loss probe) needs the loss
  probe backed off, which counts in round trips, not in the table's
  timers; just 2 s past not answering, the output came within 2 s with or
  without the reopening. Five of them, a line or a screen of output
  with nothing left to send, keep the short table but give their link
  the real 5 s keepalive, and cut it 3 s after its last exchange: what
  they prove is that such output needs no keepalive to arrive (without
  the accepting end asking to be acknowledged it came 3.6 s after the
  client heard the daemon again, at its backed-off loss probe), and with
  a keepalive every second one always falls within the test's 2 s.
  Without the asking the output is late about nine runs in ten (of some
  hundred measured), not every run (now and then the client's first
  packets after the heal acknowledge something that needed no
  acknowledgement, and quinn finds the loss by that), so each of the
  five also asserts that the accepting end sent a probe of its own,
  which fails every time without it; the tests of keys typed with only
  the client's way cut assert the same of the client's looks.

| Timer (`yori_proto::timers::Table`) | Real | Short |
|---|---|---|
| `not_answering` | 10 s | 3 s |
| `hearing_every` | 2.5 s | 500 ms |
| `keepalive` (`network.keepalive`'s default) | 5 s | 1 s |
| `idle_timeout` (`network.idle_timeout`'s default) | 30 s | 12 s |
| `handshake_time` (and a dialer's patience) | 10 s | 4 s |
| `pair_message_time` | 10 s | 3 s |
| `pair_answer_time` (the people's time) | 120 s | 20 s |
| `pair_spacing` | 10 s | 2 s |
| `pair_hello_wait` (the invites' router) | 3 s | 1.5 s |
| `stall_wait` | 10 s | 2 s |
| `address_wait` | 10 s | 2 s |
| `turned_away_every` | 10 s | 2 s |
| `served_close_wait` | 2 s | 1 s |
| `hello_wait` (a network connection's hello) | 10 s | 3 s |
| `holder_hello_wait` (a holder's answer to a daemon's hello) | 5 s | 1 s |
| `holder_retry_most` | 5 s | 1 s |
| `holder_stable` | 30 s | 6 s |
| `adopt_hold` | 30 s | 6 s |
| `kill_grace` | 1 s | 250 ms |
| `flush_wait` | 2 s | 1 s |
| `in_place_wait` | 5 s | 1 s |
| `ask_wait` | 120 s | 8 s |
| `not_now_wait` | 10 s | 4 s |
| `looking_period` (`Looking` reports' second) | 1 s | 500 ms |
| `quiet_most` (`Send` and `Keys`) | 30 s | 5 s |
| `retry_bind` | 2 s | 500 ms |
| `let_go_wait` | 500 ms | 500 ms |
| `login_shell_wait` | 5 s | 3 s |
| `answer_wait` (another machine's greeting and snapshot) | 10 s | 4 s |
| `close_reason_wait` (how long a client waits for an ended connection's close to say why, #231) | 1 s | 1 s |
| `redial_most` (the client's and the app's) | 30 s | 3 s |
| `dial_wait` (`yori connect`) | 3 s | 2 s |
| `check_wait` (`yori machines`) | 3 s | 2 s |
| `stop_wait` (`yori stop`: for a daemon holding the lock to take a connection, and for the daemon it signalled to exit and free the lock) | 20 s | 3 s |
| `double_click` (the app) | 400 ms | 200 ms |
| `blink_for` (the app's cursor) | 30 s | 2.5 s |
| `release_check` (between a daemon's checks for a new release) | 5 min | 1 s |
| `worktree_search_age` (how old the daemon's last search of the home may be before an ask for the worktrees starts another, and how old a worktree's size on disk may be before an ask has it measured again) | 5 min | 1 s |
| `ports_look_after` (how long after a terminal's program writes output the daemon looks up its ports, and the least time between two lookups of one terminal) | 250 ms | 250 ms |
| `relay_retry_first` (how long after its relay is lost, or can't be listened at, a listener tries it again the first time; twice as long each time after) | 1 s | 100 ms |
| `relay_retry_most` (the longest a listener waits between two tries of its relay) | 60 s | 800 ms |
| `relay_stable` (a connection to a relay that lasted this long was working: after it is lost the waits start again from the first) | 30 s | 3 s |
| `relay_leave_wait` (the most a machine giving its place at a relay up waits, after `Leaving`, for the relay to hang up before it closes the connection itself) | 2 s | 500 ms |
| `relay_ask_after` (how long a connection to a relay may have sent and heard nothing since before it asks with a `Ping` at once) | 2 s | 500 ms |
| `relay_answer_wait` (the least a `Ping` with nothing heard after it waits before the relay counts as not answering; three probe timeouts of the measured round trip when longer) | 3 s | 1 s |
| `take_over_retry_most` (the longest wait between take-overs of a connection to a relay, or resumes of a session) | 8 s | 400 ms |
| `take_over_least` (the least time left before a relay gives a place up in which a take-over or resume attempt is started) | 2 s | 200 ms |
| `direct_probe_every` (between the rounds of pings of one try at going direct) | 250 ms | 100 ms |
| `direct_keepalive` (between pings of a direct path in use) | 1 s | 500 ms |
| `direct_quiet` (a direct path with no pong back, or the connection's packets unacknowledged, that long is left for the relay; how long a try listens) | 3 s | 2 s |
| `direct_retry` (between tries at going direct while nothing changes) | 5 min | 4 s |
| `direct_try_least` (the least time between the starts of two tries) | 30 s | 1 s |
| `direct_addresses_every` (between looks at a socket's own addresses) | 5 s | 500 ms |
| `network_quiet` (an interface whose network changed keeps one fingerprint this long, with a gateway, before it is settled; an address missing this long has left) | 500 ms | 50 ms |
| `network_settle` (the longest an interface whose network changed stays unsettled, from the first change, and the least gap after it settles; four times it is the longest gap, for a network that never settles) | 2 s | 200 ms |
| `network_look_least` (the least time between two looks at the process's networks) | 250 ms | 50 ms |

A new product timer a test would wait out goes in
the table, with its short value and why it is safe.

## Settings for tests

A test marks every `yori daemon` it starts, and nothing else does:
`YORI_TEST_STARTED` (`yori_proto::test_started::TEST_STARTED_VAR`, set to anything).
Every harness sets it beside the short timers: the scenario harness, the
client's contract tests and `yori`'s tests. Only
a daemon so marked takes the settings for tests: `YORI_TEST_ANY_PORT`,
`YORI_TEST_LAN`, `YORI_TEST_TIMERS=short`, `YORI_TEST_CHAT_BOUNDS`,
`YORI_TEST_ADDRESSES` (the addresses it tells the machines that reach it
through a relay; a daemon a person started tells the addresses it finds,
`yori_net::relay::tell_found_addresses`),
`YORI_TEST_FORWARD_ADDRESS` (`yori_proto::test_started::FORWARD_ADDRESS_VAR`:
the one loopback address its forwards listen at, in place of `127.0.0.1`
and `::1`, so the machines of one host each have their own ports; the
scenario harness gives `127.0.0.2` on Linux, `forwards_listen_at`; an
address that isn't loopback stops the daemon at start), and
`YORI_TEST_HOLDS` (`yori_daemon::HOLDS_VAR`: it holds before it says it
listens, and before it restarts in place, each time until a line comes
on its stdin or it ends, so `yori`'s tests signal a daemon in those
moments).
Each is said in its log as for tests only. A daemon a person started
takes none of them: it says in its log that it ignored each one set, runs
on the real timers, and never passes an ignored timers switch on to its
holders. The marker is separate
from `YORI_TEST_ANY_PORT` because a test that keeps a port of its own
across restarts drops that one but is still a test's daemon. A daemon a
test started also never asks the real releases' host, so the marker set by
accident means no update is offered; its log says so. An in-process daemon's
test sets its `Config` and timers itself.

The one client setting that changes what a client sends is gated the
same way: `YORI_TEST_CHAT_CUT_PASS` (a client's first pass of a chat to
a device it added has its connection cut, in a build with the
`test-hooks` feature) is taken only by a client so marked, which the
scenario harness's every `yori` is; one a person started says on stderr
that it ignored it.
The marker's name is `yori_proto::test_started::TEST_STARTED_VAR`, which
the daemon's `TEST_STARTED_VAR` is, and `YORI_TEST_ANY_PORT`'s is
`ANY_PORT_VAR` beside it, which the daemon's is too.

Otherwise only the daemon (and so its holders) is gated: the `yori`
command line takes `YORI_TEST_TIMERS=short` from any environment
(testing.md, "Settings for tests"). A daemon the command line or the
app starts takes the switch only with the marker.

One setting is gated by the build instead of a marker:
`YORI_TEST_REAL_HOME` (`yori_install_folders::real_home::TEST_REAL_HOME_VAR`)
names the folder an install's check takes as this user's home in the user
database, so the install tests run a real install, and each way of being a
trial install, end to end in a scratch folder. Only a debug build reads it
(`cfg(debug_assertions)`, as `YORI_RELEASE_KEY`); `just install` builds
release, which never does. A value that isn't an absolute folder is
ignored, the user database's home taken, so a mistyped one never leaves
the real home unknown.

## The daemon's interface for tests

The harness's core (`crates/scenario`), the app's end of the scenarios
(`yori-app-scenarios`), the app's smoke checks and the relay's test of
released daemons (`yori-relay-end-to-end`) reach a machine only through
what is listed here, never through `yori-daemon` (`just check` fails if the
core or the app's end depends on it, `scenario-ends-apart`). It is what a
released daemon keeps for tests outside its repository, until a later gate
makes it a contract:

- **The `yori` program:** `yori daemon`; the command line the CLI people
  use; what `--version` says; the build salt, found once
  (`yori-build-salt:`); a local build's servers folder for `yori connect`
  (`~/.local/share/yori/servers/linux-<arch>/yori`, used with a local
  `YORI_BIN`, which `YORI_SERVER_BUILD` fills on the app's end);
  `YORI_RELEASES`, which a release build reads, and which every process
  of a run is given, naming the run's release host; `yori restart`
  onto a build stamped as an older release (S-120's machines), which
  takes over without `--force` because release order decides nothing; and a released `yori connect`'s fetch of its release's server
  build on the laptop when the server has no `curl` or `wget`.
- **The protocol** on `daemon.sock`, through `yori-client` and
  `yori-proto`.
- **Files in a home:** `config.toml`, which tests write; `daemon.lock`
  (its pid), `daemon.log` (copied into reports, and searched for what
  must never be in it), `reachable-at`, `holders/*.sock`,
  `state/history/*.log` and the `builds/` link the smoke checks make;
  `trust.json` and the key file, as `yori_net::trust` and `yori_net::key`
  read them, through `yori-net` by range.
- **Command lines** the harness and the smoke watchdog match: ` daemon`,
  and `holder --home <home> `.
- **For the relay's test of released daemons:** `YORI_HOME`;
  `config.toml`'s `check_for_updates` and `[network]` `listen`, `lan` and
  `relay = "off"`; `daemon.sock` accepting once the daemon is up; `yori
  join <key code> --at <y1: address>`; a key code's form (three words of
  `crates/net/words.txt` and two digits, `word-word-NN-word`); and a `y1:`
  address's (`y1:<key>@<relay>`, the key 52 characters of lower-case
  base32, the relay `host:port#<pin>`).
- **The settings for tests** (testing.md, "Settings for tests"): `YORI_TEST_STARTED`,
  `YORI_TEST_ANY_PORT`, `YORI_TEST_TIMERS`, `YORI_PUT_BASE`, `YORI_SLICE`,
  `YORI_TEST_ADDRESSES`, `YORI_TEST_FORWARD_ADDRESS`, `YORI_TEST_LAN` and the LAN's messages it names
  (`yori_net::nearby`), `YORI_SSH`, `YORI_RELEASES` and `YORI_BIN`.
- **An install's steps:** `yori check-install [--real] -- <install
  folder>`, then `yori restart --check`, then `yori restart`
  (`scripts/install-yori.sh`), which the app's install runs too, in its
  smoke checks and install tests; and `YORI_TEST_REAL_HOME`, which a debug
  `yori` takes in place of the user database's home.

The daemon's end (`crates/daemon-scenarios`) also reads the daemon's own
files through its crates (the lock's holder, `update.json` and its log,
its name for a build); those reads are the daemon's own and
not part of this interface.

## A chat relay that holds little

A test that makes a device fall behind a chat needs the chat relay to let go
of what it held for it, which the real bounds do only past 10,000 items a
chat. The one switch, `YORI_TEST_CHAT_BOUNDS=small`
(`yori_daemon::CHAT_BOUNDS_VAR`), for tests only and never in `config.toml`,
as `YORI_TEST_ANY_PORT`: `yori daemon` reads it once
(`ChatBounds::from_env`) into its config, and takes it only when a test
started it (testing.md, "Settings for tests"), an in-process daemon's test sets
`Config::chat_bounds` itself, and a daemon on it says so in its log. Its
chat relay then holds 16 items a chat (the byte bounds as much smaller: the
machine counts 32 KiB past each chat's first 16, so a dozen long messages
held for one session's away device fill it) and sends a watch 4 items past
what its device took, so a device away while a few dozen messages are said
falls behind, with more held for it than it was sent, as with the real
bounds; and it lets 2 devices wait to be let in at once, so a third is
refused; the 30 days are as they are. Without it every bound is the real
one. The client's contract tests' `Machine::holding_little` passes it to its
daemon (`tests/session_chat/behind.rs`).

## A connection cut as a client passes the chat on

`YORI_TEST_CHAT_CUT_PASS` (set to anything), read only by a client built
with the client crate's `test-hooks` feature (as the scenario harness's
`yori` is; never a shipped one), cuts that client's connection to the
session's machine once, as its first pass of the chat to a device it
added begins, and keeps it cut until the client has said how passing
went (`Passing::Unfinished`): the pass is cut short as a dropped network
cuts it, every time, and goes on once the machine answers again. It
says so on stderr. S-124 runs `yori chat --add` with it.

## Property and fuzz targets (keep these running)

- Frame decoder: arbitrary bytes never panic and never allocate beyond `MAX_FRAME`, and no channel past 256 is read (`crates/proto/tests/frames.rs`, a property test until a `cargo fuzz` target joins the soak).
- Message decode: arbitrary frames decode or error, never panic.
- Control state machine: for any sequence of join, leave, take, release,
  give and input, there is at most one driver, only the driver's input is
  delivered, and Viewers never drive.
- VT parser input: arbitrary bytes never panic, and the screen size never changes unless resized
  (`crates/vt/tests/props.rs`).
- Redraw (D16, `crates/vt/tests/props.rs`): a redraw of any plain text
  matches on a fresh terminal; a redraw of random program output (editing,
  scroll regions, tabs, wide characters, modes) shows the same text and
  cursor, and keeps doing so as the same output follows; so does one of
  soft-wrapping text mixed with every cursor move (CUF, CUB, CHT, CBT, CHA,
  CUP), margins and origin mode, followed by a combining mark and text,
  which land where a pending wrap says. Failures proptest has found are
  kept in `props.proptest-regressions` and run first every time. 256 cases
  each by default; `PROPTEST_CASES` raises it.

## Golden bytes

What a released build encoded, printed or wrote, kept as files that later
builds are held to: `golden/<release>/` in the crate that owns each
message, file or output, one file for each message variant or file kind,
named after it. `yori-proto` keeps the client protocol's messages,
changes, hello and greetings (with each frame's length before it, as on
the wire), the welcome 0.1.1's daemon sends with its own capabilities,
the holder protocol's messages and a framed one, history entries, and the
numbers both ends must agree on (frame sizes, channels, credit);
`yori-net` pairing's and joining's messages, moving's frames, the
direct-path datagrams, `trust.json`, a device key's file, and every fixed
value two machines must agree on (labels and what is derived with them,
protocol names, close codes, the direct-path probe, key codes,
fingerprints, nearby records); `yori-chat` its signed layouts (a key's
binding, a message, a piece of history) and a key package with its
secrets; `yori-client` the chat folder's files and its chat key's file;
`yori-daemon` the state files, screens, the structure file, history
files, the chat relay's files and its key, `update.json` and
`daemon.lock`; `yori` what it prints that another machine's `yori` or the
app reads (`--version`, `holders`, `key --json`, `ls`, `trust add
--json`, `restart --check`'s exit codes and words, `connect --events`)
and `daemon.started`.

`golden/0.1.1/` is **legacy**'s (product.md): what later releases speak
to 0.1.1 and read of its files. They do it with frozen copies of 0.1.1's
types, each crate's `legacy` module: `yori_proto::legacy` (the client
protocol at version 39 with its capabilities and what a client takes them
to mean, the holder protocol at revision 9 (which the daemon still speaks
to holders of 0.1.1 and older) and history format 1's older
entries; public, for the daemon's and the client crate's legacy speakers
and readers and for `yori_net::legacy`), `yori_net::legacy` (pairing's and moving's messages, the
direct-path datagrams and those fixed values; this crate's own) and
`yori_client::legacy` (the chat files at format 1; this crate's own),
and the daemon's `chat_relay::store::legacy` (the chat relay's files at
format 1 and their items; its own).
Nothing in them ever changes, the golden bytes prove it, and they go with
legacy.

`crates/golden` (`yori-golden`, tests only) holds the helpers.
`GoldenFolder` compares a file with what a test made, or writes it when
`YORI_GOLDEN=write` is set (`check_layout` compares only the layout of
bytes a library draws anew each time, as a key package's). `samples`
makes values of a serde type from its shape: every field filled, every
`Option` some, every list two items, numbers near their type's limits and
no two alike, and enough samples that every enum inside, at every place,
takes each of its variants. It reads the shape the type asks for, so a
type that asks to be told what it is given (`deserialize_any`: an
untagged enum, a flattened struct) can't be sampled. A frozen copy and the
release's own type get the same samples. `legacy_holds` and
`release_agrees` are the first two kinds of test below, for what postcard
encodes.

Four kinds of test use them:

- `legacy_*`: a legacy module's samples encode to their golden bytes, and
  those decode to them. These stay as long as legacy does.
- `release_*`: the live code, which was 0.1.1's when the files were
  captured, reads legacy's samples to the same values (compared by
  `Debug`, or JSON where a type has none, so field names and order count,
  not only bytes) and encodes them back alike, and legacy reads the live
  type's own samples alike, the other way; or the live code writes or
  prints through its own code. With `YORI_GOLDEN=write` they write the
  golden files instead of comparing.
- `reads_*_until_legacy_goes`: the live reader of a file 0.1.1 wrote (a
  state file, a history file, the chat relay's files, the chat folder's
  files, the trust store)
  reads its golden file to its sample. These stay as long as a release
  reads 0.1.1's files.
- `as_is_*`: files whose layout never changes (the chat folder's
  eight-byte numbers, ids and key, the signed layouts, `device.key`,
  `chat-relay.key`, `update.json`, `daemon.lock`, `daemon.started`),
  written by the live code and compared, and read back where the live
  code has a reader of its own; these stay.

A change that makes a live type or writer no longer 0.1.1's deletes the
`release_*` tests it breaks, and only those: from then on the golden
bytes alone hold legacy. A `legacy_*`, `reads_*` or `as_is_*` test that
fails says a frozen copy, a reader of 0.1.1's files or a kept file broke,
and the code is what is fixed.

What the golden bytes can't see is two fields of the same type swapped:
the bytes are the same, and only a `Debug` comparison sees it: a
`release_*` test's, or, for a reader of 0.1.1's file that reads it with a
frozen copy and turns that into the live types (the structure file's), the
`Debug` of what 0.1.1's own reader read each golden file as, kept beside
it (`<name>.debug`), which the `reads_*_until_legacy_goes` test holds the
reader to. These were captured by running that reader in this repository,
unchanged since the tag `v0.1.1`, on each golden file before the reader
changed, not by the released crate. A widened integer is
seen: samples sit near their type's limits, and legacy can't read the
live type's samples of the wider one.

A file kind moved to its first file major of the flow keeps that major's
golden files in `golden/<release>/` from the major's first release on
(the structure file's and the chat folder's in `golden/0.1.2/`): a `release_writes_*` test
writes each example through the live writer and compares, and a `reads_*`
test reads each to its example; every later release of the major keeps
the reading one. A text file whose number stays (`trust.json` in
`yori-net`'s, `update.json` in the daemon's) keeps this release's in
`golden/0.1.2/` alike, written with what it keeps of a later release's;
0.1.1's are then only read (`trust.json`'s side file, still 0.1.1's
writer's, is still compared).

What a later release adds to a protocol major keeps its golden bytes in
that release's folder, and the major's first release's files stay as they
were, every later release reading them alike: major 1's messages and
greetings are `golden/0.1.2/client-m1/`, and 0.1.3's additions
`golden/0.1.3/client-m1/` (`FilesNotRead`, and welcomes whose build says
its commit, released and local). The messages test names each message
added after the major's first release with the release that added it, so
its file is looked for there; a 0.1.2 welcome, whose build says no
commit, is still read from 0.1.2's folder, as a build that doesn't say.

To make 0.1.1's again: check out the commit that added them (its code is
the tag `v0.1.1`'s but for the legacy modules and these tests, some in a
live module's own tests where what they check is private there,
`crates/golden`, the daemon's readers of older restart formats pointed at
`yori_proto::legacy`, and a few pieces of output code split into
functions of their own so a test reaches them, saying the same), run
`YORI_GOLDEN=write cargo nextest run --workspace -E
'test(/::(release|as_is)_/)'` there, then the tests without it. The key
package is drawn anew each time it is written.

## Where tests run

In the coordinator's soak (testing.md, "Where tests run"), besides `just
check`: every scenario (`just scenarios`) and the tests too slow for
`just check` (`just slow-tests`: ignored tests, named in the recipe),
three sweeps. So far the slow tests are the put folders' swap
races in `yori-daemon`'s `files` tests (2000 tries each, about 6
minutes on the Mac, where they were 390 s of the 663 s the tests
took), and `yori-net`'s `yielding` tests (about eight minutes): typing
beside the forward connection itself, uploading and then downloading,
direct and through a relay, clean and with 1% loss,
and direct on round trips of 1, 2 and 5 ms, across a link shaped in the
test process (`tests/shaped_link.rs`: 20 Mbit/s, a 60 ms round trip, a
200 ms buffer; loopback only). They judge what a keystroke or its echo
waits in the link's queue the forward sends into, which the link counts
exactly however busy the machine
is, and through a relay what waits on the device's own connection to
the relay too (QUIC's datagrams waiting there, counted by
`RelayPlaces::datagram_room`); the echo's round trip with room for a
busy machine; and a floor under what the forward carries that a
forward crawling fails. The same file's `measure_` tests print the
measurements the forward connection's target was chosen from, a lone
forward's throughput among them, and are run by hand (a busy machine's
scheduling reads to the controller as a queue, so gate M8f's 90% is
judged on a simulated bottleneck in the controller's own unit tests,
in `just check`). And the tests that need root (`just root-tests`, through
passwordless sudo, which the dev server has): so far the Linux check
of a real address that disappears while a connection is direct
(`yori-net`'s `namespace` tests), which makes two network namespaces of
its own joined by a veth pair, runs each machine there as the builder's
own user, captures the wire with tcpdump, and removes them however it
ends; and a relayed dialer behind a router namespace that masquerades it,
whose mappings are flushed with `conntrack` (which the dev server needs
installed) while idle and typing (`namespace/rebinding.rs`); and a
listener on both families whose namespace loses IPv4, taking its
dual-stack relay over over IPv6 (`namespace/dual_stack.rs`, a hosts file
in `/etc/netns/<name>/` removed with the namespace); and the process's
networks by state, a near namespace joined through a bridge to a router,
its link dropped and back ending its epoch (once, or twice when a look
falls between the drop and the return) and the router swapped for another
at the same address ending one without a carrier change
(`namespace/epochs.rs`); and the send rule, a tunnel taking the route to
the far side and, apart, a policy by source sending the first address's
packets by another link, at a dialer and at a listener, every datagram
each side's socket sends recorded (`namespace/send_rule.rs`). It
is ignored by plain test
runs, never skipped where it runs: without passwordless sudo it fails,
saying so. It also runs, once, before merging a change to how
connections find and keep their paths (`yori-net`'s `relay` and
`quic::moving`).

- A `fast` scenario takes under 5 s; the runner flags one that goes
  over (it doesn't fail the run).
  `just scenarios fast` runs only those, a quick look at the whole
  catalog.
- `just scenarios <tag>` runs the runner, `yori-scenario`, with `run
  --tag <tag>` (without a tag, `run --all`), which builds `yori` first. It
  fails if any scenario fails. A scenario that reaches a server (S-036,
  tagged `ssh`) needs Docker; where there is none it says
  `skipped: no Docker`. S-036 runs by `just scenarios ssh`, and its result
  goes in the stage's pull request.

## Commands

```sh
just slow-tests                             # the tests too slow for `just check` (in the soak)
just root-tests                             # the tests that need root, through passwordless sudo (in the soak)
cargo nextest run -E 'package(yori-daemon) & test(/^sharing::/)'   # one file's integration tests (its tests/sharing.rs)
just scenarios fast                         # scenarios tagged fast (all of them: `just scenarios`)
just scenarios ssh                          # the scenarios that reach an sshd container: S-036 (needs Docker)
just server-builds                          # the static Linux builds `yori connect` installs on servers
just scenario run S-004                     # one scenario; `just scenario list` shows them
just scenario run S-004 --repeat 20 --json  # stress one, one JSON line per run
```

`just scenarios [tag]` runs the runner with `run --tag <tag>` (or `run
--all`), and `just scenario <args>` with any arguments, each built as
below ("One build"). The runner builds `yori` before it runs anything and
uses exactly the binary cargo built, so scenarios test the current code
however you start them (unless `$YORI_BIN` names another), and each run
gets its own scratch root `/tmp/yori-<random>`, deleted afterwards, and
its own folder in `target/scenarios/<id>/` (a failure's report, or a
pass's `story.md` and summary).
Commands, output, the JSON format and exit codes are in the scenario
harness's own doc.

The variables cargo set for its own package, which a test or the runner
starting `cargo build` leaves out (testing.md, "Running"), are listed
once, `paths::set_by_cargo_for_its_package` in the harness; the client's
contract tests build `yori` through the harness's `runner::build_yori`.

## One build

What the daemon's commands and crates ask for (testing.md, "One build"):

- **The whole workspace, never `-p`:** `-p yori` builds the daemon without the
  harness's `harness` feature, `-p yori-daemon` without it either, and
  `-p yori-daemon-scenarios` without what the other crates turn
  on, so each built every crate it reached a second time. The runner,
  the client's contract tests and the harness build `yori` with
  `cargo build --workspace --bin yori`; `just scenarios` and `just
  scenario` build the runner with `--bin yori-scenario`, with `yori` in
  the same command, and run that binary with a copy of `yori`; `just
  slow-tests`, `just root-tests` and `just quick` filter `cargo nextest
  run` (`-E 'package(yori-daemon) & …'`).
- **The test build's features in the plain build:**
  yori-client's, yori-net's and yori-daemon's `test-hooks` (the places a test stops
  the daemon at, `Daemon::pause_*`),
  tokio's `test-util` and proptest's `num-traits/std` split every crate
  on them in two. The daemon's end, `yori-daemon-scenarios`
  (never shipped), asks for them in its own `[dependencies]`, so the
  workspace's plain build matches its test build crate for crate; the
  daemon's end's test `one_build::the_workspace_builds_its_crates_with_the_test_builds_features`
  fails, naming the crate, when a dev-dependency adds another. The
  harness's core, `yori-scenario`, is published and carries none of them:
  they are the workspace's, not the harness's. The shipped `yori` is built
  alone (`-p yori`) and never has them, nor the harness.
- **One `yori` for a whole run:** `scripts/with-test-yori.sh` builds
  `yori` once and gives the tests a copy, as `YORI_BIN`, and as
  `YORI_RELAY_BIN` the relay program it names already, else the latest
  release's (or the one `YORI_RELAY_RELEASE` names), fetched and checked
  by the scenario runner; a test that starts a relay through
  `yori-test-relay` fails, saying so, without `YORI_RELAY_BIN`.
- **One profile for the harness's proc macro.** Cargo builds
  `yori-scenario-macros` for the harness without debug info and, as a
  crate of the plain build, with line tables; the root Cargo.toml gives
  it none in both.
- **One static Linux build.** The harness's ssh tests, the runner and
  `yori connect` in a scenario use one static `yori` (`cargo build
  --release -p yori --target <arch>-unknown-linux-musl`, the C compiler
  variable set as `yori_daemon_scenarios::build_server_yori` sets it), used only when it
  says the version of the `yori` the run uses. `just check` makes it
  before the tests (where Docker answers and
  the musl target is installed), so no test compiles it while holding
  its slots, with every other test of its binary waiting on cargo's lock.

Measured
on 2026-11-13, each straight after a full `just check` (12 CPUs,
sccache): `just scenarios` took 153 s before (about 97 s of it compiling:
`cargo build`, `cargo run`'s runner, the runner's `yori` and app) and
46 s now, `just slow-tests` 30 s
and 5 s, none of them compiling anything now; and `just check` no longer
builds a second debug `yori` (24 s). After a one-line edit to the daemon,
`just scenarios` compiled the daemon, `yori`, the runner and the static
build again, and nothing else.

## One test binary for each crate

Measured on 2026-11-13 (testing.md, "One test binary for each crate"),
after a touch of the
daemon crate's `lib.rs` the test build took 51 s of CPU against
107 s (13 s against 24 s or more on the clock). What it costs: after an
edit to one test file its crate's whole test binary is compiled again,
about 3 s for the daemon's against 1 s.

## Sharing the machine

- **Heavy tests** (testing.md, "Sharing the machine"): the harness's
  watchdog and ssh tests (a Docker container) and the network scenarios'
  tests (`net.rs`) take two slots each. They are picked by the start of
  their names (`test(/^(watchdog|ssh)::/)` and `test(/^(net)::/)` in
  `yori-daemon-scenarios`' `integration` binary, `test(/^(watchdog)::/)`
  and `test(/^(net)::/)` in `yori-scenario`'s); each harness crate's test
  `the_heavy_tests_filters_name_files_that_exist` fails when a file
  named there for its package is gone. With fewer threads than that, such a
  test runs alone. The app, watchdog and ssh tests took four until
  2026-11-13, so under 4 threads each ran alone (about 234 s of a
  `just check`); two was measured then under `NEXTEST_TEST_THREADS=4`:
  the tests took 218 s with two against 251 s with four on a quiet
  machine, and 228 s with two beside a release build at `-j 4` in a
  scope of its own, every test passing and every start-up wait holding.

Start-up waits wait for the daemon listening, Docker finishing, sshd's
log saying it listens and the relay program saying where it listens, and
allow 60 s for a daemon, sshd or the relay program (to
start or to exit once stopped), and 90 s for one Docker command. A process that ends before it is ready fails at
once with what it said. The scenario harness has two timeouts:
`CHECK_TIMEOUT`, 10 s, for what a person sees, and
`PROCESS_TIMEOUT`, 60 s, for anything that starts or stops a process (a
`yori` command, a window's `yori`, a terminal started, an app quitting,
a daemon's or a holder's exit). A promise of time across devices ("within a second")
is checked with five times its headroom (`promised`, never past a
check's 10 s), what is promised named beside it, never at the promise itself:
on a loaded machine the clock also counts the harness looking. The harness's own ssh tests give a run
180 s rather than a scenario's 60 s (which still holds for
every catalog scenario), so a slow start alone can't fail them. Product
timeouts are never raised for a busy machine.

On a Mac (testing.md, "Sharing the machine"), the client crate's
login-shell test runs the program it has just written once first, so
its scan isn't timed, and `yori-net`'s `dialing` tests wait on no two
things together without a bound.
