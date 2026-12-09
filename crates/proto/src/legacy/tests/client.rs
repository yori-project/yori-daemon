//! The client protocol at version 39: every message each way, the
//! changes events carry, and the frames a connection opens with and goes
//! on in, each as it goes on the wire, its length first.

use super::{golden, release_agrees_on_every_variant};
use crate::legacy::{self, PROTOCOL_VERSION};
use yori_golden::{debug, legacy_holds_every_variant, samples};

#[test]
fn legacy_holds_every_client_message() {
    legacy_holds_every_variant::<legacy::ClientMsg>(&golden(), "client/ClientMsg");
}

#[test]
fn legacy_holds_every_daemon_message() {
    legacy_holds_every_variant::<legacy::ServerMsg>(&golden(), "client/ServerMsg");
}

#[test]
fn legacy_holds_every_change() {
    legacy_holds_every_variant::<legacy::Change>(&golden(), "client/Change");
}

#[test]
fn legacy_holds_the_hello() {
    let kept = golden().read(HELLO_FILE);
    let hello = legacy::encode_hello(&sample_hello()).expect("the hello");
    assert_eq!(legacy::frame(&hello).expect("its frame"), kept, "legacy says hello otherwise");
    let read: Vec<legacy::Hello> = bodies(&kept).into_iter().map(|b| legacy::decode_hello(b).expect("hello")).collect();
    assert_eq!(read, [sample_hello()], "legacy reads the hello otherwise");
}

#[test]
fn legacy_holds_every_greeting() {
    let golden = golden();
    for (file, greetings) in greetings() {
        let kept = golden.read(file);
        assert_eq!(legacy_framed(&greetings), kept, "{file}: legacy encodes otherwise");
        let read: Vec<_> = bodies(&kept).into_iter().map(|b| legacy::decode_greeting(b).expect(file)).collect();
        assert_eq!(read, greetings, "{file}: legacy reads otherwise");
    }
}

/// A client of 0.1.1 that reads the welcome 0.1.1's daemon sends speaks
/// version 39 to it: its capabilities tell it so.
#[test]
fn legacy_takes_the_welcome_as_sent_to_mean_version_39() {
    let kept = golden().read(WELCOME_AS_SENT_FILE);
    let [body] = bodies(&kept)[..] else { panic!("one frame") };
    let legacy::Greeting::Welcome(welcome) = legacy::decode_greeting(body).expect("the welcome") else {
        panic!("a welcome");
    };
    assert_eq!(legacy::daemon_version(PROTOCOL_VERSION, &welcome.capabilities), PROTOCOL_VERSION);
}

#[test]
fn legacy_holds_a_frame_on_a_channel() {
    let kept = golden().read(CHANNEL_FILE);
    let body = legacy::encode_on(CHANNEL, &framed()).expect("encoding");
    assert_eq!(legacy::frame(&body).expect("its frame"), kept);
    let [body] = bodies(&kept)[..] else { panic!("one frame") };
    assert_eq!(legacy::decode_on::<legacy::ClientMsg>(body).expect("decoding"), (CHANNEL, framed()));
}

#[test]
fn release_agrees_on_every_client_message() {
    release_agrees_on_every_variant::<legacy::ClientMsg, crate::ClientMsg>("client/ClientMsg", PROTOCOL_VERSION);
}

#[test]
fn release_agrees_on_every_daemon_message() {
    release_agrees_on_every_variant::<legacy::ServerMsg, crate::ServerMsg>("client/ServerMsg", PROTOCOL_VERSION);
}

#[test]
fn release_agrees_on_every_change() {
    release_agrees_on_every_variant::<legacy::Change, crate::Change>("client/Change", PROTOCOL_VERSION);
}

#[tokio::test]
async fn release_agrees_on_the_hello() {
    let golden = golden();
    let kept = legacy::frame(&legacy::encode_hello(&sample_hello()).expect("the hello")).expect("its frame");
    let read = crate::recv_hello(&mut crate::reader(&kept[..])).await.expect("the hello").expect("a hello");
    assert_eq!(debug(&read), debug(&sample_hello()), "0.1.1 reads the hello otherwise");
    let mut sent = crate::writer(Vec::new());
    crate::send_hello(&mut sent, &read).await.expect("the hello");
    assert_eq!(sent.get_ref(), &kept, "0.1.1 says hello otherwise");
    golden.check(HELLO_FILE, sent.get_ref());
}

#[tokio::test]
async fn release_agrees_on_every_greeting() {
    let golden = golden();
    for (file, greetings) in greetings() {
        let kept = legacy_framed(&greetings);
        let mut reader = crate::reader(&kept[..]);
        let mut sent = crate::writer(Vec::new());
        for greeting in &greetings {
            let read = crate::recv_greeting(&mut reader).await.expect(file).expect("a greeting");
            assert_eq!(debug(&read), debug(greeting), "{file}: 0.1.1 reads otherwise");
            crate::send_greeting(&mut sent, &read).await.expect(file);
        }
        assert_eq!(sent.get_ref(), &kept, "{file}: 0.1.1 encodes otherwise");
        golden.check(file, sent.get_ref());
    }
}

