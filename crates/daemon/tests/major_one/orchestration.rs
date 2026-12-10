//! Orchestration, updates and leaving a session for good in major 1: each
//! answered as legacy answers it, to an owner and to a member of either
//! role; the latest release told to an owner alone; and a member over the
//! network leaves a session for good.

use super::roles::api_with_two;
use super::*;
use yori_proto::Refusal;

/// What an agent asks of terminals, in an order whose answers don't move
/// between one major's asking and the other's: what each reads before
/// anything is typed.
const ASKS: [fn(u64) -> ClientMsg; 6] = [
    |id| ClientMsg::Caller { id },
    |id| ClientMsg::Run { id, name: None, command: vec!["cat".into()], cwd: None, outlive: false },
    |id| ClientMsg::Read { id, terminal: "api/2".into(), history: 0 },
    |id| ClientMsg::Read { id, terminal: "nowhere/1".into(), history: 0 },
    |id| ClientMsg::Send { id, terminal: "api/1".into(), text: "hi".into(), enter: true },
    |id| ClientMsg::Keys { id, terminal: "api/1".into(), keys: Vec::new() },
];

#[tokio::test]
async fn what_an_agent_asks_is_answered_in_major_1_as_in_legacy_whatever_the_role() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    for grant in [Grant::Machine, Grant::sessions([(api.id, Role::Editor)]), Grant::sessions([(api.id, Role::Viewer)])]
    {
        // The same asks in the same order on each: their ids alike.
        let mut legacy = Legacy::granted(&daemon, grant.clone()).await;
        let mut one = One::let_in(&daemon, LetIn::Granted(grant.clone()), 1 << 20).await;
        for (n, msg) in ASKS.into_iter().enumerate() {
            let answer = one.ask(msg).await;
            assert_eq!(answer, legacy.ask(msg).await, "{grant:?}, ask {n}");
        }
    }
}

#[tokio::test]
async fn a_connection_made_outside_every_terminal_is_told_so_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    assert!(matches!(kai.ask(|id| ClientMsg::Caller { id }).await, ServerMsg::Caller { caller: None, .. }));
    let run = |id| ClientMsg::Run { id, name: None, command: vec!["cat".into()], cwd: None, outlive: false };
    let refused = kai.ask(run).await;
    assert!(matches!(refused, ServerMsg::Refused { refusal: Refusal::NotInTerminal, .. }), "{refused:?}");
}

#[tokio::test]
async fn how_the_last_update_went_is_answered_in_major_1_as_in_legacy() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut legacy = Legacy::owner(&daemon).await;
    let mut one = One::owner(&daemon).await;
    let last = |id| ClientMsg::LastUpdate { id };
    let answer = one.ask(last).await;
    assert_eq!(answer, ServerMsg::LastUpdate { id: 1, update: None }, "none yet");
    assert_eq!(answer, legacy.ask(last).await);
}

/// The latest release is told to an owner of the machine at once, before
/// anything it asks is answered (none here: this daemon doesn't check),
/// and never to a member.
#[tokio::test]
async fn the_latest_release_is_told_to_an_owner_after_welcome_in_major_1_and_never_to_a_member() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    assert_eq!(kai.told().await, (0, ServerMsg::Release { latest: None }), "not told first");
    let mut member = One::let_in(&daemon, LetIn::Granted(Grant::sessions([])), 1 << 20).await;
    member.next += 1;
    let id = member.next;
    member.send(0, &ClientMsg::LastUpdate { id }).await;
    loop {
        let (_, msg) = member.told().await;
        assert!(!matches!(msg, ServerMsg::Release { .. }), "a member was told {msg:?}");
        if msg.id() == Some(id) {
            break;
        }
    }
}

#[tokio::test]
async fn a_member_over_the_network_leaves_a_session_for_good_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    // On this machine's socket there is nothing to give up, in either major.
    let leave = |id| ClientMsg::LeaveForGood { id, session: "api".into() };
    let mut here = One::owner(&daemon).await;
    let ServerMsg::Error { message, .. } = here.ask(leave).await else { panic!("left on the socket") };
    let ServerMsg::Error { message: legacy, .. } = Legacy::owner(&daemon).await.ask(leave).await else {
        panic!("left on the socket in legacy")
    };
    assert!(message.contains("no access to give up"), "{message}");
    assert_eq!(message, legacy);

    let key = DeviceKey::generate().unwrap();
    daemon.trust_member(&key.public(), "kai", api.id, Role::Editor).await.unwrap();
    let mut kai = One::let_in(&daemon, LetIn::Admitted(daemon.admit(&key.public()).unwrap()), 1 << 20).await;
    assert!(matches!(kai.ask(leave).await, ServerMsg::Done { .. }));
    assert!(daemon.admit(&key.public()).is_err(), "still let in, with no role left");
}
