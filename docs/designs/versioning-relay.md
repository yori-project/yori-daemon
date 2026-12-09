# Design T9d.1, the relay: its protocol in the same flow

Part of [versioning.md](versioning.md). Built in the relay's repository
(the relay and its protocol crate, `yori-relay-protocol`, published) and
here (the relay client, which takes that crate from crates.io).

## Today

- **Over QUIC** the one application protocol name is `yori-relay`, on both
  sides. **Over TLS on TCP** it is HTTP's, `http/1.1`: the client asks `GET
  /yori-relay` with `Upgrade: yori-relay`, and the relay answers `101` with
  `Upgrade: yori-relay`. The relay ends TLS on both.
- Frames are postcard after a big-endian `u32` length, at most 1264 bytes:
  9 kinds to the relay, 13 from it, a kind being its variant's index, new
  kinds only appended. Relayed packets go in datagrams of a fixed layout
  (a four-byte dial id, then the packet) where they can.
- A relay refuses anything but `Prove` before the proof, and answers a kind
  it doesn't know `NotUnderstood` after it; a client skips a kind it
  doesn't know and ends the connection on `NotUnderstood`.
- `Prove` and `Challenge` carry `version: 2`, which nothing reads.
- What is signed is hand-made bytes: the key proof (`yori relay key proof
  2`), the take-over (`yori relay take over 1`) and a place's name (`yori
  relay place 1`); those numbers separate signatures' domains, they are
  not versions.
- Machine-to-machine connections pass through as opaque packets: the
  relay never sees their names, and the direct-path messages inside them
  belong to the client protocol's connection, in its major.

The deployed relay runs `yori-relay` 0.1.0, and 0.1.1's machines its
protocol crate 0.1.0: that protocol is the relay's legacy.

## Under the flow

- **QUIC names:** `yori-relay/1`, then `yori-relay`, then `yori-majors`, in
  the relay's list in that order; a client offers the same. The deployed
  relay lists only `yori-relay`, so a new client settles on legacy with it,
  and a 0.1.1 client settles on legacy with a new relay. A client reads
  which name was settled (today it doesn't look) and speaks that.
- **TCP:** the name can't carry the major, since it must stay `http/1.1`.
  The client asks `Upgrade: yori-relay/1, yori-relay`, and the relay
  answers `101` naming the one it chose. The deployed relay takes a whole
  item equal to `yori-relay` and answers `Upgrade: yori-relay`, so the
  client reads the answer's header to know. A new relay asked only for
  majors it doesn't speak answers `426` with `Upgrade:` listing those it
  does, so the client can say which side to update.
- **Frames of major 1:** `ToRelay { oneof … }` and `FromRelay { oneof … }`,
  inside the stream's frame `RelayFrame { oneof { control, packet { dial,
  bytes } } }`, within the same 1264-byte limit. Datagrams keep their fixed
  layout: their size is the packet budget, and a dial id and the packet
  are all they will ever carry.
- **Unknown:** a `oneof` arriving unset is a kind not known, handled as
  today: refused before the proof, answered `NotUnderstood { field }` after
  it, skipped by a client. A client sends only what the relay's
  capabilities list, so `NotUnderstood` still ends the connection: it means
  a mistake.
- **Capabilities:** `Challenge` carries the relay's, `Prove` the client's,
  at most 16 names of at most 32 bytes each, so either fits a frame.
  `version` goes from major 1; legacy keeps saying 2.
- **Signed bytes and their labels stay as they are** (promise 10).
- **Files:** `relay.key` (PEM) as is; the limits file is the operator's,
  read with unknown keys refused, as today: an older relay given a newer
  key keeps its previous limits and says why.

## Order, and the transition

1. `yori-relay-protocol`'s next version speaks major 1 and legacy, both
   ends (its API changes, so its minor moves); the relay's repository runs
   the same generator and schema check (owner question 2) and keeps its
   golden bytes, including 0.1.0's.
2. The relay is released and deployed. Until then, every new machine
   speaks legacy to it; after, every 0.1.1 machine still does.
3. The relay client here moves to that crate, reads the settled name or the
   `101`'s header, and speaks that major.

Any order of updates works, since every relay and client of the flow
speaks legacy; only the crate's publication has to come first.

## Tests

S-140 runs 0.1.1 and 0.1.2 machines through the deployed relay's release
and the new one, over QUIC and over TCP, with the released harness
(`crates/daemon-scenarios`, `released`). The relay's tests cover a client
offering only a major it doesn't speak (`426`, and `yori-majors` over
QUIC), and the test relay that misbehaves on purpose in the scenarios
offers the new names.
