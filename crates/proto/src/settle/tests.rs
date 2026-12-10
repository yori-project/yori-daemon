//! Settling the major: each fixed layout against its golden bytes
//! (`golden/0.1.2/settle/`), the daemon's choice, how a daemon tells a
//! preamble from a legacy hello, and a client against each kind of
//! daemon it may meet on its socket.

use super::answer::{Answer, Heard, MAX_REFUSAL, Parties, answer_between, answer_to, encode_answer, read_answer};
use super::dial::{Settled, settle};
use super::majors::{MAX_RELEASE, MajorsFrame, encode_majors, read_majors};
use super::opening::{Opening, read_opening};
use super::preamble::encode_preamble;
use crate::major::{Major, Majors, SPOKEN_AFTER_LEGACY};
use crate::{Greeting, legacy, recv_frame};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::UnixStream;
use yori_golden::GoldenFolder;

fn golden() -> GoldenFolder {
    GoldenFolder::new(concat!(env!("CARGO_MANIFEST_DIR"), "/golden/0.1.2/settle"))
}

#[test]
fn the_preamble_the_answers_and_the_majors_frame_hold_their_golden_bytes() {
    let preamble = encode_preamble(Majors { lowest: 1, highest: 1 });
    assert_eq!(preamble, [0x59, 0x4f, 0x52, 0x49, 1, 1]);
    golden().check("preamble.bin", &preamble);
    golden().check("answer-chosen.bin", &encode_answer(&Answer::Chosen(1)));
    let refused = Answer::Refused("the daemon speaks protocol majors 0 to 1 and this client 2 to 3: update".into());
    golden().check("answer-refused.bin", &encode_answer(&refused));
    let frame = MajorsFrame { majors: Majors { lowest: 0, highest: 1 }, release: String::new() };
    golden().check("majors.bin", &encode_majors(&frame).unwrap());
    let named = MajorsFrame { majors: Majors { lowest: 2, highest: 3 }, release: "0.3.0".into() };
    golden().check("majors-with-release.bin", &encode_majors(&named).unwrap());
}

#[test]
fn a_listener_chooses_from_what_it_speaks_and_says_that_it_speaks_it() {
    let parties = Parties { listener: "the one", connector: "the other", speaks: Majors { lowest: 2, highest: 3 } };
    assert_eq!(answer_between(&parties, Majors { lowest: 1, highest: 4 }), Answer::Chosen(3));
    assert_eq!(answer_between(&parties, Majors { lowest: 1, highest: 2 }), Answer::Chosen(2));
    let Answer::Refused(older) = answer_between(&parties, Majors { lowest: 1, highest: 1 }) else { panic!("refused") };
    assert_eq!(older, "the one speaks protocol majors 2 to 3 and the other protocol major 1: update the other");
    let Answer::Refused(newer) = answer_between(&parties, Majors { lowest: 4, highest: 5 }) else { panic!("refused") };
    assert_eq!(newer, "the one speaks protocol majors 2 to 3 and the other protocol majors 4 to 5: update the one");
}

#[tokio::test]
async fn the_golden_answers_and_majors_frames_read_back() {
    let read = |file| async move { read_answer(&mut &golden().read(file)[..]).await.unwrap() };
    assert_eq!(read("answer-chosen.bin").await, Heard::Answer(Answer::Chosen(1)));
    assert!(matches!(read("answer-refused.bin").await, Heard::Answer(Answer::Refused(w)) if w.ends_with("update")));
    let frame = read_majors(&mut &golden().read("majors.bin")[..]).await.unwrap();
    assert_eq!(frame, MajorsFrame { majors: Majors { lowest: 0, highest: 1 }, release: String::new() });
    let named = read_majors(&mut &golden().read("majors-with-release.bin")[..]).await.unwrap();
    assert_eq!(named.release, "0.3.0");
}

