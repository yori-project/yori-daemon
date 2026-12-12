//! Who ended a terminal, across restarts: an end once a hand-over has
//! sealed the records is refused; one noted before is in what it sealed,
//! for every terminal of a session ended whole too; a crash keeps the
//! ender its record holds; an end sent on a holder connection that broke,
//! its program still running when reached again, names nobody; and a lost
//! kept terminal kept no more is removed naming who did it.

use super::*;
use yori_proto::m1::Told;
use yori_proto::{Change, PinEdit};

/// A program that ignores the hang-up and the terminate an end sends, so
/// it runs on until the holder kills it: an end's window, held open.
const STUBBORN: &str = "trap '' HUP TERM; echo ready-$((1+1)); exec cat";

/// Who the sessions file says ended `session`'s terminal `number`, once it
/// says it exited.
async fn written_ender(home: &Path, session: &str, number: u32) -> Option<yori_daemon::Ender> {
    eventually(WAIT, async || {
        let file = state::load_sessions(home).unwrap().value().unwrap();
        let entry = file.sessions.iter().filter(|s| s.name == session).flat_map(|s| &s.terminals);
        match entry.into_iter().find(|t| t.number == number).and_then(|t| t.ended.clone()) {
            Some(ended) => Ok(ended.ended_by),
            None => Err(()),
        }
    })
    .await
    .unwrap_or_else(|()| panic!("{session}/{number} never written exited"))
}

/// Who the terminals' records say is ending `session`'s terminal, once
/// one says so.
async fn recorded_ender(home: &Path) -> yori_daemon::Ender {
    eventually(WAIT, async || {
        let records = state::load_terminals(home).unwrap().value().unwrap().0.records;
        records.into_iter().find_map(|r| r.ending_by).ok_or(())
    })
    .await
    .unwrap_or_else(|()| panic!("no ender recorded"))
}

fn test_on_this_machine() -> Option<yori_daemon::Ender> {
    Some(yori_daemon::Ender { device: yori_daemon::Starter::ThisMachine, name: "test".into() })
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_once_a_hand_over_has_sealed_the_records_is_refused_and_its_program_runs_on() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("pair", &["cat"]).await;
    let hold = old.pause_after_sealing();
    let _hold = LetGo(hold.clone());
    let mut asker = Asker::on(&old, Grant::Machine).await;
    let asked =
        ClientMsg::Handover { id: 1, successor: successor_of(&build("bbbbbbbbbbbb")), force: false, check: false };
    let handing = tokio::spawn(async move { asker.ask(asked).await });
    timeout(WAIT, hold.reached.notified()).await.expect("the hand-over never sealed");
    alice.send(ClientMsg::Kill { id: 0, terminal: "pair/1".into() }).await;
    let refused = alice.reply().await;
    assert!(matches!(&refused, ServerMsg::Error { message, .. } if message.contains("restarting")), "{refused:?}");
    hold.let_go();
    assert!(matches!(handing.await.unwrap(), ServerMsg::HandoverOk { .. }));
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    let running = yori_proto::TerminalState::Running;
    assert_eq!(listed(&mut bob).await, [("pair".into(), 1, running, false)]);
    bob.end("pair").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_noted_before_a_hand_over_seals_is_in_what_it_sealed() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("pair", &["cat"]).await;
    let (mut asker, mut owner) = (Asker::on(&old, Grant::Machine).await, Asker::on(&old, Grant::Machine).await);
    // The end is checked and noted, holding the records, before it is sent.
    let ending = old.pause_before_ending_sent();
    let _ending = LetGo(ending.clone());
    alice.send(ClientMsg::Kill { id: 0, terminal: "pair/1".into() }).await;
    timeout(WAIT, ending.reached.notified()).await.expect("the end never stopped before sending");
    // The hand-over claims the daemon meanwhile; what it seals waits for
    // the end, whose ender is then in it.
    let asked =
        ClientMsg::Handover { id: 1, successor: successor_of(&build("bbbbbbbbbbbb")), force: false, check: false };
    let handing = tokio::spawn(async move { asker.ask(asked).await });
    timeout(WAIT, until_claimed(&mut owner)).await.expect("the hand-over was never claimed");
    ending.let_go();
    assert!(matches!(timeout(WAIT, handing).await.unwrap().unwrap(), ServerMsg::HandoverOk { .. }));
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let _bob = Client::connect(&new).await;
    assert_eq!(written_ender(&home.0, "pair", 1).await, test_on_this_machine());
}

