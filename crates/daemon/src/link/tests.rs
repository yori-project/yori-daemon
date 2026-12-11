//! The link's tests: input in pieces, latched and held, pastes followed,
//! and what a holder says routed.

use super::input::{PASTE_END, PASTE_START, PasteScan, tell_let_go};
use super::*;
use crate::terminal::{FirstScreen, InHolder, Place, Terminal};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use yori_proto::holder::{self as hp, FromHolder, ToHolder};

/// A link to a holder it `speaks` to that is connected (as far as it
/// knows), and what it sends that holder.
fn link_to(speaks: Speaks) -> (Arc<Link>, mpsc::UnboundedReceiver<ToHolder>) {
    Link::to_outbox(speaks)
}

fn link(speaks: Speaks) -> Arc<Link> {
    link_to(speaks).0
}

/// The folder a holder says a program started in, with its start or with
/// its terminal list, is taken only as a full path of at most
/// [`hp::MAX_FOLDER`] bytes.
#[tokio::test]
async fn a_folder_a_holder_says_is_taken_only_as_a_full_path_within_bounds() {
    let daemon = crate::Daemon::new();
    let (link, _outbox) = link_to(Speaks::One);
    let long = format!("/{}", "a".repeat(hp::MAX_FOLDER));
    let cases =
        [(Some("/src/api"), Some("/src/api")), (Some("src/api"), None), (Some(long.as_str()), None), (None, None)];
    for (folder, taken) in cases {
        let spawn = ToHolder::Spawn {
            id: 0,
            name: "pair/1".into(),
            command: "sh".into(),
            argv: None,
            cwd: None,
            env: Vec::new(),
            cols: 80,
            rows: 24,
        };
        let id = link.reserve().unwrap();
        let answer = link.spawn_as(id, spawn).unwrap();
        let started = hp::Started { id, pid: 1, started: None, cgroup: None };
        link.dispatch(&daemon, FromHolder::Started { started, folder: folder.map(String::from) });
        assert_eq!(answer.await.unwrap().unwrap().folder.as_deref(), taken, "{folder:?}");
    }
    let said = |id: u64, folder: Option<&str>| hp::Held {
        id,
        name: "pair/1".into(),
        command: "sh".into(),
        pid: 1,
        cols: 80,
        rows: 24,
        start: 0,
        end: 0,
        exited: None,
        started_in: folder.map(String::from),
        token: None,
    };
    let listed = started_folders(&[said(1, Some("/src")), said(2, Some("src")), said(3, Some(&long)), said(4, None)]);
    assert_eq!(listed, BTreeMap::from([(1, "/src".to_string())]));
}

/// Terminal `id` of `link`, which the daemon shows.
fn shown(link: &Arc<Link>, id: u64) -> Arc<Terminal> {
    let place = Place { session: 1, session_name: "pair".into(), id, number: u32::try_from(id).unwrap(), name: None };
    let screen = crate::terminal::new_screen(80, 24).unwrap();
    let t = Terminal::new(
        place,
        crate::grant::RecordedStarter::Unnamed,
        "sh".into(),
        InHolder { link: link.clone(), id },
        FirstScreen { screen, applied: 0, approximate: None },
    );
    link.inner.lock().unwrap().terminals.insert(id, t.clone());
    t
}

/// Every byte of input sent to terminal `id` so far.
fn sent(outbox: &mut mpsc::UnboundedReceiver<ToHolder>, id: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    while let Ok(msg) = outbox.try_recv() {
        if let ToHolder::Input { id: to, bytes: b } = msg
            && to == id
        {
            bytes.extend(b);
        }
    }
    bytes
}

const MIB: usize = 1 << 20;