#[test]
fn the_daemon_chooses_the_highest_major_both_speak_or_names_the_side_to_update() {
    assert_eq!(answer_to(Majors { lowest: 1, highest: 4 }), Answer::Chosen(1));
    let Answer::Refused(newer) = answer_to(Majors { lowest: 2, highest: 3 }) else { panic!("refused") };
    assert_eq!(
        newer,
        "the daemon speaks protocol majors 0 to 1 and this client protocol majors 2 to 3: update the daemon"
    );
    for malformed in [Majors { lowest: 0, highest: 1 }, Majors { lowest: 3, highest: 2 }] {
        let Answer::Refused(why) = answer_to(malformed) else { panic!("{malformed:?} refused") };
        assert!(why.contains("malformed"), "{why}");
    }
}

#[tokio::test]
async fn a_refusal_is_cut_to_its_most_at_a_characters_edge_and_a_longer_one_isnt_read() {
    // Three bytes a character: the most, 1024, falls inside the 342nd.
    let bytes = encode_answer(&Answer::Refused("€".repeat(400)));
    let Heard::Answer(Answer::Refused(why)) = read_answer(&mut &bytes[..]).await.unwrap() else { panic!("refused") };
    assert_eq!(why, "€".repeat(341));
    let mut past = super::MAGIC.to_vec();
    past.extend([0, 0x04, 0x01]);
    past.extend(vec![b'a'; MAX_REFUSAL + 1]);
    assert!(read_answer(&mut &past[..]).await.is_err());
}

#[tokio::test]
async fn anything_but_yori_or_nothing_is_no_answer_and_an_answer_cut_short_is_an_error() {
    for heard in [&b""[..], b"YO", b"\0\0\0\x05", b"garbage"] {
        assert_eq!(read_answer(&mut &heard[..]).await.unwrap(), Heard::NotAnAnswer, "{heard:?}");
    }
    assert!(read_answer(&mut &b"YORI"[..]).await.is_err());
    assert!(read_answer(&mut &b"YORI\0\0\x05ab"[..]).await.is_err());
}

#[tokio::test]
async fn a_majors_frame_past_its_bounds_or_unlike_itself_is_refused() {
    let long = MajorsFrame { majors: Majors { lowest: 0, highest: 1 }, release: "x".repeat(MAX_RELEASE + 1) };
    assert!(encode_majors(&long).is_err());
    let mut bad =
        encode_majors(&MajorsFrame { majors: Majors { lowest: 0, highest: 1 }, release: "ab".into() }).unwrap();
    bad[11] = 3;
    assert!(read_majors(&mut &bad[..]).await.is_err(), "lengths that disagree");
    let mut backwards =
        encode_majors(&MajorsFrame { majors: Majors { lowest: 0, highest: 1 }, release: "".into() }).unwrap();
    backwards[8] = 2;
    assert!(read_majors(&mut &backwards[..]).await.is_err(), "a lowest major past the highest");
    assert!(read_majors(&mut &[0, 0, 1, 0][..]).await.is_err(), "a length past the most");
}

#[tokio::test]
async fn a_daemon_tells_a_preamble_from_a_legacy_hello_by_its_first_four_bytes() {
    let preamble = encode_preamble(Majors { lowest: 1, highest: 2 });
    let Some(Opening::Preamble { offered, .. }) = read_opening(&preamble[..]).await.unwrap() else {
        panic!("a preamble")
    };
    assert_eq!(offered, Majors { lowest: 1, highest: 2 });
    let hello = legacy::encode_hello(&legacy::Hello { version: 39, name: "kai".into() }).unwrap();
    let framed = legacy::frame(&hello).unwrap();
    let Some(Opening::Legacy(mut rd)) = read_opening(&framed[..]).await.unwrap() else { panic!("legacy") };
    assert_eq!(recv_frame(&mut rd).await.unwrap().unwrap(), hello, "the hello read whole, its length put back");
    assert!(read_opening(&b"YO"[..]).await.unwrap().is_none(), "closed before four bytes");
    assert!(read_opening(&b"YORI\x01"[..]).await.is_err(), "a preamble cut short");
}

/// What a fake daemon does on each connection it is given.
#[derive(Clone, Copy, Debug)]
enum Fake {
    /// Answers as this flow does.
    Answers,
    /// 0.1.1's: reads the preamble's first four bytes as a length past its
    /// limit and closes, having written nothing.
    ClosesAfterReading,
    /// Closes with the preamble unread, so the client's read is reset.
    Resets,
    /// 0.1.1's, to a caller whose starter lost access: writes a legacy
    /// refusal before reading anything.
    RefusesInLegacyFirst,
    /// Answers with bytes that aren't an answer.
    Garbage,
}

