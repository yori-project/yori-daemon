//! The events' tests: listings and their changes, snapshots and resuming,
//! each subscriber's numbering and queue, personalised listings, and the
//! log sealed and carried on across a handover.

use super::*;
use crate::grant::Grant;
use crate::terminal::Person;
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio::sync::Notify;
use yori_proto::{
    Change, KEPT_EVENTS, Member, Pins, Resume, Role, SessionInfo, Structure, TerminalInfo, TerminalState,
};

fn info(id: u64, number: u32) -> TerminalInfo {
    TerminalInfo {
        id,
        number,
        name: None,
        command: "sh".into(),
        folder: None,
        title: None,
        cols: 80,
        rows: 24,
        state: TerminalState::Running,
        approximate: false,
        cap_hit: false,
        keep: false,
        program: None,
        started_by: None,
        agent: None,
        parent: None,
        conversation: None,
        ports: Vec::new(),
        mic_ready: false,
    }
}

fn facts(id: u64, number: u32) -> TerminalFacts {
    TerminalFacts {
        info: info(id, number),
        watching: vec![],
        driving: vec![],
        starter: None,
        seen: BTreeMap::new(),
        ports: Vec::new(),
    }
}

/// Terminal 100 (number 1), as `edit` changes it.
fn edited(edit: impl FnOnce(&mut TerminalInfo)) -> TerminalFacts {
    let mut f = facts(100, 1);
    edit(&mut f.info);
    f
}

fn shape(id: u64, terminals: &[u64], members: &[u64]) -> Shape {
    Shape {
        id,
        name: format!("s{id}"),
        created: id,
        members: members
            .iter()
            .map(|m| Member { id: *m, name: format!("m{m}"), fingerprint: None, role: Role::Editor })
            .collect(),
        persons: members.iter().map(|m| (*m, Person::Connection(*m))).collect(),
        terminals: terminals.to_vec(),
        structure: Structure::default(),
        shared: false,
    }
}

/// Everything queued for `conn`.
fn drain(events: &Events, conn: u64, wake: &Arc<Notify>) -> Vec<(u64, Change)> {
    let mut all = Vec::new();
    while let Next::Events(batch) = events.next(conn, wake) {
        all.extend(batch);
    }
    all
}

#[test]
fn whether_a_session_is_shared_is_one_event() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let owner = Subscriber {
        id: 1,
        grant: Grant::Machine,
        person: Person::Owner,
        device: None,
        reads_ports: true,
        reads_mic: true,
    };
    let (now, _) = e.subscribe_as(owner, None, None);
    let (_, at) = e.now();
    e.session(Shape { shared: true, ..shape(10, &[100], &[]) });
    assert_eq!(drain(&e, 1, &now), [(at + 1, Change::Shared { session: 10, shared: true })]);
}

#[test]
fn a_persons_seen_turn_is_told_only_to_their_subscriptions_and_the_owners_seqs_have_no_gap() {
    let e = Events::new();
    let agent = yori_proto::AgentInfo {
        state: yori_proto::AgentState::Done,
        needs: None,
        app: None,
        title: None,
        msg: None,
        progress: None,
        turn: 2,
        since: 0,
        seen: 0,
        asked_at: None,
        moved_since_asked: false,
    };
    let kai = Person::Key([7; 32]);
    let with = |seen: &[(Person, u64)]| TerminalFacts {
        seen: seen.iter().copied().collect(),
        ..edited(|i| i.agent = Some(agent.clone()))
    };
    e.terminal(10, with(&[]));
    e.session(shape(10, &[100], &[]));
    let member = |id| Subscriber {
        id,
        grant: Grant::sessions([(10, Role::Editor)]),
        person: kai,
        device: None,
        reads_ports: true,
        reads_mic: true,
    };
    let (alice, _) = e.subscribe(1, Grant::Machine, None, None);
    let (desk, _) = e.subscribe(2, Grant::Machine, None, None);
    let (kais, _) = e.subscribe_as(member(3), None, None);
    let (other, _) = e.subscribe_as(Subscriber { person: Person::Key([9; 32]), ..member(4) }, None, None);
    let seen_by = |batch: &[(u64, Change)]| -> Vec<(u64, u64)> {
        batch
            .iter()
            .filter_map(|(seq, c)| match c {
                Change::Terminal { terminal, .. } => terminal.agent.as_ref().map(|a| (*seq, a.seen)),
                _ => None,
            })
            .collect()
    };
    // The owners see it: both their subscriptions, the next seq; the
    // members nothing at all.
    let (_, at) = e.now();
    e.terminal(10, with(&[(Person::Owner, 2)]));
    assert_eq!(seen_by(&drain(&e, 1, &alice)), [(at + 1, 2)]);
    assert_eq!(seen_by(&drain(&e, 2, &desk)), [(at + 1, 2)]);
    assert_eq!(drain(&e, 3, &kais), []);
    assert_eq!(drain(&e, 4, &other), []);
    // Kai sees it: only his, numbered his own way.
    e.terminal(10, with(&[(Person::Owner, 2), (kai, 1)]));
    assert_eq!(seen_by(&drain(&e, 3, &kais)), [(1, 1)]);
    assert_eq!(drain(&e, 4, &other), []);
    assert_eq!(drain(&e, 1, &alice), []);
    // Another change of its listing tells each their own.
    e.terminal(
        10,
        TerminalFacts {
            info: TerminalInfo { title: Some("t".into()), ..with(&[]).info },
            ..with(&[(Person::Owner, 2), (kai, 1)])
        },
    );
    assert_eq!(seen_by(&drain(&e, 1, &alice)), [(at + 2, 2)]);
    assert_eq!(seen_by(&drain(&e, 3, &kais)), [(2, 1)]);
    assert_eq!(seen_by(&drain(&e, 4, &other)), [(1, 0)]);
    // An owner resuming from before is told it, as any event kept.
    let (_, begun) = e.subscribe(5, Grant::Machine, None, Some(Resume { epoch: e.now().0, seq: at }));
    assert!(matches!(begun, Begun::Resumed { .. }), "{begun:?}");
}