#[test]
fn input_past_the_bound_is_refused_whole_and_then_until_everything_waiting_is_written() {
    let (link, mut outbox) = link_to(Speaks::One);
    let mib = vec![b'x'; MIB];
    for _ in 0..(MAX_WAITING_INPUT >> 20) {
        assert_eq!(link.input(1, 7, &mib), InputTaken::Sent);
    }
    assert_eq!(link.input_waiting(1), MAX_WAITING_INPUT, "exactly the bound fits");
    assert_eq!(link.input(1, 7, b"y"), InputTaken::Refused, "one byte more doesn't");
    assert_eq!(link.input_waiting(1), MAX_WAITING_INPUT, "nothing of it counted");
    assert_eq!(sent(&mut outbox, 1).len() as u64, MAX_WAITING_INPUT, "nothing of it sent");
    // Another terminal of the holder has a bound of its own.
    assert_eq!(link.input(2, 7, &mib), InputTaken::Sent);

    // Room again, but it refuses until everything waiting is written:
    // the program reads what was sent up to the refusal, then nothing
    // from a gap. The same connection isn't told again.
    link.wrote(1, MIB as u64);
    assert_eq!(link.input(1, 7, b"y"), InputTaken::StillRefused);
    link.wrote(1, MAX_WAITING_INPUT - MIB as u64);
    assert_eq!(link.input_waiting(1), 0);
    assert_eq!(link.input(1, 7, b"y"), InputTaken::Sent);
    assert_eq!(link.input_waiting(1), 1);

    // More written than this link sent (a holder reached again finishing
    // an earlier connection's) never wraps.
    link.wrote(1, 10);
    assert_eq!(link.input_waiting(1), 0);
    // A terminal it has never sent to, or one forgotten, has nothing waiting.
    link.wrote(9, 10);
    assert_eq!(link.input_waiting(9), 0);
    link.forget(2);
    assert_eq!(link.input_waiting(2), 0);
}

#[test]
fn each_connection_refused_is_told_once_a_latch_and_every_one_of_them_when_it_is_let_go() {
    let link = link(Speaks::One);
    let t = shown(&link, 1);
    let mut events = t.subscribe_for_tests();
    let mib = vec![b'x'; MIB];
    for _ in 0..(MAX_WAITING_INPUT >> 20) {
        link.input(1, 7, &mib);
    }
    assert_eq!(link.input(1, 7, &mib), InputTaken::Refused);
    assert_eq!(link.input(1, 7, b"k"), InputTaken::StillRefused);
    // A new driver, and the same person on a new connection.
    assert_eq!(link.input(1, 8, b"k"), InputTaken::Refused);
    assert_eq!(link.input(1, 8, b"k"), InputTaken::StillRefused);
    assert_eq!(link.input(1, 9, b"k"), InputTaken::Refused);

    // Not let go part way; let go once all of it is written, telling each.
    assert!(link.wrote(1, 1).is_empty());
    let let_go = link.wrote(1, MAX_WAITING_INPUT);
    assert_eq!(let_go.len(), 1);
    assert_eq!(let_go[0].1, [7, 8, 9]);
    tell_let_go(let_go);
    for to in [7, 8, 9] {
        match events.try_recv() {
            Ok(crate::terminal::Event::Notice { to: told, notice: crate::terminal::Notice::TakenAgain }) => {
                assert_eq!(told, to);
            }
            other => panic!("expected a notice to {to}, got {other:?}"),
        }
    }
    // A new latch tells them again.
    for _ in 0..(MAX_WAITING_INPUT >> 20) {
        link.input(1, 8, &mib);
    }
    assert_eq!(link.input(1, 8, b"k"), InputTaken::Refused);
}

#[test]
fn a_paste_the_latch_cuts_short_is_ended_by_the_daemon() {
    let (link, mut outbox) = link_to(Speaks::One);
    // Its start split between two pieces, as a client may send it.
    let mut first = vec![b'x'; MIB - 3];
    first.extend_from_slice(b"\x1b[2");
    assert_eq!(link.input(1, 7, &first), InputTaken::Sent);
    let mut rest = b"00~".to_vec();
    rest.resize(MIB, b'x');
    assert_eq!(link.input(1, 7, &rest), InputTaken::Sent);
    let fill = vec![b'x'; MIB];
    for _ in 2..(MAX_WAITING_INPUT >> 20) {
        assert_eq!(link.input(1, 7, &fill), InputTaken::Sent);
    }
    sent(&mut outbox, 1);
    // The piece with the paste's end is refused: the daemon ends it.
    let mut last = vec![b'x'; 100];
    last.extend_from_slice(PASTE_END);
    assert_eq!(link.input(1, 7, &last), InputTaken::Refused);
    assert_eq!(sent(&mut outbox, 1), PASTE_END, "the end, and nothing of the refused piece");
    assert_eq!(link.input_waiting(1), MAX_WAITING_INPUT + PASTE_END.len() as u64, "6 bytes past the bound");
    // The client's own end after the refusal is refused, as all input is.
    assert_eq!(link.input(1, 7, PASTE_END), InputTaken::StillRefused);
    assert!(sent(&mut outbox, 1).is_empty());

    // A paste that has ended isn't ended again.
    link.wrote(1, MAX_WAITING_INPUT + PASTE_END.len() as u64);
    let mut whole = PASTE_START.to_vec();
    whole.extend(vec![b'x'; MIB]);
    whole.extend_from_slice(PASTE_END);
    assert_eq!(link.input(1, 7, &whole), InputTaken::Sent);
    loop {
        sent(&mut outbox, 1);
        if let InputTaken::Refused = link.input(1, 7, &fill) {
            break;
        }
    }
    assert!(sent(&mut outbox, 1).is_empty(), "nothing ended twice");
}

