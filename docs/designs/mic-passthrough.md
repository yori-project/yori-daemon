# Design T10i.1–T10i.3: Microphone pass-through (daemon, protocol, transport, helper and client)

Gate: [M10i](../gates/M10i.md) · Status: **Reviewed** (2026-12-27)

## Promises

1. **Per-terminal authority (D4, D18, D26):** Only an Owner of the machine
   or an Editor in the terminal's session may start microphone pass-through,
   and only while driving that terminal (or claiming driving if nobody
   drives it). Viewers, non-driving Editors, and in-terminal callers using
   `YORI_TERMINAL_TOKEN` are always refused. An Owner never silently steals
   driving from another driver.
2. **Zero-bleed cutoff:** Whenever control leaves the person passing the
   microphone, their role is downgraded or removed, the originating
   terminal channel closes, the terminal exits, or the connection drops,
   the daemon revokes the stream immediately, `yori mic` flushes all
   buffered audio before the next output block, late datagrams are
   rejected by `(stream_id, control_generation)`, and the client receives
   `MicStopped { reason }`.
3. **Host audio preservation & restart survival:** On Linux, `yori mic`
   runs as an isolated process from the same `yori` binary (separate from
   `yori holder`). Capture source order is: (1) live passed microphone,
   (2) host PulseAudio/PipeWire default capture source if available
   (checked per connection), (3) digital silence. Playback bridges to the
   host server. Active PulseAudio streams survive `yori restart` handovers
   without dropping.
4. **Per-terminal peer verification:** Every connection to
   `$YORI_HOME/mic/<terminal-id>.sock` is checked via `SO_PEERCRED` and
   `YORI_TERMINAL_TOKEN` (via `/proc/<pid>/environ` or terminal cgroup);
   processes from other terminals are rejected.
5. **Typing isolation & privacy:** Audio travels over a dedicated
   `yori-mic/1` QUIC connection using unreliable QUIC datagrams (≤ 1200 B,
   64 KiB buffer, separate per-key pool of 2, 5 s token deadline) with
   20 ms constant-bitrate 24 kbit/s Opus (no DTX) and band-limited
   resampling. TCP-fallback relays drop audio datagrams older than 100 ms.
   Audio bytes are never written to disk, logs, snapshots, or redraws.
6. **Honest capability & terminal facts (D27):** `TerminalInfo::mic_ready`
   reports whether each terminal was spawned with mic env vars;
   `MicStatus` / `MicRecording` reports uncorked capture streams,
   `alsa_pulse_plugin`, and `shared_machine_editors`; session history
   records coalesced metadata only, gated behind capability `"mic"`.

## State

### `yori-daemon` (in memory, authority)
- `MicSupervisor`: owns the `yori mic` helper process handle and its
  private control Unix socket (`$YORI_HOME/mic/control.sock`, `0600`),
  adopting a running `yori mic` helper across `yori restart` handovers via
  `$YORI_HOME/mic/helper.pid` + control socket reconnect.
- Per-terminal `MicTerminalState` (inside `Terminal::state`):
  - `mic_ready: bool` (persisted in `sessions.state` so restarts remember
    which terminals have mic env vars; defaults to `false` for old state).
  - `control_generation: u64` (incremented on every change of `driver` or
    role downgrade).
  - `active_mic: Option<ActiveMic>`: `{ conn_id, channel, person,
    stream_id, token: [u8; 32], control_generation, started_at }`.
  - `mic_recording: bool`: reported by `yori mic` whenever ≥ 1 uncorked
    record stream is open on that terminal's socket.
- `MicTokens` map (`stream_id -> AuthorizedStream`, bounded to active
  terminals): used by `yori-mic/1` accepting tasks to validate the
  incoming stream token and forward decoded-destination datagrams to
  `yori mic`.
- `HistoryCoalescer`: per `(session_id, terminal_id, person)` last-written
  timestamp so rapid toggles/focus switches emit at most one start/stop
  pair per 30 s window.

### `yori mic` helper process (isolated, Linux)
- Launched as `yori mic --home <YORI_HOME>` from `builds/<build>/yori`
  (same private build-copy model as `yori holder`).
- Listens on `$YORI_HOME/mic/control.sock` (`0600`, daemon-only) and on
  one per-terminal socket `$YORI_HOME/mic/<terminal-id>.sock` (`0600`) for
  each registered `mic_ready` terminal, plus writes
  `$YORI_HOME/mic/<terminal-id>.asoundrc` (`0600`).