#[test]
fn a_session_is_listed_from_its_first_terminal_and_every_change_is_one_event() {
    let e = Events::new();
    let (wake, begun) = e.subscribe(1, Grant::Machine, None, None);
    assert!(matches!(begun, Begun::Snapshot { seq: 0, ref sessions, .. } if sessions.is_empty()));
    e.session(shape(10, &[], &[]));
    assert_eq!(e.now().1, 0, "an empty session isn't listed");
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    e.session(shape(10, &[100], &[7]));
    e.terminal(10, TerminalFacts { watching: vec![7], driving: vec![7], ..facts(100, 1) });
    e.terminal(10, TerminalFacts { watching: vec![7], driving: vec![7], ..facts(100, 1) });
    let changes: Vec<Change> = drain(&e, 1, &wake).into_iter().map(|(_, c)| c).collect();
    assert!(matches!(&changes[0], Change::SessionAdded(s) if s.terminals.len() == 1));
    assert!(matches!(&changes[1], Change::Member { member, .. } if member.watching.is_empty()));
    // Watching and driving are the member's: one change, and a repeat is none.
    assert_eq!(changes.len(), 3, "{changes:?}");
    assert!(
        matches!(&changes[2], Change::Member { member, .. } if member.driving == [100] && member.watching == [100])
    );
    // A terminal ends: its state, then it leaves, then its removal and the session's.
    e.terminal(10, edited(|i| i.state = TerminalState::Exited { code: Some(3), ended_by: None }));
    e.session_gone(10);
    let changes: Vec<Change> = drain(&e, 1, &wake).into_iter().map(|(_, c)| c).collect();
    assert!(
        matches!(&changes[0], Change::Terminal { terminal, .. } if terminal.state == TerminalState::Exited { code: Some(3), ended_by: None })
    );
    assert!(matches!(&changes[1], Change::Member { member, .. } if member.driving.is_empty()));
    // Its terminal's removal is told before the session's.
    assert_eq!(changes[2], Change::TerminalRemoved { session: 10, terminal: 100, by: None });
    assert_eq!(changes[3], Change::SessionRemoved { session: 10 });
    assert_eq!(e.now().1, 7, "seq counts every event");
}

/// Who started a terminal is `you` to their own person
/// only, and how long its agent's state has held is counted by the
/// clock as each listing is sent, in a snapshot and in an event, kept
/// for resuming as when it began.
#[test]
fn the_starter_is_you_only_to_their_person_and_since_is_counted_as_it_is_sent() {
    let e = Events::new();
    let began = crate::identity::now() - 30;
    let agent = yori_proto::AgentInfo {
        state: yori_proto::AgentState::Working,
        needs: None,
        app: None,
        title: None,
        msg: None,
        progress: None,
        turn: 0,
        since: began,
        seen: 0,
        asked_at: None,
        moved_since_asked: false,
    };
    let starter = yori_proto::Person { name: "alice".into(), fingerprint: None, you: false, this_device: false };
    let listed = |agent: Option<yori_proto::AgentInfo>| TerminalFacts {
        starter: Some(Person::Owner),
        ..edited(|i| {
            i.started_by = Some(starter.clone());
            i.agent = agent;
        })
    };
    e.terminal(10, listed(Some(agent.clone())));
    e.session(shape(10, &[100], &[7]));
    let told = |sessions: &[SessionInfo]| {
        let t = &sessions[0].terminals[0];
        (t.started_by.as_ref().map(|p| p.you), t.agent.as_ref().map(|a| a.since))
    };
    let in_range = |since: Option<u64>| since.is_some_and(|s| (30..=40).contains(&s));
    let Begun::Snapshot { sessions, .. } = e.subscribe(1, Grant::Machine, None, None).1 else { panic!() };
    let (you, since) = told(&sessions);
    assert_eq!(you, Some(true), "an owner of the machine: the owners started it");
    assert!(in_range(since), "{since:?}");
    let grants = crate::grant::SessionGrants::default();
    grants.give(10, Role::Editor);
    let (wake, begun) = e.subscribe(7, Grant::Sessions(grants), None, None);
    let Begun::Snapshot { sessions, .. } = begun else { panic!() };
    assert_eq!(told(&sessions).0, Some(false), "a member: someone else started it");
    // A change: sent so too; the log keeps when it began.
    e.terminal(10, listed(Some(yori_proto::AgentInfo { turn: 1, ..agent })));
    let changes = drain(&e, 7, &wake);
    let Some((_, Change::Terminal { terminal, .. })) = changes.last() else { panic!("{changes:?}") };
    assert_eq!(terminal.started_by.as_ref().map(|p| p.you), Some(false));
    assert!(in_range(terminal.agent.as_ref().map(|a| a.since)));
    let kept = e.log().kept.back().cloned();
    let Some((_, Change::Terminal { terminal, .. })) = kept else { panic!() };
    assert_eq!(terminal.agent.map(|a| a.since), Some(began));
}