#[test]
fn a_paste_marker_split_anywhere_is_followed() {
    for marker in [PASTE_START, PASTE_END] {
        for cut in 0..=marker.len() {
            let mut scan = PasteScan { open: marker == PASTE_END, tail: Vec::new() };
            scan.feed(b"ab");
            scan.feed(&marker[..cut]);
            scan.feed(&marker[cut..]);
            scan.feed(b"cd");
            assert_eq!(scan.open, marker == PASTE_START, "{marker:?} cut at {cut}");
        }
    }
    // The last marker wins, in one piece or across them.
    let mut scan = PasteScan::default();
    scan.feed(b"\x1b[200~text\x1b[201~more\x1b[200~");
    assert!(scan.open);
    scan.feed(b"\x1b[201");
    assert!(scan.open, "not ended yet");
    scan.feed(b"~");
    assert!(!scan.open);
}

#[test]
fn the_holders_bound_never_refuses_a_terminal_with_little_waiting() {
    let link = link(Speaks::One);
    let mib = vec![b'x'; MIB];
    let floor = vec![b'k'; INPUT_FLOOR as usize];
    let terminals = MAX_HOLDER_INPUT / MAX_WAITING_INPUT;
    for id in 1..=terminals {
        for _ in 0..(MAX_WAITING_INPUT >> 20) {
            assert_eq!(link.input(id, 7, &mib), InputTaken::Sent);
        }
    }
    // Another terminal (another session's, the same holder): typing,
    // up to the floor, always gets through.
    let other = terminals + 1;
    assert_eq!(link.input(other, 8, &floor[..1]), InputTaken::Sent);
    assert_eq!(link.input(other, 8, &floor[1..]), InputTaken::Sent);
    assert_eq!(link.input_waiting(other), INPUT_FLOOR);
    // Past it, the holder's bound counts: refused, and let go once its
    // own program has read what waited, whatever the others have.
    assert_eq!(link.input(other, 8, b"k"), InputTaken::Refused);
    assert_eq!(link.input(other, 8, b"k"), InputTaken::StillRefused);
    let let_go = link.wrote(other, INPUT_FLOOR);
    assert_eq!(let_go.len(), 0, "not shown here, but let go:");
    assert_eq!(link.input(other, 8, b"k"), InputTaken::Sent);

    // More than the floor at once into an idle one: refused, that input
    // alone (each time, told each time), and typing gets through at
    // once: nothing of its own waits, so no latch the others could keep
    // closed. A paste open there is ended all the same.
    let idle = terminals + 2;
    assert_eq!(link.input(idle, 9, &mib), InputTaken::RefusedOnce);
    assert_eq!(link.input(idle, 9, &mib), InputTaken::RefusedOnce);
    assert_eq!(link.input(idle, 9, b"k"), InputTaken::Sent);
    link.wrote(idle, 1);
    let mut opened = PASTE_START.to_vec();
    opened.extend_from_slice(b"text");
    assert_eq!(link.input(idle, 9, &opened), InputTaken::Sent);
    link.wrote(idle, opened.len() as u64);
    assert_eq!(link.input(idle, 9, &mib), InputTaken::RefusedOnce);
    assert_eq!(link.input_waiting(idle), PASTE_END.len() as u64, "the paste's end went");
    // Another terminal with some of its own waiting: latched, until its
    // own program has read that.
    let some = terminals + 3;
    assert_eq!(link.input(some, 9, b"k"), InputTaken::Sent);
    assert_eq!(link.input(some, 9, &mib), InputTaken::Refused);
    assert_eq!(link.input(some, 9, b"k"), InputTaken::StillRefused);
    link.wrote(some, 1);
    assert_eq!(link.input(some, 9, b"k"), InputTaken::Sent);
}

