//! Members and machines, trust and invites in major 1: a member of either
//! role is refused every request of the area as legacy refuses it; a
//! member is never told an owner's news; and a session untrusted, or a
//! driver lowered to viewer, reaches a member's connection in major 1.

use super::roles::refused_in_each;
use super::*;
use yori_proto::relay::{JoinedAt, MachineRelayChange, RelayAsk};
use yori_proto::{Change, Gives};

/// Every request of the area, asked on channel 0, but `Key` without a new
/// one: the machine's key is anyone's to see.
const REQUESTS: [fn(u64) -> ClientMsg; 27] = [
    |id| ClientMsg::Trust { id },
    |id| ClientMsg::TrustAdd { id, key: [9; 32], name: "laptop".into() },
    |id| ClientMsg::TrustName { id, who: "laptop".into(), name: "travel".into() },
    |id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: true },
    |id| ClientMsg::MemberRole { id, who: "kai".into(), session: "api".into(), role: Role::Viewer },
    |id| ClientMsg::Key { id, new: true },
    |id| ClientMsg::Net { id },
    |id| ClientMsg::Machines { id },
    |id| ClientMsg::MachineAdd {
        id,
        key: [9; 32],
        name: "studio".into(),
        addresses: vec!["192.0.2.7:4710".into()],
        gives: Gives::Owner,
        let_in_by: None,
    },
    |id| ClientMsg::MachineName { id, who: "studio".into(), name: "desk".into() },
    |id| ClientMsg::MachineRemove { id, who: "studio".into() },
    |id| ClientMsg::MachineSsh { id, who: "studio".into(), ssh: None },
    |id| ClientMsg::MachineReached { id, key: [9; 32], refused: None },
    |id| ClientMsg::ReachedMachine { id, key: [9; 32], kind: proto::ReachKind::GotIn },
    |id| ClientMsg::Invites { id },
    |id| ClientMsg::Invite { id, session: "api".into(), role: Role::Viewer, expires: 600 },
    |id| ClientMsg::InviteRemove { id, invite: 1 },
    |id| ClientMsg::InviteWait { id, invite: 1 },
    |id| ClientMsg::PairOpen { id },
    |id| ClientMsg::PairDial {
        id,
        address: "127.0.0.1:9".into(),
        key: None,
        fingerprint: None,
        both: false,
        name: None,
    },
    |id| ClientMsg::Nearby { id },
    |id| ClientMsg::WatchNearby { id },
    |id| ClientMsg::Relay(RelayAsk::PairOpen { id }),
    |id| ClientMsg::Relay(RelayAsk::Invite { id, session: "api".into(), role: Role::Viewer, expires: 600 }),
    |id| {
        ClientMsg::Relay(RelayAsk::MachineAdd {
            id,
            key: [9; 32],
            name: "studio".into(),
            addresses: Vec::new(),
            gives: Gives::Owner,
            relay: "relay.example.org".into(),
            let_in_by: None,
            joined_at: JoinedAt::Relay,
        })
    },
    |id| ClientMsg::Relay(RelayAsk::MachineRelay { id, who: "studio".into(), change: MachineRelayChange::Dial(true) }),
    |id| ClientMsg::Relay(RelayAsk::ReachMe { id, on: true }),
];

/// `Create` of the session `api` in the home's folder `api`, running `cat`:
/// its id.
async fn api(home: &Scratch, owner: &mut One) -> u64 {
    let folder = home.0.join("api");
    std::fs::create_dir(&folder).unwrap();
    let created = owner.ask(|id| ClientMsg::Create {
        id,
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: folder.to_str().map(Into::into),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    });
    let ServerMsg::Created { terminal, .. } = created.await else { panic!("not created") };
    assert_eq!(terminal, "api/1");
    let listed = owner.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    let ServerMsg::Snapshot { sessions, .. } = listed else { panic!("{listed:?}") };
    sessions[0].id
}

#[tokio::test]
async fn an_editor_and_a_viewer_are_refused_every_request_of_the_area_in_major_1_as_in_legacy() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let session = api(&home, &mut kai).await;
    let key = |id| ClientMsg::Key { id, new: false };
    let ServerMsg::Key { key: machines, .. } = kai.ask(key).await else { panic!("no key") };
    for role in [Role::Editor, Role::Viewer] {
        let mut member = One::let_in(&daemon, LetIn::Granted(Grant::sessions([(session, role)])), 1 << 20).await;
        let ServerMsg::Key { key: told, .. } = member.ask(key).await else { panic!("{role:?}: no key") };
        assert_eq!(told, machines, "{role:?}");
        for (n, msg) in REQUESTS.into_iter().enumerate() {
            let [legacy, one] = refused_in_each(&daemon, session, role, msg).await;
            assert!(one.contains("an owner of this machine"), "{role:?}, request {n}: {one}");
            assert_eq!(one, legacy, "{role:?}, request {n}");
        }
    }
}

/// Everything told to `one` until the answer to `msg`, the answer left out.
async fn told_until_answered(one: &mut One, msg: impl FnOnce(u64) -> ClientMsg) -> Vec<ServerMsg> {
    one.next += 1;
    let id = one.next;
    one.send(0, &msg(id)).await;
    let mut told = Vec::new();
    loop {
        let (_, msg) = one.told().await;
        if msg.id() == Some(id) {
            return told;
        }
        told.push(msg);
    }
}