#[test]
fn a_session_grant_hears_only_of_its_sessions_and_of_one_given_later_whole() {
    let e = Events::new();
    let grant = Grant::sessions([(10, Role::Viewer)]);
    let (wake, _) = e.subscribe(1, grant.clone(), None, None);
    for (id, t) in [(10, 100), (20, 200)] {
        e.terminal(id, facts(t, 1));
        e.session(shape(id, &[t], &[]));
    }
    let got = drain(&e, 1, &wake);
    assert_eq!(got.len(), 1);
    assert!(matches!(&got[0].1, Change::SessionAdded(s) if s.id == 10));
    // Its grant gives it 20 now: the next change there brings it whole.
    let Grant::Sessions(g) = &grant else { unreachable!() };
    g.give(20, Role::Viewer);
    e.session(shape(20, &[200], &[5]));
    let got = drain(&e, 1, &wake);
    assert!(matches!(&got[..], [(_, Change::SessionAdded(s))] if s.id == 20 && s.members.len() == 1), "{got:?}");
}

#[test]
fn resuming_gets_the_kept_events_after_a_seq_and_missed_once_they_are_gone() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    e.settle();
    let (epoch, from) = e.now();
    for n in 1..=5u16 {
        e.terminal(10, edited(|i| i.cols = 80 + n));
    }
    let (wake, begun) = e.subscribe(1, Grant::Machine, None, Some(Resume { epoch, seq: from }));
    assert_eq!(begun, Begun::Resumed { seq: from + 5 });
    let seqs: Vec<u64> = drain(&e, 1, &wake).iter().map(|(s, _)| *s).collect();
    assert_eq!(seqs, (from + 1..=from + 5).collect::<Vec<_>>());
    // Another epoch, a seq from before the daemon settled, or one ahead: missed.
    for after in
        [Resume { epoch: epoch ^ 1, seq: from }, Resume { epoch, seq: from - 1 }, Resume { epoch, seq: from + 9 }]
    {
        let (_, begun) = e.subscribe(2, Grant::Machine, None, Some(after));
        assert!(matches!(begun, Begun::Snapshot { missed: true, .. }), "{after:?}");
    }
    // Once more than are kept have happened, the oldest can't be resumed from.
    for n in 0..KEPT_EVENTS as u16 {
        e.terminal(10, edited(|i| i.rows = 1 + n % 7 + (n % 2) * 10));
    }
    let (_, begun) = e.subscribe(3, Grant::Machine, None, Some(Resume { epoch, seq: from }));
    assert!(matches!(begun, Begun::Snapshot { missed: true, .. }));
    let (_, now) = e.now();
    let (_, begun) = e.subscribe(3, Grant::Machine, None, Some(Resume { epoch, seq: now - KEPT_EVENTS as u64 }));
    assert!(matches!(begun, Begun::Resumed { .. }));
}

#[test]
fn a_subscriber_whose_queue_overflows_is_sent_missed_and_a_fresh_snapshot() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (wake, _) = e.subscribe(1, Grant::Machine, None, None);
    for n in 0..=KEPT_EVENTS as u16 {
        e.terminal(10, edited(|i| i.cols = 100 + n % 2 + 2 * (n % 3)));
    }
    match e.next(1, &wake) {
        Next::Missed { seq, sessions, .. } => {
            assert_eq!(seq, e.now().1);
            assert_eq!(sessions.len(), 1);
        }
        other => panic!("expected Missed, got {other:?}"),
    }
    assert_eq!(e.next(1, &wake), Next::Wait, "nothing from before the fresh snapshot");
    e.terminal(10, edited(|i| i.title = Some("t".into())));
    assert!(matches!(e.next(1, &wake), Next::Events(v) if v.len() == 1));
    // A replaced subscription's sender stops.
    let (_, _) = e.subscribe(1, Grant::Machine, None, None);
    assert_eq!(e.next(1, &wake), Next::Gone);
}

