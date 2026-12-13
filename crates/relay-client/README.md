# yori-relay-client

A machine's end of the relay protocol (`yori-relay-protocol`).

It connects to a relay:
- It looks the relay's name up once and tries an address of each kind at
  once, over QUIC and then over TCP by the protocol's HTTPS request,
  straight there: never through a web proxy.
- It falls back to TCP after anything QUIC was told that the path could
  have said, a refusal or a certificate past its dates, since only TLS
  that checked carries the relay's own word.

It speaks the relay protocol in the protocol major it settles with the
relay before the first frame, the relay's list deciding:
- It offers both majors, newest first: over QUIC the application
  protocol names `yori-relay/1`, `yori-relay` and `yori-majors`; over TCP
  `Upgrade: yori-relay/1, yori-relay`.
- A relay that speaks major 1 (`yori-relay` 0.2.0 and later) settles
  it. The deployed relay, which speaks only legacy (`yori-relay`, the
  protocol of 0.1.0), settles legacy, and this crate speaks it byte for
  byte as 0.1.0 does, through the protocol crate's frozen legacy
  speaker.
- A relay that speaks neither says which majors it does, and the
  connection fails saying which side to update.

Once connected, it proves a key, listens for dials to it or dials other
keys, passes packets, and takes a connection over from a new network, in
whichever major the new connection settles. Checking the relay's
certificate, opening the link and the proof itself are the contract's
handshake (`yori_relay_protocol::handshake`). This crate decides when to
give up on each step and what each failure means. From a newer relay of
its major it takes what it can read: a frame of a kind it doesn't know is
passed over, a refusal for a reason it doesn't know is said as that and
the connection goes on as the refusal's kind says, and the capabilities a
relay lists are read within their bounds (16 names of 32 bytes). It asks
a relay for nothing the relay doesn't list.

When a relay isn't reached, it says why as a case
(`yori_net::relay::ConnectFailed`, so `crates/net` and the daemon carry
it as a value), in words true of that case:
- nothing gets out;
- the relay is busy;
- this address comes too fast, has as many connections as it may, or
  holds its share of a relay nearly full;
- its certificate expired, or the clock is wrong;
- something on the network reads encrypted traffic;
- it and this machine speak no protocol major in common;
- it refused the proof for a reason this release doesn't know;
- and the rest.

The daemon and the client crate reach a relay with it, and both dial a
machine as this crate's `Dialed` says: at its addresses, and through
its home relay while the home has the relay on for it. It doesn't put
Yori's QUIC over a relay or choose between a relay and a direct path:
that is `crates/net`'s, which asks for a relay through a trait of its own
(`yori_net::relay::Relay`). This crate's `RelayAt` is one: given an
endpoint, its QUIC goes out on that endpoint's UDP socket, so a machine
reaches its relay from the socket its direct traffic uses.

The relay itself is the `yori-relay` program. This crate's
integration tests reach it in-process.

## Tests

The unit tests here cover:
- connecting, proving and every refusal, in both majors, with reasons
  and capabilities a newer relay may send;
- legacy's bytes, held to what 0.1.0's own code encodes
  (`golden/0.1.1/legacy`), in one conversation from the challenge to
  leaving;
- trying several addresses at once (an answer one got is kept while
  another is silent);
- what QUIC's failures are;
- dials and answering;
- taking a connection over, from either major to either.

The integration tests (`tests/`) run this crate against a real relay,
the relay program, started for the test by `yori-test-relay` (the one
`YORI_RELAY_BIN` names), with stand-ins for the networks between them:
- settling a major over QUIC and over TCP with a relay end built from
  the protocol crate's pieces: major 1 with one that speaks it, legacy
  with one that speaks only legacy, and a relay that speaks neither;
  and major 1 with the relay program itself, from its release 0.2.0
  on (skipped, saying so, with an older one);
- falling back to TCP where UDP gets no answer, and staying on UDP when
  a first packet is lost;
- trying an address of each kind at once;
- each reason a relay isn't reached (`Why`), as the relay or the path
  gives it;
- dialing a relay that is gone, and a dial given up after it opened;
- taking a connection over, and one whose place the relay gave up.

What the relay itself does, the relay's own tests cover.

```sh
cargo nextest run -E 'package(yori-relay-client)'
```
