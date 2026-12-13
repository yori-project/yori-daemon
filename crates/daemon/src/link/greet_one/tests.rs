//! A holder of major 1's list of terminals, in pieces: gathered whole
//! before the daemon acts on it, a hang-up within it reached again, and a
//! list past the bound refused.

use super::*;
use crate::link::{Approach, Handshake, Link, Spoken};
use crate::log::Log;
use std::time::Duration;
use tokio::io::DuplexStream;
use yori_proto::holder::m1::{encode_from_holder, encode_hello_from_holder, pieces};
use yori_proto::holder::settling::Answered;

/// A holder that answers the preamble, says its hello, then each of
/// `frames`, and hangs up.
async fn holder_saying(theirs: DuplexStream, frames: Vec<Vec<u8>>) {
    let (r, w) = tokio::io::split(theirs);
    let Answered::Major { mut rd, mut wr } = settling::answer(r, w).await.unwrap() else { panic!("no major") };
    recv_frame(&mut rd).await.unwrap().expect("the daemon's hello");
    send_frame(&mut wr, encode_hello_from_holder(&Hello::new("0.1.2", "bbbbbbbbbbbb")).into()).await.unwrap();
    for frame in frames {
        // The daemon may stop reading once it has refused the list.
        if send_frame(&mut wr, frame.into()).await.is_err() {
            return;
        }
    }
}

/// What a daemon reaching a holder of major 1 saying `frames` makes of it.
/// The holder isn't waited for: a daemon that stops reading leaves it
/// blocked mid-list, and one that went wrong fails the handshake.
async fn reach(frames: Vec<Vec<u8>>) -> Handshake<tokio::io::ReadHalf<DuplexStream>> {
    let (ours, theirs) = tokio::io::duplex(1 << 16);
    tokio::spawn(holder_saying(theirs, frames));
    let approach = Approach {
        hello: Hello::new("0.1.2", "aaaaaaaaaaaa"),
        version: "0.1.2+a1b2c3d".into(),
        wait: Duration::from_secs(30),
        log: Log::stderr(),
    };
    let (r, w) = tokio::io::split(ours);
    Link::connect(r, w, &approach, 1, None).await
}

/// Terminal `id`, whose folder is as long as a folder may be.
fn long(id: u64) -> Held {
    Held {
        id,
        name: format!("work/{id}"),
        command: "sh".into(),
        pid: 2,
        cols: 80,
        rows: 24,
        start: 0,
        end: 0,
        exited: None,
        started_in: Some("/".repeat(hp::MAX_FOLDER)),
        token: None,
    }
}

fn frames(pieces: Vec<FromHolder>) -> Vec<Vec<u8>> {
    pieces.into_iter().map(encode_from_holder).collect()
}

#[tokio::test]
async fn a_list_in_several_pieces_is_adopted_whole() {
    let list: Vec<Held> = (1..=300).map(long).collect();
    let pieces = pieces(list.clone());
    assert!(pieces.len() > 1, "it needs several frames");
    let Handshake::Spoken(Spoken { held, .. }) = reach(frames(pieces)).await else { panic!("not adopted") };
    assert_eq!(held, list);
}

#[tokio::test]
async fn a_holder_that_hangs_up_within_its_list_is_reached_again() {
    let mut pieces = pieces((1..=300).map(long).collect());
    pieces.truncate(1);
    let Handshake::Unspoken(unspoken) = reach(frames(pieces)).await else { panic!("adopted with part of its list") };
    assert_eq!(unspoken.why, "it hung up partway through its list of terminals");
    assert!(!unspoken.never, "it may yet answer");
    assert_eq!(unspoken.introduced.map(|i| i.hello.build), Some("bbbbbbbbbbbb".into()));
}

#[tokio::test]
async fn a_list_past_the_bound_is_refused() {
    // Pieces that each fill a frame, more of them than the bound holds.
    let piece: Vec<Held> = (1..).map(long).take_while(|h| h.id < 150).collect();
    let full = FromHolder::Terminals { held: piece, more: true };
    let count = hp::MAX_LIST / encode_from_holder(full.clone()).len() + 2;
    let Handshake::Unspoken(unspoken) = reach(frames(vec![full; count])).await else { panic!("adopted") };
    assert!(unspoken.why.contains("longer than the 16 MiB this daemon gathers"), "{}", unspoken.why);
    assert!(unspoken.never, "{}", unspoken.why);
    assert_eq!(unspoken.introduced.map(|i| i.hello.build), Some("bbbbbbbbbbbb".into()));
}