/// Legacy reads every welcome 0.1.1's own `Welcome` can be alike.
#[test]
fn release_agrees_on_every_welcome_the_other_way() {
    for welcome in samples::<crate::Welcome>() {
        let greeting = crate::Greeting::Welcome(welcome);
        let encoded = crate::encode_greeting(&greeting).expect("the welcome");
        let read = legacy::decode_greeting(&encoded).expect("legacy reads 0.1.1's welcome");
        assert_eq!(debug(&read), debug(&greeting), "legacy reads 0.1.1's welcome otherwise");
        assert_eq!(legacy::encode_greeting(&read).expect("the welcome"), encoded);
    }
}

/// 0.1.1's daemon welcomes a client with its own capabilities, legacy's
/// list, and its clients take that list to mean version 39 alike.
#[tokio::test]
async fn release_agrees_on_the_welcome_as_sent() {
    assert_eq!(crate::CAPABILITIES, legacy::CAPABILITIES, "0.1.1 lists its capabilities otherwise");
    let capabilities = crate::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let welcome = crate::Welcome { client_id: FIRST_CLIENT, role: crate::Role::Owner, capabilities };
    let mut sent = crate::writer(Vec::new());
    crate::send_greeting(&mut sent, &crate::Greeting::Welcome(welcome)).await.expect("the welcome");
    golden().check(WELCOME_AS_SENT_FILE, sent.get_ref());
}

/// The version a client takes each list of capabilities to mean, legacy's
/// as 0.1.1's: every list a daemon of an older version sends (legacy's
/// up to a capability), and legacy's but one, for every hello.
#[test]
fn release_agrees_on_what_capabilities_mean() {
    let all = || legacy::CAPABILITIES.iter().map(|c| c.to_string());
    let older = (0..=legacy::CAPABILITIES.len()).map(|n| all().take(n).collect::<Vec<_>>());
    let all_but_one =
        (0..legacy::CAPABILITIES.len()).map(|n| all().enumerate().filter(|(i, _)| *i != n).map(|(_, c)| c).collect());
    for capabilities in older.chain(all_but_one) {
        for hello in 1..=PROTOCOL_VERSION {
            let (release, legacy) =
                (crate::daemon_version(hello, &capabilities), legacy::daemon_version(hello, &capabilities));
            assert_eq!(release, legacy, "hello {hello}, {capabilities:?}: 0.1.1 speaks otherwise");
        }
    }
}

#[tokio::test]
async fn release_agrees_on_a_frame_on_a_channel() {
    let golden = golden();
    let kept = legacy::frame(&legacy::encode_on(CHANNEL, &framed()).expect("encoding")).expect("its frame");
    let body = crate::recv_frame(&mut crate::reader(&kept[..])).await.expect("a frame").expect("a frame");
    let (channel, message) = crate::decode_client_on(&body, PROTOCOL_VERSION).expect("decoding");
    assert_eq!((channel, debug(&message)), (CHANNEL, debug(&framed())), "0.1.1 reads otherwise");
    let mut sent = crate::writer(Vec::new());
    let body = crate::encode_client_on(channel, &message, PROTOCOL_VERSION).expect("encoding");
    crate::send_frame(&mut sent, body.into()).await.expect("sending");
    assert_eq!(sent.get_ref(), &kept, "0.1.1 frames otherwise");
    golden.check(CHANNEL_FILE, sent.get_ref());
}

const HELLO_FILE: &str = "client/hello.bin";
const WELCOME_AS_SENT_FILE: &str = "client/greeting-welcome-as-sent.bin";
const CHANNEL_FILE: &str = "client/frame-on-channel.bin";

/// The channel the framed sample goes on: a terminal's, past 127 so its
/// number takes two bytes.
const CHANNEL: u16 = 200;

/// The id 0.1.1's daemon gives its first connection.
const FIRST_CLIENT: u64 = 1;

const REFUSAL: &str = "protocol 38 is not supported (this daemon speaks 39)";

/// What a terminal's channel carries most: input.
fn framed() -> legacy::ClientMsg {
    legacy::ClientMsg::Input(bytes::Bytes::from_static(b"ls\r"))
}

fn sample_hello() -> legacy::Hello {
    legacy::Hello { version: PROTOCOL_VERSION, name: "s1".into() }
}

/// The greetings each greeting file holds, one after another: a welcome
/// of every role, the welcome 0.1.1's daemon sends its first owner, and a
/// refusal.
fn greetings() -> [(&'static str, Vec<legacy::Greeting>); 3] {
    let welcomes = samples::<legacy::Welcome>();
    let capabilities = legacy::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let as_sent = legacy::Welcome { client_id: FIRST_CLIENT, role: legacy::Role::Owner, capabilities };
    [
        ("client/greeting-welcome.bin", welcomes.into_iter().map(legacy::Greeting::Welcome).collect()),
        (WELCOME_AS_SENT_FILE, vec![legacy::Greeting::Welcome(as_sent)]),
        ("client/greeting-refused.bin", vec![legacy::Greeting::Refused(REFUSAL.into())]),
    ]
}

/// `greetings` as legacy frames them, one after another.
fn legacy_framed(greetings: &[legacy::Greeting]) -> Vec<u8> {
    let framed = |greeting| legacy::frame(&legacy::encode_greeting(greeting).expect("encoding")).expect("its frame");
    greetings.iter().flat_map(framed).collect()
}

/// The bodies of the frames in `bytes`, as legacy reads them.
fn bodies(mut bytes: &[u8]) -> Vec<&[u8]> {
    let mut bodies = Vec::new();
    while !bytes.is_empty() {
        let (body, rest) = legacy::unframe(bytes).expect("a frame");
        bodies.push(body);
        bytes = rest;
    }
    bodies
}
