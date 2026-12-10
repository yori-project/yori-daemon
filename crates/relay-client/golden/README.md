# Golden bytes

The relay protocol's legacy frames, exactly as release 0.1.0 encodes
them: what a machine in legacy must say to a relay, and what it must
read from one. `src/tests/legacy_bytes.rs` drives one connection in
legacy through them, from the challenge to leaving, with a take-over:
the relay's side says the frames in `from_relay/`, and what the machine
says must be, byte for byte, the frames in `to_relay/`.

They sit under `0.1.1/legacy/` because 0.1.1 is the release whose
machines spoke legacy to the relay deployed then, 0.1.0.

Each file is one frame as it is on the stream: its length, four bytes
big-endian, then the frame. They were made once, frame by frame, with
`yori-relay-protocol` 0.1.0's own types and encoding, from fixed values
(the device key, the nonce, the bytes the TLS session exports, the
secrets the relay gives, the addresses and the packets), so each frame
has one encoding. Legacy is frozen: they are never made again. The test
only reads them, so `YORI_GOLDEN=write`, which writes the golden files
of tests that check against them, leaves these alone, and a change to
legacy's encoding here is a test failing, never a file rewritten.