- Per terminal:
  - `expected_token_hash`: token hash from daemon to verify connecting
    PIDs via `SO_PEERCRED` + `/proc/<pid>/environ`.
  - `active_stream`: `{ stream_id, opus_decoder, resampler, jitter_buf
    (≤ 100 ms = 5 frames), last_seq }`.
  - Bounded local clients (≤ 8) and record streams (≤ 4) per terminal;
    max PulseAudio packet size 1 MiB.
- On daemon handover, `yori mic` keeps all open terminal PulseAudio client
  connections alive (playing host fallback or silence during the brief
  reconnect) until the new daemon reconnects to `control.sock` and syncs
  its live terminal list (stale terminals removed after sync).

### `yori-net`
- `Alpn::Mic(Major::One)` for `b"yori-mic/1"`.
- `Pool::Mic(PublicKey)` in `quic/slot.rs`: `MIC_PER_KEY = 2`,
  `MIC_CONNECTIONS = 32`, counted apart from `Pool::Key`.
- `quic::transport`: enables datagrams with 64 KiB receive/send buffers
  (`DATAGRAMS = 65536`); non-mic ALPNs ignore incoming datagrams.
- `quic::through`: `DATAGRAMS = 65536` for relayed connections.
- `relay::place`: tags mic datagrams with a send timestamp and drops any
  queued mic packet older than 100 ms when the TCP fallback stream backs
  up.

### `yori-client`
- Holds optional warm `yori-mic/1` QUIC transport handle per remote
  machine (`MicLink`) while streaming is active; sends Opus CBR frames as
  datagrams prefixed with `[u64 stream_id LE][u32 seq LE][opus payload]`
  (12-byte header + ≤ 1200 B total payload).
- Exposes `Client::mic_start`, `Client::mic_stop`, `Client::mic_send`,
  and events `MicStopped`, `MicRecording`, `Present::mic`,
  `Terminal::mic_ready`, `MachineMicInfo { alsa_pulse_plugin,
  shared_machine_editors }`.

## Messages

Capability: `"mic"` (`protocol = "client"`, `crates/proto/capabilities.toml`).
New schema file: `crates/proto/proto/yori/client/m1/mic.proto`, envelope
block **510–559**:

### `ToDaemon` (on terminal's channel unless noted)
- `510 MicStart { codec: MicCodec, sample_rate: u32, channels: u32 }`
  - Client asks to pass mic into the channel's terminal. Answered
    `MicStarted` or `Refusal`.
- `511 MicStop {}`
  - Client stops passing mic on this channel. Answered `Done`.
- `512 MicAudio { stream_id: u64, seq: u32, payload: bytes }`
  - Used only over local Unix socket / in-process transport (remote QUIC
    clients send on `yori-mic/1` datagrams with the same fields). Max
    payload 1188 bytes.

### `FromDaemon`
- `510 MicStarted { stream_id: u64, token: bytes, control_generation: u64, alsa_pulse_plugin: bool, shared_machine_editors: bool }`
  - Daemon authorizes the stream and returns the 32-byte `yori-mic/1`
    attach token plus host facts (checked live, not cached at startup).
- `511 MicStopped { reason: MicStopReason }`
  - Sent on the terminal's channel when the daemon revokes the stream
    (`ControlMoved`, `RoleChanged`, `TakenOver`, `TerminalEnded`,
    `HelperUnavailable`, `StreamLost`).
- `512 MicRecording { recording: bool }`
  - Sent on the terminal's channel to `"mic"`-capable attached peers when
    uncorked capture stream count transitions between 0 and ≥ 1.

### Additions to existing messages (behind `"mic"`)
- `Present`: `bool mic = 11` (in `control.proto`).
- `TerminalInfo`: `bool mic_ready = 19` (in `terminals.proto`).
- `Happened` (`history.proto`): `MicUsed mic_used = 19` (`who`, `terminal`,
  `started`, `ended`, `stop_reason` — coalesced metadata, gated on `"mic"`).

### `yori-mic/1` wire protocol (dedicated QUIC connection)
1. Client opens one bidirectional auth stream and sends
   `MicAttach { stream_id: u64, token: [u8; 32] }` (within 5 s deadline).
2. Daemon verifies `(peer_key, stream_id, token)` against `MicTokens` and
   replies `Ok` (or closes with `REFUSED`).
3. Client sends QUIC datagrams: `[u64 stream_id LE][u32 seq LE][opus]`.
   Multiple sequential streams on the same warm `yori-mic/1` connection
   simply send a new `MicAttach` on the auth stream (switching active
   `stream_id` atomically with zero new QUIC handshake).

