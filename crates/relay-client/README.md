# yori-relay-client

A machine's end of the relay protocol (`yori-relay-protocol`).

It connects to a relay:
- It looks the relay's name up once and tries an address of each kind at
  once, over QUIC and then over TCP by the protocol's HTTPS request,
  straight there: never through a web proxy.
- It falls back to TCP after anything QUIC was told that the path could
  have said, a refusal or a certificate past its dates, since only TLS
  that checked carries the relay's own word.

Once connected, it proves a key, listens for dials to it or dials other
keys, passes packets, and takes a connection over from a new network.
Checking the relay's certificate, opening the link and the proof itself
are the contract's handshake (`yori_relay_protocol::handshake`). This crate
decides when to give up on each step and what each failure means. It
proves to a relay whatever version its challenge names, and passes over
a frame of a kind it doesn't know, from a newer relay, and goes on.

When a relay isn't reached, it says why as a case
(`yori_net::relay::ConnectFailed`, so `crates/net` and the daemon carry
it as a value), in words true of that case:
- nothing gets out;
- the relay is busy;
- this address comes too fast, has as many connections as it may, or
  holds its share of a relay nearly full;
- its certificate expired, or the clock is wrong;
- something on the network reads encrypted traffic;
- and the rest.

The daemon and the client crate reach a relay with it. It doesn't put
Yori's QUIC over a relay or choose between a relay and a direct path:
that is `crates/net`'s, which asks for a relay through a trait of its own
(`yori_net::relay::Relay`). This crate's `RelayAt` is one: given an
endpoint, its QUIC goes out on that endpoint's UDP socket, so a machine
reaches its relay from the socket its direct traffic uses.

The relay itself is the `yori-relay` program. This crate's
integration tests reach it in-process.

## Tests

The unit tests here cover:
- connecting, proving and every refusal;
- trying several addresses at once (an answer one got is kept while
  another is silent);
- what QUIC's failures are;
- dials and answering;
- taking a connection over.

The integration tests (`tests/`) run this crate against a real relay,
the relay program, started for the test by `yori-test-relay` (the one
`YORI_RELAY_BIN` names), with stand-ins for the networks between them:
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