/// An owner's news: who has access changed, the machines this home dials
/// changed, its home relay, and whether it goes direct.
fn owners_news(msg: &ServerMsg) -> bool {
    matches!(
        msg,
        ServerMsg::AccessChanged
            | ServerMsg::Event { change: Change::Machines, .. }
            | ServerMsg::HomeRelay { .. }
            | ServerMsg::DirectPaths { .. }
    )
}

#[tokio::test]
async fn a_member_in_major_1_is_never_told_an_owners_news() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let session = api(&home, &mut kai).await;
    let mut watching = One::owner(&daemon).await;
    let listed = watching.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(listed, ServerMsg::Snapshot { .. }), "{listed:?}");
    let mut bob = One::member(&daemon, session, Role::Editor).await;
    let listed = told_until_answered(&mut bob, |id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(!listed.iter().any(owners_news), "as it connected: {listed:?}");

    let add = |id| ClientMsg::TrustAdd { id, key: [9; 32], name: "laptop".into() };
    assert!(matches!(kai.ask(add).await, ServerMsg::Trusted { .. }));
    watching.until_on(0, |m| matches!(m, ServerMsg::AccessChanged)).await;
    let studio = *DeviceKey::generate().unwrap().public().as_bytes();
    let machine = |id| ClientMsg::MachineAdd {
        id,
        key: studio,
        name: "studio".into(),
        addresses: vec!["192.0.2.7:4710".into()],
        gives: Gives::Owner,
        let_in_by: None,
    };
    assert!(matches!(kai.ask(machine).await, ServerMsg::MachineAdded { .. }));
    watching.until_on(0, |m| matches!(m, ServerMsg::Event { change: Change::Machines, .. })).await;

    // Whatever was sent to it meanwhile comes before this answer.
    let told = told_until_answered(&mut bob, |id| ClientMsg::Status { id }).await;
    assert!(!told.iter().any(owners_news), "{told:?}");
}

/// Kai, a member with `role` in each of `sessions`, connected in major 1
/// over the network.
async fn kai_over_the_network(daemon: &Arc<Daemon>, sessions: &[(u64, Role)]) -> One {
    let key = DeviceKey::generate().unwrap();
    for (session, role) in sessions {
        daemon.trust_member(&key.public(), "kai", *session, *role).await.unwrap();
    }
    One::let_in(daemon, LetIn::Admitted(daemon.admit(&key.public()).unwrap()), 1 << 20).await
}

#[tokio::test]
async fn a_session_untrusted_for_a_member_reaches_its_connection_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut alice = One::owner(&daemon).await;
    let session = api(&home, &mut alice).await;
    let busy = home.0.join("busy");
    std::fs::create_dir(&busy).unwrap();
    let create = |id| ClientMsg::Create {
        id,
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: busy.to_str().map(Into::into),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    assert!(matches!(alice.ask(create).await, ServerMsg::Created { .. }));
    let busy = daemon.session_id("busy").unwrap();
    let mut kai = kai_over_the_network(&daemon, &[(session, Role::Editor), (busy, Role::Viewer)]).await;

    let untrust = |id| ClientMsg::Untrust { id, who: "kai".into(), session: Some("api".into()), check: false };
    let ServerMsg::Untrusted { untrusted, .. } = alice.ask(untrust).await else { panic!("not untrusted") };
    assert_eq!((untrusted.entirely, untrusted.disconnected), (false, 0), "kai keeps busy");
    let why = |m: &ServerMsg| matches!(m, ServerMsg::Error { id: None, message } if message == "your access to api was removed");
    kai.until_on(0, why).await;
    // Still served, in what it kept.
    let refused = kai.ask(|id| ClientMsg::Join { id, session: proto::id_address(session) }).await;
    assert!(matches!(refused, ServerMsg::Error { .. }), "joined api still: {refused:?}");
}

#[tokio::test]
async fn a_driver_lowered_to_viewer_stops_driving_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut alice = One::owner(&daemon).await;
    let session = api(&home, &mut alice).await;
    let mut kai = kai_over_the_network(&daemon, &[(session, Role::Editor)]).await;
    let me = kai.welcome.client_id;
    let joined = kai.ask(|id| ClientMsg::Join { id, session: proto::id_address(session) }).await;
    assert!(matches!(joined, ServerMsg::Joined { .. }), "{joined:?}");
    kai.send(0, &ClientMsg::Attach { id: 0, terminal: "api/1".into(), cols: 80, rows: 24 }).await;
    let channel = loop {
        if let (channel, ServerMsg::Attached { .. }) = kai.told().await {
            break channel;
        }
    };
    kai.until_on(channel, |m| matches!(m, ServerMsg::Presence(p) if p.driver == Some(me))).await;

    let lower = |id| ClientMsg::MemberRole { id, who: "kai".into(), session: "api".into(), role: Role::Viewer };
    assert!(matches!(alice.ask(lower).await, ServerMsg::Done { .. }));
    let lowered = |m: &ServerMsg| matches!(m, ServerMsg::Presence(p) if p.driver.is_none() && p.member(me).is_some_and(|m| m.role == Role::Viewer));
    kai.until_on(channel, lowered).await;
}