#[test]
fn carrying_on_keeps_the_epoch_and_never_resumes_from_before() {
    let e = Events::new();
    e.carry_on(77, 500);
    assert_eq!(e.now(), (77, 501));
    e.settle();
    let (_, begun) = e.subscribe(1, Grant::Machine, None, Some(Resume { epoch: 77, seq: 500 }));
    assert!(matches!(begun, Begun::Snapshot { missed: true, epoch: 77, seq: 501, .. }));
    let (_, begun) = e.subscribe(1, Grant::Machine, None, Some(Resume { epoch: 77, seq: 501 }));
    assert_eq!(begun, Begun::Resumed { seq: 501 });
}

#[test]
fn a_sealed_log_numbers_and_sends_nothing_past_the_seq_a_handover_took() {
    let old = Events::new();
    old.terminal(10, facts(100, 1));
    old.session(shape(10, &[100], &[]));
    let (wake, _) = old.subscribe(1, Grant::Machine, None, None);
    let (epoch, sealed) = old.seal();
    // The old daemon carries on changing until it exits.
    for n in 1..=20u16 {
        old.terminal(10, edited(|i| i.cols = 80 + n));
    }
    let seen = drain(&old, 1, &wake);
    let last = seen.last().map_or(0, |(s, _)| *s);
    assert!(last <= sealed, "sent seq {last} past the sealed {sealed}");
    assert_eq!(old.now().1, sealed);
    // The next daemon carries on from the sealed seq, makes as many
    // changes, and a client resuming from the last it saw is told it
    // missed them: never resumed onto the next daemon's history.
    let new = Events::new();
    new.carry_on(epoch, sealed);
    new.terminal(10, facts(100, 1));
    new.session(shape(10, &[100], &[]));
    new.settle();
    for n in 1..=20u16 {
        new.terminal(10, edited(|i| i.rows = 24 + n));
    }
    let (_, begun) = new.subscribe(2, Grant::Machine, None, Some(Resume { epoch, seq: last }));
    assert!(matches!(begun, Begun::Snapshot { missed: true, .. }), "{begun:?}");
}

#[test]
fn a_handover_that_fails_unseals_and_tells_every_subscriber_it_missed_what_changed() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (wake, _) = e.subscribe(1, Grant::Machine, None, None);
    let (epoch, sealed) = e.seal();
    e.terminal(10, edited(|i| i.cols = 90));
    e.terminal(10, edited(|i| i.cols = 91));
    assert_eq!(e.next(1, &wake), Next::Wait);
    e.unseal();
    // Each change took its seq, and none is sent: a fresh snapshot is.
    assert_eq!(e.now(), (epoch, sealed + 2));
    match e.next(1, &wake) {
        Next::Missed { epoch: same, seq, sessions, .. } => {
            assert_eq!((same, seq), (epoch, sealed + 2));
            assert_eq!(sessions[0].terminals[0].cols, 91);
        }
        other => panic!("expected Missed, got {other:?}"),
    }
    let (_, begun) = e.subscribe(2, Grant::Machine, None, Some(Resume { epoch, seq: sealed }));
    assert!(matches!(begun, Begun::Snapshot { missed: true, .. }), "{begun:?}");
}

#[test]
fn a_session_grant_that_resumes_is_sent_a_snapshot_with_what_it_was_granted_since() {
    let e = Events::new();
    for (id, t) in [(10, 100), (20, 200)] {
        e.terminal(id, facts(t, 1));
        e.session(shape(id, &[t], &[]));
    }
    let grant = Grant::sessions([(10, Role::Viewer)]);
    let (_, _) = e.subscribe(1, grant.clone(), None, None);
    let (epoch, seq) = e.now();
    e.unsubscribe(1);
    let Grant::Sessions(g) = &grant else { unreachable!() };
    g.give(20, Role::Viewer);
    e.session(shape(20, &[200], &[5]));
    let (_, begun) = e.subscribe(1, grant, None, Some(Resume { epoch, seq }));
    let Begun::Snapshot { missed: true, sessions, .. } = begun else { panic!("{begun:?}") };
    assert_eq!(sessions.iter().map(|s| s.id).collect::<Vec<_>>(), [10, 20]);
}

#[test]
fn delivery_says_how_far_a_subscriber_has_been_sent() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    assert!(e.delivery(1).is_none(), "not subscribed");
    let (wake, _) = e.subscribe(1, Grant::Machine, None, None);
    let at = e.now().1;
    assert_eq!(e.delivery(1).unwrap().0, 0, "its answer is still being sent");
    assert_eq!(e.next(1, &wake), Next::Wait);
    assert_eq!(e.delivery(1).unwrap().0, at, "nothing queued: all of it");
    let seq = e.terminal(10, edited(|i| i.cols = 99));
    assert_eq!(e.delivery(1).unwrap().0, at, "queued, not sent");
    assert!(matches!(e.next(1, &wake), Next::Events(_)));
    assert_eq!(e.delivery(1).unwrap().0, at, "being sent");
    assert_eq!(e.next(1, &wake), Next::Wait);
    assert_eq!(e.delivery(1).unwrap().0, seq);
}