/// Settle with a fake daemon that does `first` on the first connection,
/// and on any next one waits to read the legacy hello: what settling
/// came to, and how many connections it made.
async fn settle_with(
    first: Fake,
    offered: Majors,
) -> (Settled<tokio::net::unix::OwnedReadHalf, tokio::net::unix::OwnedWriteHalf>, usize) {
    let made = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counting = made.clone();
    let settled = settle(
        move || {
            let n = counting.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move {
                let (client, daemon) = UnixStream::pair()?;
                tokio::spawn(fake(if n == 0 { Some(first) } else { None }, daemon));
                Ok(client.into_split())
            }
        },
        offered,
    )
    .await
    .unwrap();
    (settled, made.load(std::sync::atomic::Ordering::SeqCst))
}

async fn fake(does: Option<Fake>, mut daemon: UnixStream) {
    let mut first = [0u8; 4];
    match does {
        Some(Fake::Answers) => {
            let mut preamble = [0u8; 6];
            daemon.read_exact(&mut preamble).await.unwrap();
            let answer = answer_to(Majors { lowest: preamble[4], highest: preamble[5] });
            daemon.write_all(&encode_answer(&answer)).await.unwrap();
        }
        Some(Fake::ClosesAfterReading) => drop(daemon.read_exact(&mut first).await),
        Some(Fake::Resets) => drop(daemon),
        Some(Fake::RefusesInLegacyFirst) => {
            let refusal = legacy::encode_greeting(&legacy::Greeting::Refused("no access".into())).unwrap();
            let _ = daemon.write_all(&legacy::frame(&refusal).unwrap()).await;
        }
        Some(Fake::Garbage) => drop(daemon.write_all(b"HTTP/1.1 400\r\n").await),
        None => drop(daemon.read(&mut first).await),
    }
}

#[tokio::test]
async fn a_client_settles_on_the_major_a_daemon_of_this_flow_chooses() {
    let (settled, made) = settle_with(Fake::Answers, SPOKEN_AFTER_LEGACY).await;
    assert!(matches!(settled, Settled::Major { major: Major::One, .. }));
    assert_eq!(made, 1);
}

#[tokio::test]
async fn a_client_is_told_which_side_to_update_when_no_major_is_shared() {
    let (settled, _) = settle_with(Fake::Answers, Majors { lowest: 2, highest: 3 }).await;
    let Settled::Refused(why) = settled else { panic!("refused") };
    assert!(why.ends_with("update the daemon"), "{why}");
}

#[tokio::test]
async fn a_daemon_of_0_1_1_is_said_legacy_to_on_a_new_connection_however_it_turned_the_preamble_away() {
    for fake in [Fake::ClosesAfterReading, Fake::Resets, Fake::RefusesInLegacyFirst, Fake::Garbage] {
        let (settled, made) = settle_with(fake, SPOKEN_AFTER_LEGACY).await;
        assert!(matches!(settled, Settled::Legacy { .. }), "{fake:?}");
        assert_eq!(made, 2, "{fake:?}: legacy on a second connection");
    }
}

#[tokio::test]
async fn a_daemon_that_chooses_a_major_not_offered_is_an_error() {
    let connect = || async {
        let (client, mut daemon) = UnixStream::pair()?;
        tokio::spawn(async move {
            let mut preamble = [0u8; 6];
            daemon.read_exact(&mut preamble).await.unwrap();
            daemon.write_all(&encode_answer(&Answer::Chosen(2))).await.unwrap();
        });
        Ok(client.into_split())
    };
    assert!(settle(connect, SPOKEN_AFTER_LEGACY).await.is_err());
}

/// A legacy refusal written first is heard on the new connection's hello
/// as a greeting: the fallback's purpose.
#[test]
fn a_legacy_refusal_reads_as_a_greeting() {
    let refusal = legacy::encode_greeting(&legacy::Greeting::Refused("no access".into())).unwrap();
    assert_eq!(crate::decode_greeting(&refusal).unwrap(), Greeting::Refused("no access".into()));
}