#[test]
fn a_connection_that_stops_watching_is_told_nothing_more() {
    let link = link(Speaks::One);
    let mib = vec![b'x'; MIB];
    for _ in 0..=(MAX_WAITING_INPUT >> 20) {
        link.input(1, 7, &mib);
    }
    link.input(1, 8, b"k");
    link.forget_member(1, 7);
    let let_go = link.wrote(1, MAX_WAITING_INPUT);
    assert!(let_go.is_empty(), "not shown here");
    assert!(!link.taken_again_owed(1, 7), "7 went");
    assert!(link.taken_again_owed(1, 8));
}

#[test]
fn a_notice_that_input_is_taken_again_is_owed_until_it_reaches_the_channel() {
    let link = link(Speaks::One);
    let mib = vec![b'x'; MIB];
    for _ in 0..=(MAX_WAITING_INPUT >> 20) {
        link.input(1, 7, &mib);
    }
    link.input(1, 8, b"k");
    assert!(!link.taken_again_owed(1, 7), "not let go yet");
    link.wrote(1, MAX_WAITING_INPUT);
    // 7's notice reached its channel; 8's was lost to a redraw.
    link.taken_again_sent(1, 7);
    assert!(!link.taken_again_owed(1, 7));
    assert!(!link.taken_again_owed(1, 9), "never refused");
    assert!(link.taken_again_owed(1, 8));
    assert!(!link.taken_again_owed(1, 8), "once");
}

#[test]
fn watching_again_starts_the_count_and_the_latch_again() {
    let link = link(Speaks::One);
    let t = shown(&link, 1);
    let mut events = t.subscribe_for_tests();
    let mib = vec![b'x'; MIB];
    for _ in 0..=(MAX_WAITING_INPUT >> 20) {
        link.input(1, 7, &mib);
    }
    assert_eq!(link.input(1, 7, b"k"), InputTaken::StillRefused);
    link.watch(1, t.clone(), 0).unwrap();
    assert_eq!(link.input_waiting(1), 0);
    assert_eq!(link.input(1, 7, b"k"), InputTaken::Sent, "the latch is let go");
    assert!(matches!(events.try_recv(), Ok(crate::terminal::Event::Notice { to: 7, .. })), "and 7 is told");
}