#[test]
fn a_resumed_subscriber_has_been_sent_only_as_far_as_the_batches_it_was_given() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (epoch, from) = e.now();
    for n in 0..200u16 {
        e.terminal(10, edited(|i| i.cols = 60 + n % 2));
    }
    let (wake, begun) = e.subscribe(1, Grant::Machine, None, Some(Resume { epoch, seq: from }));
    assert_eq!(begun, Begun::Resumed { seq: from + 200 });
    assert_eq!(e.delivery(1).unwrap().0, from, "only its answer is on its way");
    let Next::Events(batch) = e.next(1, &wake) else { panic!("no batch") };
    let last = batch.last().unwrap().0;
    assert_eq!(last, from + BATCH as u64);
    assert_eq!(e.delivery(1).unwrap().0, from, "its first batch is being sent, the rest only queued");
    assert!(matches!(e.next(1, &wake), Next::Events(_)));
    assert_eq!(e.delivery(1).unwrap().0, last);
}

#[test]
fn a_seq_resumes_only_the_kind_of_subscription_it_was_given_to() {
    let e = Events::new();
    for (id, t) in [(10, 100), (20, 200)] {
        e.terminal(id, facts(t, 1));
        e.session(shape(id, &[t], &[]));
    }
    let (epoch, seq) = e.now();
    // A subscription of session 10 is told an epoch of its own.
    let Begun::Snapshot { epoch: ten, .. } = e.subscribe(1, Grant::Machine, Some(10), None).1 else { panic!() };
    let Begun::Snapshot { epoch: twenty, .. } = e.subscribe(2, Grant::Machine, Some(20), None).1 else { panic!() };
    assert!(ten != epoch && twenty != epoch && ten != twenty, "{epoch:x} {ten:x} {twenty:x}");
    // On any connection, its seq resumes a subscription of session 10
    // and nothing else; the daemon's resumes only an unfiltered one.
    let resumes = |conn, only, epoch| {
        let (_, begun) = e.subscribe(conn, Grant::Machine, only, Some(Resume { epoch, seq }));
        matches!(begun, Begun::Resumed { .. })
    };
    assert!(resumes(3, Some(10), ten));
    assert!(!resumes(4, None, ten), "an unfiltered subscription resumed from session 10's seq");
    assert!(!resumes(5, Some(20), ten), "session 20 resumed from session 10's seq");
    assert!(!resumes(6, Some(10), epoch));
    assert!(resumes(7, None, epoch));
}

#[test]
fn a_terminal_that_changes_while_sealed_is_listed_only_past_the_sealed_seq() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (wake, _) = e.subscribe(1, Grant::Machine, None, None);
    assert_eq!(e.next(1, &wake), Next::Wait);
    let (_, sealed) = e.seal();
    let at = e.terminal(10, edited(|i| i.state = TerminalState::Exited { code: Some(0), ended_by: None }));
    assert!(at > sealed, "its change is listed at {at}, which the sealed {sealed} doesn't reach");
    assert!(e.delivery(1).unwrap().0 < at, "nobody has been sent it while sealed");
    e.unseal();
    assert!(matches!(e.next(1, &wake), Next::Missed { seq, .. } if seq == at));
    assert_eq!(e.next(1, &wake), Next::Wait);
    assert_eq!(e.delivery(1).unwrap().0, at);
}

#[test]
fn a_seal_keeps_nothing_however_much_changes_and_every_change_takes_its_seq() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (wake, _) = e.subscribe(1, Grant::Machine, None, None);
    assert_eq!(e.next(1, &wake), Next::Wait);
    let (epoch, sealed) = e.seal();
    let mut at = sealed;
    for n in 0..3 * KEPT_EVENTS as u16 {
        at = e.terminal(10, edited(|i| i.cols = 60 + n % 2));
    }
    assert!(e.log().kept.len() <= KEPT_EVENTS);
    assert_eq!(at, sealed + 3 * KEPT_EVENTS as u64);
    e.unseal();
    assert_eq!(e.now(), (epoch, at));
    match e.next(1, &wake) {
        Next::Missed { seq, sessions, .. } => assert_eq!((seq, sessions.len()), (at, 1)),
        other => panic!("expected Missed, got {other:?}"),
    }
    assert_eq!(e.delivery(1).unwrap().0, sealed, "its fresh snapshot is on its way");
    assert_eq!(e.next(1, &wake), Next::Wait);
    assert_eq!(e.delivery(1).unwrap().0, at);
    let (_, begun) = e.subscribe(2, Grant::Machine, None, Some(Resume { epoch, seq: sealed }));
    assert!(matches!(begun, Begun::Snapshot { missed: true, .. }), "{begun:?}");
}

