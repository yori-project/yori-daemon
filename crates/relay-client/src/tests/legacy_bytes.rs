//! A connection in legacy says and reads exactly what release 0.1.0's
//! machines and relays do: one conversation, from the challenge to
//! leaving, with a take-over, every frame of it held to the bytes 0.1.0's
//! own code encodes (`golden/0.1.1/legacy`, 0.1.1 being the release whose
//! machines spoke it). What the relay says is those files' bytes; what the
//! machine says must be theirs. Every value is fixed (the key, the nonce,
//! what the session exports, the secrets the relay gives), so each frame
//! has one encoding.

use super::*;
use std::path::Path;
use yori_golden::GoldenFolder;

/// A device key made from 32 bytes of 5, as `device.key` holds it.
const KEY: &str = "-----BEGIN PRIVATE KEY-----
MFECAQEwBQYDK2VwBCIEIAUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUF
gSEAbnoc3Smwt4/ROvTFWY/v9O8qlxZuPKby5Pv8zYBQW/E=
-----END PRIVATE KEY-----
";

#[tokio::test]
async fn a_connection_in_legacy_says_and_reads_exactly_the_bytes_of_0_1_0() {
    let golden = Legacy(GoldenFolder::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("golden/0.1.1/legacy")));
    let key = fixed_key();
    let (first, mut relay) = opened_in(Major::Legacy);
    let known = KnownAs::Name(HOST.to_string());
    let (proved, ()) = tokio::join!(proven(first, &key, None, &known), async {
        golden.relay_says(&mut relay, "Challenge").await;
        golden.machine_said(&mut relay, "Prove").await;
        golden.relay_says(&mut relay, "Proved").await;
    });
    let (incoming, now) = proved.unwrap_or_else(|failed| panic!("not proved: {:?}", failed.why));
    let (connection, mut events) = start(incoming, now, again(&key));
    let to = key.public();

    let (listened, ()) = tokio::join!(connection.listen(), async {
        golden.machine_said(&mut relay, "Listen").await;
        golden.relay_says(&mut relay, "Listening").await;
    });
    listened.unwrap();
    let (dialed, ()) = tokio::join!(connection.dial(to), async {
        golden.machine_said(&mut relay, "Dial").await;
        golden.relay_says(&mut relay, "Dialed").await;
    });
    assert_eq!(dialed, Ok(DialId(4)));
    assert!(connection.send_on_stream(DialId(4), b"on the stream"));
    golden.machine_said(&mut relay, "Packet").await;
    // A dial given up before its answer is taken back.
    assert!(tokio::time::timeout(Duration::from_millis(50), connection.dial(to)).await.is_err());
    golden.machine_said(&mut relay, "Dial-Given-Up").await;
    golden.machine_said(&mut relay, "Cancel").await;

    let v6 = SocketAddr::from(([0x2001, 0xdb8, 0, 0, 0, 0, 0, 9], 4001));
    golden.relay_says(&mut relay, "Arrived").await;
    assert_eq!(next_heard(&mut events).await, Some(Event::Arrived { dial: DialId(5), address: v6 }));
    golden.machine_said(&mut relay, "Accept").await;
    golden.relay_says(&mut relay, "Packet").await;
    let packet = Bytes::from_static(b"to the machine");
    assert_eq!(next_heard(&mut events).await, Some(Event::Packet { dial: DialId(5), packet }));
    for said in ["Ended", "Pong", "Limiting"] {
        golden.relay_says(&mut relay, said).await;
    }
    assert_eq!(next_heard(&mut events).await, Some(Event::Ended { dial: DialId(4) }));
    assert_eq!(next_heard(&mut events).await, Some(Event::Limiting));
    assert_eq!(connection.public_address(), SocketAddr::from(([192, 0, 2, 8], 4002)));
    connection.hang_up(DialId(5));
    golden.machine_said(&mut relay, "HangUp").await;

    let (second, mut relay) = opened_in(Major::Legacy);
    let (taken, ()) = tokio::join!(connection.take_over_on(async { Ok(second) }), async {
        golden.relay_says(&mut relay, "Challenge").await;
        golden.machine_said(&mut relay, "Prove-Takes-Over").await;
        golden.relay_says(&mut relay, "Proved-Taken-Over").await;
        golden.relay_says(&mut relay, "Place").await;
    });
    taken.unwrap();
    golden.machine_said(&mut relay, "HoldsSecret").await;
    assert_eq!(next_heard(&mut events).await, Some(Event::Arrived { dial: DialId(6), address: v6 }));
    golden.machine_said(&mut relay, "Accept-Taken-Over").await;

    let leaving = tokio::spawn(async move { connection.leave().await });
    golden.machine_said(&mut relay, "Leaving").await;
    golden.machine_said(&mut relay, "Ping").await;
    drop(relay);
    leaving.await.unwrap();
}

/// The legacy conversation's golden frames: `from_relay/` what the relay
/// says, `to_relay/` what the machine must say, each a frame as it is on
/// the stream, its big-endian length first.
/// Only ever read: legacy is frozen, so they are never written again.
struct Legacy(GoldenFolder);

impl Legacy {
    /// The relay says the frame `name` holds.
    async fn relay_says(&self, relay: &mut RelayByHand, name: &str) {
        let frame = self.0.read(&format!("from_relay/{name}.bin"));
        relay.says_bytes(frame[LENGTH..].to_vec()).await;
    }

    /// The next frame the machine said, but pings, is the one `name` holds.
    async fn machine_said(&self, relay: &mut RelayByHand, name: &str) {
        let body = loop {
            let body = relay.read.next().await.expect("the machine hung up").unwrap();
            if name == "Ping" || heard_in(&body, Major::Legacy) != Wire::Control(ToRelay::Ping) {
                break body;
            }
        };
        let on_the_stream = [&u32::try_from(body.len()).unwrap().to_be_bytes()[..], &body].concat();
        // Read and compared, never checked: `YORI_GOLDEN=write` would write
        // the files, and legacy's bytes are 0.1.0's for good.
        let file = format!("to_relay/{name}.bin");
        assert_eq!(on_the_stream, self.0.read(&file), "the machine said otherwise than {file}");
    }
}

/// The bytes of a frame's length, before it on the stream.
const LENGTH: usize = 4;

/// The device key [`KEY`] holds, read as a home's is.
fn fixed_key() -> DeviceKey {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(yori_net::key::key_file(home.path()), KEY).unwrap();
    yori_net::key::load(home.path()).unwrap()
}