/// A session ended whole while a hand-over is claimed: checked once, then
/// every end sent under one hold of the records, so none is refused
/// half way and every ender is in what the hand-over seals.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_ended_whole_as_a_hand_over_is_claimed_ends_every_terminal_in_what_it_seals() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    alice.create("pair", &["cat"]).await;
    let start = ClientMsg::Start {
        id: 0,
        session: "pair".into(),
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    alice.send(start).await;
    assert_eq!(alice.reply().await, ServerMsg::Created { id: 0, terminal: "pair/2".into() });
    let (mut asker, mut owner) = (Asker::on(&old, Grant::Machine).await, Asker::on(&old, Grant::Machine).await);
    // The first end is noted and held before it is sent.
    let ending = old.pause_before_ending_sent();
    let _ending = LetGo(ending.clone());
    alice.send(ClientMsg::KillAll { id: 0, session: "pair".into() }).await;
    timeout(WAIT, ending.reached.notified()).await.expect("the end never stopped before sending");
    let asked =
        ClientMsg::Handover { id: 1, successor: successor_of(&build("bbbbbbbbbbbb")), force: false, check: false };
    let handing = tokio::spawn(async move { asker.ask(asked).await });
    timeout(WAIT, until_claimed(&mut owner)).await.expect("the hand-over was never claimed");
    ending.let_go();
    // Its answer: `Done`, which a reply passes over, or why it was refused.
    let answered = loop {
        match alice.next().await {
            ServerMsg::Done { .. } => break Ok(()),
            ServerMsg::Error { message, .. } => break Err(message),
            _ => {}
        }
    };
    assert_eq!(answered, Ok(()), "every terminal ended, none refused half way");
    assert!(matches!(timeout(WAIT, handing).await.unwrap().unwrap(), ServerMsg::HandoverOk { .. }));
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let _bob = Client::connect(&new).await;
    for number in [1, 2] {
        assert_eq!(written_ender(&home.0, "pair", number).await, test_on_this_machine(), "pair/{number}");
    }
}

#[tokio::test]
async fn a_crash_while_a_program_ends_keeps_who_ended_it_from_its_record() {
    let home = Scratch::new();
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&d).await;
    alice.create("pair", &["/bin/sh", "-c", STUBBORN]).await;
    alice.attach("pair/1").await;
    alice.until_screen_shows("ready-2").await;
    alice.send(ClientMsg::Kill { id: 0, terminal: "pair/1".into() }).await;
    assert_eq!(Some(recorded_ender(&home.0).await), test_on_this_machine());
    // A crash (no hand-over) while it ends; the next daemon names who
    // ended it, from the record alone.
    d.stop_writing();
    drop(alice);
    drop(d);
    let next = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let _bob = Client::connect(&next).await;
    assert_eq!(written_ender(&home.0, "pair", 1).await, test_on_this_machine());
}

#[tokio::test]
async fn an_end_sent_on_a_connection_that_broke_names_nobody_if_its_program_runs_on() {
    let home = Scratch::new();
    let real = home.0.join("real.sock");
    let holder = standalone_holder(&real, "aaaaaaaaaaaa");
    // Long enough to reach the holder again before it kills the program
    // (a grace to terminate, then one to kill), short enough to end it in
    // the test's wait.
    holder.set_kill_grace(Duration::from_secs(5));
    start_in_holder(&real, "work", STUBBORN, "ready-2").await;
    std::fs::create_dir_all(home.0.join("holders")).unwrap();
    let proxy = Proxy::start(&home.0.join("holders").join("in-process-proxy.sock"), real);
    let d = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut bob = Client::connect(&d).await;
    bob.status_until(all_answering).await;
    bob.send(ClientMsg::Kill { id: 0, terminal: "work".into() }).await;
    recorded_ender(&home.0).await;
    // Reached again while the program still runs: the end may never have
    // reached it, so nobody is named, in the record too.
    proxy.cut();
    proxy.until_accepted(2).await;
    bob.status_until(all_answering).await;
    eventually(WAIT, async || {
        let records = state::load_terminals(&home.0).unwrap().value().unwrap().0.records;
        holds(records.iter().all(|r| r.ending_by.is_none()))
    })
    .await
    .unwrap_or_else(|()| panic!("the record still names who ended it"));
    bob.end("work").await;
    assert_eq!(written_ender(&home.0, "work", 1).await, test_on_this_machine(), "bob's end, sent and reached");
    proxy.task.abort();
}

/// A lost terminal that was kept, kept no more: it leaves the list, its
/// removal naming who took the keep away.
#[tokio::test]
async fn a_lost_kept_terminal_kept_no_more_is_removed_naming_who_did_it() {
    let home = Scratch::new();
    let old = daemon(&home.0, build("aaaaaaaaaaaa")).await;
    let mut alice = Client::connect(&old).await;
    create_kept(&mut alice, "work").await;
    let Some(silent) = Silent::after_a_crash_with_no_records(&home.0, &mut alice).await else { return };
    let new = daemon(&home.0, build("bbbbbbbbbbbb")).await;
    let mut bob = Client::connect(&new).await;
    silent.dies();
    listed_once_back(&mut bob).await;
    let mut watching = Asker::on(&new, Grant::Machine).await;
    watching.ask(ClientMsg::Subscribe { id: 1, session: None, after: None }).await;
    bob.send(ClientMsg::Keep { id: 0, terminal: "work".into(), keep: false }).await;
    let by = loop {
        if let Told::Message { msg: ServerMsg::Event { change: Change::TerminalRemoved { by, .. }, .. }, .. } =
            watching.told().await
        {
            break by;
        }
    };
    assert!(by.is_some_and(|p| p.name == "test" && p.you), "its removal names who took the keep away");
}

/// Until `owner`'s daemon refuses what it refuses once a hand-over is
/// claimed: a pin of a folder that isn't there, refused for that until
/// then. (Connected before: a new connection may wait for what an end
/// holds.)
async fn until_claimed(owner: &mut Asker) {
    for id in 1.. {
        let edit = PinEdit::Pin { pin: id, path: "/no/such/folder".into(), before: None };
        let ServerMsg::Error { message, .. } = owner.ask(ClientMsg::EditPins { id, edit }).await else {
            panic!("a pin of no folder was taken")
        };
        if message.contains("restarting") {
            return;
        }
    }
}