#[test]
fn a_handover_that_fails_after_writing_carries_on_in_a_new_epoch() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (wake, _) = e.subscribe(1, Grant::Machine, None, None);
    assert_eq!(e.next(1, &wake), Next::Wait);
    let (epoch, sealed) = e.seal();
    let at = e.terminal(10, edited(|i| i.cols = 90));
    e.unseal_in_new_epoch();
    let (now, seq) = e.now();
    assert_ne!(now, epoch, "a daemon starting from what was written carries on in {epoch}");
    assert_eq!(seq, at);
    assert!(matches!(e.next(1, &wake), Next::Missed { epoch: new, .. } if new == now));
    let (_, begun) = e.subscribe(2, Grant::Machine, None, Some(Resume { epoch, seq: sealed }));
    assert!(matches!(begun, Begun::Snapshot { missed: true, .. }), "{begun:?}");
}

/// What subscriber `conn` lists once it has taken everything it is
/// sent, starting from `had` (what it had when it subscribed, if it
/// resumed) and how it began.
fn listed_after(e: &Events, conn: u64, wake: &Arc<Notify>, had: Vec<SessionInfo>, begun: Begun) -> Vec<SessionInfo> {
    let mut listing = match begun {
        Begun::Resumed { .. } => had,
        Begun::Snapshot { sessions, .. } => sessions,
    };
    loop {
        match e.next(conn, wake) {
            Next::Events(batch) => batch.iter().for_each(|(_, c)| c.apply(&mut listing)),
            Next::Missed { sessions, .. } => listing = sessions,
            Next::Access | Next::History(_) => {}
            Next::Wait | Next::Gone => return listing,
        }
    }
}

#[test]
fn a_resume_during_a_seal_ends_where_a_fresh_snapshot_is_once_unsealed() {
    let e = Events::new();
    for (id, t) in [(10, 100), (20, 200)] {
        e.terminal(id, facts(t, 1));
        e.session(shape(id, &[t], &[]));
    }
    let (epoch, from) = e.now();
    let Begun::Snapshot { sessions: had, .. } = e.subscribe(1, Grant::Machine, None, None).1 else { panic!() };
    e.unsubscribe(1);
    // Sealed; session 20's terminal ends and the session goes; then a
    // client resumes from where it was before.
    e.seal();
    e.terminal(
        20,
        TerminalFacts {
            info: TerminalInfo { state: TerminalState::Exited { code: None, ended_by: None }, ..info(200, 1) },
            watching: vec![],
            driving: vec![],
            starter: None,
            seen: BTreeMap::new(),
            ports: Vec::new(),
        },
    );
    e.session_gone(20);
    let (wake, begun) = e.subscribe(2, Grant::Machine, None, Some(Resume { epoch, seq: from }));
    e.unseal();
    let listing = listed_after(&e, 2, &wake, had, begun);
    let Begun::Snapshot { sessions: fresh, .. } = e.subscribe(3, Grant::Machine, None, None).1 else { panic!() };
    assert_eq!(listing, fresh, "it still lists a session that went while sealed");
}

#[tokio::test(flavor = "current_thread")]
async fn a_channel_waiting_while_sealed_is_let_go_by_unsealing_whatever_its_subscription_sees() {
    let e = Events::new();
    for (id, t) in [(10, 100), (20, 200)] {
        e.terminal(id, facts(t, 1));
        e.session(shape(id, &[t], &[]));
    }
    // Its subscription is of session 10 only; its channel watches 200,
    // in session 20, which ends while sealed.
    let (wake, _) = e.subscribe(1, Grant::Machine, Some(10), None);
    assert_eq!(e.next(1, &wake), Next::Wait);
    e.seal();
    let at = e.terminal(
        20,
        TerminalFacts {
            info: TerminalInfo { state: TerminalState::Exited { code: None, ended_by: None }, ..info(200, 1) },
            watching: vec![],
            driving: vec![],
            starter: None,
            seen: BTreeMap::new(),
            ports: Vec::new(),
        },
    );
    let waiting = tokio::spawn({
        let e = e.clone();
        async move { listed_first(&e, 1, at).await }
    });
    // It has looked and waits for its subscription to get further.
    tokio::task::yield_now().await;
    assert!(!waiting.is_finished(), "it didn't wait while sealed");
    e.unseal();
    // Its sender, which looks only when woken.
    let short = std::time::Duration::from_millis(200);
    if tokio::time::timeout(short, wake.notified()).await.is_ok() {
        while !matches!(e.next(1, &wake), Next::Wait) {}
    }
    let let_go = tokio::time::timeout(std::time::Duration::from_secs(30), waiting).await;
    assert!(let_go.is_ok(), "a channel still waits for seq {at} after the seal ended");
}