#[tokio::test]
async fn a_delayed_watch_starts_the_count_again_when_it_goes() {
    let link = link(Speaks::One);
    let t = shown(&link, 1);
    link.delay_watches(Duration::from_millis(50));
    link.watch(1, t, 0).unwrap();
    // Sent before the `Watch` goes: counted until it does.
    assert_eq!(link.input(1, 7, &vec![b'x'; MIB]), InputTaken::Sent);
    assert_eq!(link.input_waiting(1), MIB as u64);
    tokio::time::timeout(Duration::from_secs(10), async {
        while link.input_waiting(1) != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the delayed Watch never started the count again");
}

#[test]
fn a_frame_of_input_always_fits_when_nothing_waits() {
    let link = link(Speaks::One);
    let paste = vec![b'x'; yori_proto::MAX_FRAME - 64];
    assert_eq!(link.input(1, 7, &paste), InputTaken::Sent);
}

#[test]
fn a_holder_that_doesnt_say_what_it_wrote_isnt_bounded() {
    // Legacy's revision 5 sends no `Wrote`: counting would refuse for good.
    let link = link(Speaks::Legacy { revision: 5 });
    let mib = vec![b'x'; MIB];
    for _ in 0..=(MAX_HOLDER_INPUT >> 20) {
        assert_eq!(link.input(1, 7, &mib), InputTaken::Sent);
    }
    assert_eq!(link.input_waiting(1), 0);
}

#[test]
fn a_holder_of_legacy_is_released_from_revision_4_on() {
    for (revision, released) in [(3, None), (4, Some(ToHolder::Release { id: 1 }))] {
        let (link, mut outbox) = link_to(Speaks::Legacy { revision });
        link.wont_watch(1);
        assert_eq!(outbox.try_recv().ok(), released, "revision {revision}");
    }
}

#[tokio::test]
async fn a_holder_of_legacy_runs_commands_from_revision_5_on() {
    let exec = ToHolder::Exec { id: 0, argv: vec!["true".into()], cwd: None, env: Vec::new(), stdin: false };
    let (older, mut said) = link_to(Speaks::Legacy { revision: 4 });
    let Err(refused) = older.exec(exec.clone(), None) else { panic!("refused") };
    let refused = refused.to_string();
    assert!(refused.contains("can't run commands"), "{refused}");
    assert!(said.try_recv().is_err(), "nothing sent");
    let (link, mut said) = link_to(Speaks::Legacy { revision: 5 });
    let (id, _started, _events) = link.exec(exec, None).unwrap();
    assert!(matches!(said.try_recv(), Ok(ToHolder::Exec { id: sent, .. }) if sent == id));
}

/// A start waiting for its holder's answer when the link ends, as its
/// connection breaks or as a failed restart in place takes its holder
/// back, gets no answer: never a refusal, since the holder may have read
/// the request and started the program, whose start then goes as one
/// whose holder went.
#[tokio::test]
async fn a_start_waiting_when_its_link_ends_is_never_answered_as_refused() {
    for how in ["gone", "taken back"] {
        let (link, _outbox) = link_to(Speaks::One);
        let id = link.reserve().unwrap();
        let spawn = ToHolder::Spawn {
            id: 0,
            name: "pair/1".into(),
            command: "sh".into(),
            argv: None,
            cwd: None,
            env: Vec::new(),
            cols: 80,
            rows: 24,
        };
        let answer = link.spawn_as(id, spawn).unwrap();
        let _terminals = if how == "gone" { link.gone() } else { link.taken_back() };
        assert!(answer.await.is_err(), "{how}: answered");
    }
}

#[test]
fn input_once_the_connection_is_cut_is_held_in_order_up_to_the_bound_never_sent_through_it() {
    let (link, mut outbox) = link_to(Speaks::One);
    assert_eq!(link.input(1, 7, b"sent"), InputTaken::Sent);
    link.gone();
    assert_eq!(link.input(1, 7, b"a"), InputTaken::Sent);
    assert_eq!(link.input(1, 8, b"b"), InputTaken::Sent);
    assert_eq!(link.input(2, 7, b"c"), InputTaken::Sent);
    assert_eq!(sent(&mut outbox, 1), b"sent", "nothing more goes to a writer that is gone");
    assert_eq!(link.input_held(1), 2);

    // Exactly the bound fits; a byte more closes the latch, told once a
    // connection, and nothing more is held until they are sent.
    let rest = vec![b'x'; MAX_HELD_INPUT as usize - 2];
    assert_eq!(link.input(1, 7, &rest), InputTaken::Sent);
    assert_eq!(link.input(1, 7, b"y"), InputTaken::Refused);
    assert_eq!(link.input(1, 7, b"y"), InputTaken::StillRefused);
    assert_eq!(link.input(1, 9, b"y"), InputTaken::Refused);
    link.forget_member(1, 9);
    assert_eq!(link.input_held(1), MAX_HELD_INPUT);
    // An agent's keys are never held.
    assert_eq!(link.input_while_connected(1, 7, b"z"), None);

    let held = link.take_held(1).unwrap();
    let keys: Vec<(u64, Vec<u8>)> = vec![(7, b"a".to_vec()), (8, b"b".to_vec()), (7, rest)];
    assert_eq!(held.keys, keys);
    assert_eq!(held.told, [7].into(), "9 stopped watching");
    assert_eq!(held.typists(), [7, 8].into());
    assert!(link.take_held(1).is_none(), "taken once");
    assert_eq!(link.take_held(2).unwrap().keys, vec![(7, b"c".to_vec())]);
}

#[test]
fn a_paste_open_when_the_held_keys_reach_the_bound_is_ended_by_the_daemon() {
    let (link, _outbox) = link_to(Speaks::One);
    // The paste opened before the connection was cut, and goes on held.
    assert_eq!(link.input(1, 7, PASTE_START), InputTaken::Sent);
    link.release();
    assert_eq!(link.input(1, 7, &vec![b'x'; MAX_HELD_INPUT as usize]), InputTaken::Sent);
    assert_eq!(link.input(1, 7, b"y"), InputTaken::Refused);
    let held = link.take_held(1).unwrap();
    assert_eq!(held.keys.last(), Some(&(0, PASTE_END.to_vec())), "ended, 6 bytes past the bound");
    assert_eq!(held.typists(), [7].into(), "the daemon's own end tells nobody");
}