## Transitions

1. **Terminal spawn (Linux):** `start_terminal/program.rs` checks if
   `yori mic` is available; registers `(terminal_id, token_hash)` with
   `yori mic`, which binds `mic/<id>.sock` and writes `mic/<id>.asoundrc`;
   adds `PULSE_SERVER=unix:<sock>`, `ALSA_CONFIG_PATH=<conf>`, and
   `YORI_MIC_HOST_PULSE=<original host pulse if any>` to spawn env; sets
   `mic_ready = true` in `sessions.state` (atomic write) before spawn.
2. **`MicStart`:** Daemon validates: terminal exists & is running,
   `mic_ready == true`, caller's grant allows driving (Owner or Editor),
   caller is on an attached terminal channel (not an in-terminal caller),
   and either caller drives or nobody drives (if nobody drives, claims
   driving first under `Terminal::state` lock, bumping `control_generation`).
   If another window of the same person already holds `active_mic`, revoke
   it with `MicStopped(TakenOver)` and tell `yori mic` to flush. Allocate
   random `stream_id` and 32-byte `token`, register with `yori mic`, update
   `Presence` (`mic = true`), emit coalesced history entry, and reply
   `MicStarted`.
3. **Audio frame arrival:** `yori-mic/1` task verifies `stream_id` is
   currently active (and matches `control_generation`), forwards the
   Opus frame to `yori mic` over the local data pipe; `yori mic` decodes
   via `unsafe-libopus` (using PLC on sequence gap ≤ 3 frames, else
   silence), resamples via band-limited resampler to each open PulseAudio
   record stream's sample spec, and delivers paced PCM blocks.
4. **Cutoff (`MicStop`, control move, role downgrade, channel close,
   terminal exit, disconnect):** Under `Terminal::state` lock, clear
   `active_mic`, remove `stream_id` from `MicTokens`, notify `yori mic`
   to flush its jitter buffer immediately (falling back to host source or
   silence), send `MicStopped` to the old channel (if still open),
   broadcast updated `Presence` (`mic = false`), and record coalesced
   history end.
5. **`yori restart` handover:** Old daemon leaves `yori mic` running,
   closes its control socket, hands over; new daemon reconnects to
   `$YORI_HOME/mic/control.sock` and syncs active `mic_ready` terminals.

## How it fails

- **Helper crash (`yori mic` dies):** Terminals and daemon keep running
  unaffected. Daemon detects control-socket EOF, sends
  `MicStopped(HelperUnavailable)` to active streams, respawns `yori mic`,
  and re-registers live `mic_ready` terminals.
- **Hostile peer sends malformed Opus or floods datagrams:** `yori-mic/1`
  enforces max datagram size (1200 B) and token check; `yori mic` drops
  oversized/malformed packets, caps jitter buffer at 100 ms, and even a
  decoder panic/abort is contained to `yori mic` without harming the
  daemon or PTYs.
- **Hostile peer opens unauthenticated `yori-mic/1` connections:** Bounded
  by `MIC_PER_KEY = 2` and `MIC_CONNECTIONS = 32` plus 5 s auth deadline.
- **Same-user process in another terminal connects to `mic/<id>.sock`:**
  `SO_PEERCRED` + `YORI_TERMINAL_TOKEN` check rejects it; same-user OS
  `/proc`/`ptrace` boundary documented in `sharing-and-security.md`.
- **Network drop / packet loss:** Lost datagrams up to 3 frames use Opus
  PLC, longer gaps output silence; `yori-mic/1` close triggers
  `MicStopped(StreamLost)` while the session connection stays up.
- **Older daemon or older client:** Strict `"mic"` capability gating
  prevents sending unknown messages or `Happened` variants.
- **Nested daemon started inside a Yori terminal:** `NEVER_PASSED_ON` /
  `YORI_MIC_SELF` guard prevents a nested daemon from taking Yori's own
  `PULSE_SERVER` as its host audio server.

## Questions for the owner

None — all questions are locked in [M10i](../gates/M10i.md).

## Review

Reviewed against [M10i](../gates/M10i.md) and the independent Claude Opus
gate review (2026-12-27): all 8 blockers (host fallback, `SO_PEERCRED`,
QUIC datagrams + TCP drop-stale, Opus CBR + band-limited resampling,
isolated `yori mic` process, per-terminal `mic_ready`, ALSA precedence,
and protocol compatibility) are directly satisfied by this design.