#[test]
fn the_pins_go_only_to_an_owner_of_the_machine_watching_every_session_and_a_structure_to_its_viewers() {
    use yori_proto::{Part, Pin, Pinned, Tab};
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (owner, begun) = e.subscribe(1, Grant::Machine, None, None);
    assert!(matches!(begun, Begun::Snapshot { pins: Some(ref p), .. } if *p == Pins::default()));
    let (one, begun) = e.subscribe(2, Grant::Machine, Some(10), None);
    assert!(matches!(begun, Begun::Snapshot { pins: None, .. }), "a subscription of one session: no pins");
    let (member, begun) = e.subscribe(3, Grant::sessions([(10, Role::Viewer)]), None, None);
    assert!(matches!(begun, Begun::Snapshot { pins: None, .. }), "a member: no pins");
    let pins =
        Pins { pinned: vec![Pinned::Pin(Pin { id: 1, path: "/src/api".into() })], read_only: None, kept_unseen: 0 };
    e.pins(pins.clone());
    e.pins(pins.clone());
    assert_eq!(drain(&e, 1, &owner).into_iter().map(|(_, c)| c).collect::<Vec<_>>(), [Change::Pins(pins)]);
    assert!(drain(&e, 2, &one).is_empty());
    assert!(drain(&e, 3, &member).is_empty());
    // A session's structure changing is an event to whoever sees it.
    let tabs = vec![Tab { id: 5, parts: vec![Part::Pane { id: 6, terminal: 100 }] }];
    let structure = Structure { tabs, read_only: None, kept_unseen: 0 };
    e.session(Shape { structure: structure.clone(), ..shape(10, &[100], &[]) });
    let told = Change::Structure { session: 10, structure };
    for (conn, wake) in [(1, &owner), (2, &one), (3, &member)] {
        assert_eq!(drain(&e, conn, wake).into_iter().map(|(_, c)| c).collect::<Vec<_>>(), std::slice::from_ref(&told));
    }
}

#[test]
fn the_machines_changing_goes_to_every_owner_of_the_machine_and_to_no_member() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (owner, _) = e.subscribe(1, Grant::Machine, None, None);
    let (one, _) = e.subscribe(2, Grant::Machine, Some(10), None);
    let (member, _) = e.subscribe(3, Grant::sessions([(10, Role::Editor)]), None, None);
    e.machines();
    for (conn, wake) in [(1, &owner), (2, &one)] {
        assert_eq!(drain(&e, conn, wake).into_iter().map(|(_, c)| c).collect::<Vec<_>>(), [Change::Machines]);
    }
    assert!(drain(&e, 3, &member).is_empty(), "a member is never told of this home's machines");
    // Kept for resuming, as any event of the daemon's numbering is.
    let seq = e.log().seq;
    assert!(e.log().kept.iter().any(|(s, c)| *s == seq && *c == Change::Machines));
}

/// Every history entry `conn` is sent next, if what comes next is them.
fn history_sent(e: &Events, conn: u64, wake: &Arc<Notify>) -> Vec<u64> {
    let mut sent = Vec::new();
    loop {
        match e.next(conn, wake) {
            Next::History(batch) => sent.extend(batch.iter().map(|(s, e)| s * 100 + e.number)),
            Next::Wait | Next::Gone => return sent,
            _ => {}
        }
    }
}

#[test]
fn a_history_entry_goes_unnumbered_to_owners_of_its_session_and_to_no_member() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (owner, _) = e.subscribe(1, Grant::Machine, None, None);
    let (other, _) = e.subscribe(2, Grant::Machine, Some(11), None);
    let (member, _) = e.subscribe(3, Grant::sessions([(10, Role::Editor)]), None, None);
    let seq = e.now().1;
    let entry = |number| yori_proto::HistoryEntry { number, at: 0, what: yori_proto::Happened::SessionEnded };
    e.history(10, entry(1));
    e.history(10, entry(2));
    assert_eq!(history_sent(&e, 1, &owner), [1001, 1002]);
    for (conn, wake) in [(2, &other), (3, &member)] {
        assert!(history_sent(&e, conn, wake).is_empty(), "connection {conn} was sent it");
    }
    assert_eq!(e.now().1, seq, "no seq taken, nothing kept for resuming");
    // One that falls too far behind is sent a fresh snapshot instead,
    // and none of the entries it was owed after it.
    for n in 0..=KEPT_EVENTS as u64 {
        e.history(10, entry(n));
    }
    assert!(matches!(e.next(1, &owner), Next::Missed { .. }));
    assert!(history_sent(&e, 1, &owner).is_empty(), "nothing from before its snapshot");
}

/// A `Subscribe` replaces the subscription, and what it hadn't been
/// sent of the history goes with it: the snapshot answering it is when
/// its client reads the history again (protocol.md, Session history).
#[test]
fn a_history_entry_not_yet_sent_goes_with_the_subscription_a_subscribe_replaces() {
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (first, _) = e.subscribe(1, Grant::Machine, None, None);
    let entry = |number| yori_proto::HistoryEntry { number, at: 0, what: yori_proto::Happened::SessionEnded };
    e.history(10, entry(1));
    let (again, begun) = e.subscribe(1, Grant::Machine, None, None);
    assert!(matches!(begun, Begun::Snapshot { .. }));
    assert_eq!(e.next(1, &first), Next::Gone);
    e.history(10, entry(2));
    assert_eq!(history_sent(&e, 1, &again), [1002], "only what came after its snapshot");
}

#[test]
fn big_structures_waiting_for_a_subscriber_or_kept_for_resuming_are_bounded_by_what_they_weigh() {
    use yori_proto::{Part, Tab};
    let e = Events::new();
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (wake, _) = e.subscribe(1, Grant::Machine, None, None);
    // 64 tabs of 16 panes: about 25 KiB weighed, changed 400 times
    // while the subscriber reads nothing.
    let big = |n: u64| Structure {
        tabs: (0..64)
            .map(|t| Tab {
                id: n << 20 | t << 8,
                parts: (0..16).map(|p| Part::Pane { id: n << 20 | t << 8 | (p + 1), terminal: 100 }).collect(),
            })
            .collect(),
        read_only: None,
        kept_unseen: 0,
    };
    for n in 1..=400 {
        e.session(Shape { structure: big(n), ..shape(10, &[100], &[]) });
    }
    assert!(matches!(e.next(1, &wake), Next::Missed { .. }), "missed well before 1024 events");
    let log = e.log();
    assert!(log.kept_bytes <= KEPT_BYTES, "{}", log.kept_bytes);
    assert!(log.kept.len() < 400, "the oldest went: {} kept", log.kept.len());
    assert_eq!(log.kept.iter().map(|(_, c)| weight(c)).sum::<usize>(), log.kept_bytes);
}

#[test]
fn a_terminals_ports_are_told_to_an_owner_of_the_machine_alone() {
    let e = Events::new();
    let port = || yori_proto::Port::at(5173, std::net::Ipv4Addr::LOCALHOST.into());
    let listening = |ports: Vec<yori_proto::Port>| TerminalFacts { ports, ..facts(100, 1) };
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[3]));
    let (alice, _) = e.subscribe(1, Grant::Machine, None, None);
    let older = Subscriber {
        id: 2,
        grant: Grant::Machine,
        person: Person::Owner,
        device: None,
        reads_ports: false,
        reads_mic: false,
    };
    let (old, _) = e.subscribe_as(older, None, None);
    let (kai, _) = e.subscribe(3, Grant::sessions([(10, Role::Editor)]), None, None);
    let (_, at) = e.now();

    e.terminal(10, listening(vec![port()]));
    let told = Change::Ports { session: 10, terminal: 100, ports: vec![port()] };
    assert_eq!(drain(&e, 1, &alice), [(at + 1, told)]);
    // An Owner's client that doesn't read them is told the terminal's
    // listing in their place, so its seqs have no gap; with the ports,
    // which it skips.
    let listing = Change::Terminal { session: 10, terminal: TerminalInfo { ports: vec![port()], ..info(100, 1) } };
    assert_eq!(drain(&e, 2, &old), [(at + 1, listing)], "a client that doesn't read ports");
    assert_eq!(drain(&e, 3, &kai), [], "a member");
    // A snapshot says them to an owner, and never to a member.
    let ports_in = |begun: Begun| match begun {
        Begun::Snapshot { sessions, .. } => sessions[0].terminals[0].ports.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(ports_in(e.subscribe(4, Grant::Machine, None, None).1), [port()]);
    assert_eq!(ports_in(e.subscribe(5, Grant::sessions([(10, Role::Editor)]), None, None).1), []);

    // Gone: told too; the same again, nothing.
    e.terminal(10, listening(Vec::new()));
    e.terminal(10, listening(Vec::new()));
    assert_eq!(drain(&e, 1, &alice), [(at + 2, Change::Ports { session: 10, terminal: 100, ports: Vec::new() })]);
    assert_eq!(drain(&e, 3, &kai), []);
}

#[test]
fn a_terminal_listed_with_ports_after_a_change_is_told_them_with_it() {
    let e = Events::new();
    let port = yori_proto::Port::at(8080, std::net::Ipv6Addr::UNSPECIFIED.into());
    e.terminal(10, facts(100, 1));
    e.session(shape(10, &[100], &[]));
    let (alice, _) = e.subscribe(1, Grant::Machine, None, None);
    let (_, at) = e.now();
    // Its listing and its ports change together: the listing says both.
    e.terminal(10, TerminalFacts { ports: vec![port.clone()], ..edited(|i| i.title = Some("dev".into())) });
    let changes = drain(&e, 1, &alice);
    let Some((_, Change::Terminal { terminal, .. })) = changes.first() else { panic!("{changes:?}") };
    assert_eq!((terminal.title.as_deref(), terminal.ports.as_slice()), (Some("dev"), &[port.clone()][..]));
    assert_eq!(changes[1], (at + 2, Change::Ports { session: 10, terminal: 100, ports: vec![port] }));
}
