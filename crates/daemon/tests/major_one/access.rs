//! Machines, trust and invites in major 1: an owner sees and changes who
//! may connect, the machines this home dials and its invites, and is told
//! as they change; a device over the network is refused what only this
//! machine's own socket may ask, as in legacy; and a key an owner removes
//! in major 1 is hung up on in both majors. Members: `access_members`.

use super::*;
use yori_proto::relay::{MachineRelayChange, RelayAsk};
use yori_proto::{Change, Gives, InviteEnd};

/// The answer to `msg`, asked on channel 0, and the channel it came on.
pub(super) async fn ask_anywhere(one: &mut One, msg: impl FnOnce(u64) -> ClientMsg) -> (u16, ServerMsg) {
    one.next += 1;
    let id = one.next;
    one.send(0, &msg(id)).await;
    loop {
        let (channel, msg) = one.told().await;
        if msg.id() == Some(id) {
            return (channel, msg);
        }
    }
}

/// The owner's subscription, and the next event on it whose change is
/// `wanted`.
async fn until_change(one: &mut One, wanted: fn(&Change) -> bool) {
    loop {
        if let (0, ServerMsg::Event { change, .. }) = one.told().await
            && wanted(&change)
        {
            return;
        }
    }
}

#[tokio::test]
async fn an_owner_sees_and_changes_who_may_connect_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let mut watching = One::owner(&daemon).await;
    let listed = watching.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(listed, ServerMsg::Snapshot { .. }), "{listed:?}");

    let ServerMsg::Key { key, .. } = kai.ask(|id| ClientMsg::Key { id, new: false }).await else { panic!("key") };
    assert_eq!(key.fingerprint, yori_net::PublicKey::from_bytes(key.key).unwrap().fingerprint());
    let ServerMsg::Net { net, .. } = kai.ask(|id| ClientMsg::Net { id }).await else { panic!("net") };
    let nothing = net.not_listening.as_deref().is_some_and(|why| why.starts_with("nothing to let in"));
    assert!(nothing, "{net:?}");

    let laptop = DeviceKey::generate().unwrap();
    let add = |id| ClientMsg::TrustAdd { id, key: *laptop.public().as_bytes(), name: "laptop".into() };
    let ServerMsg::Trusted { device, .. } = kai.ask(add).await else { panic!("not trusted") };
    assert_eq!((device.name.as_str(), device.key), ("laptop", *laptop.public().as_bytes()));
    // Told as it changes: no seq, read again by asking.
    watching.until_on(0, |m| matches!(m, ServerMsg::AccessChanged)).await;

    let renamed = kai.ask(|id| ClientMsg::TrustName { id, who: "laptop".into(), name: "travel".into() }).await;
    assert!(matches!(renamed, ServerMsg::Done { .. }), "{renamed:?}");
    let ServerMsg::Trust { trust, .. } = kai.ask(|id| ClientMsg::Trust { id }).await else { panic!("trust") };
    assert_eq!(trust.devices.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["travel"]);
    // Added just now, in seconds: a time left in milliseconds, or one
    // multiplied twice, is far past now.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let since = trust.devices[0].since;
    assert!(since <= now && since + 60 >= now, "added {since}, now {now}");
}

#[tokio::test]
async fn an_owner_keeps_the_machines_this_home_dials_in_major_1_and_is_told_as_they_change() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let mut watching = One::owner(&daemon).await;
    let listed = watching.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    assert!(matches!(listed, ServerMsg::Snapshot { .. }), "{listed:?}");

    let studio = DeviceKey::generate().unwrap();
    let add = |id| ClientMsg::MachineAdd {
        id,
        key: *studio.public().as_bytes(),
        name: "studio".into(),
        addresses: vec!["192.0.2.7:4710".into()],
        gives: Gives::Owner,
        let_in_by: Some([3; 32]),
    };
    let ServerMsg::MachineAdded { machine, .. } = kai.ask(add).await else { panic!("not added") };
    assert_eq!((machine.name.as_str(), machine.gives.clone()), ("studio", Gives::Owner));
    until_change(&mut watching, |c| matches!(c, Change::Machines)).await;

    let renamed = kai.ask(|id| ClientMsg::MachineName { id, who: "studio".into(), name: "desk".into() }).await;
    assert!(matches!(renamed, ServerMsg::Done { .. }), "{renamed:?}");
    let ServerMsg::Machines { machines, .. } = kai.ask(|id| ClientMsg::Machines { id }).await else { panic!() };
    assert_eq!(machines.len(), 1);
    assert_eq!((machines[0].name.as_str(), machines[0].addresses.as_slice()), ("desk", &["192.0.2.7:4710".into()][..]));
    assert_eq!(machines[0].let_in.len(), 1, "the letter kept with the machine: {:?}", machines[0].let_in);
    until_change(&mut watching, |c| matches!(c, Change::Machines)).await;

    let removed = kai.ask(|id| ClientMsg::MachineRemove { id, who: "desk".into() }).await;
    assert!(matches!(removed, ServerMsg::Done { .. }), "{removed:?}");
}

#[tokio::test]
async fn an_owner_invites_and_whoever_waits_is_told_how_the_invite_ended_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let folder = home.0.join("pair");
    std::fs::create_dir(&folder).unwrap();
    let mut kai = One::owner(&daemon).await;
    let created = kai.ask(|id| ClientMsg::Create {
        id,
        name: None,
        command: Some(vec!["cat".into()]),
        cwd: folder.to_str().map(Into::into),
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    });
    assert!(matches!(created.await, ServerMsg::Created { .. }));

    let invite = |id| ClientMsg::Invite { id, session: "pair".into(), role: Role::Editor, expires: 600 };
    let (channel, inviting) = ask_anywhere(&mut kai, invite).await;
    let ServerMsg::Inviting { invite, code: Some(_), .. } = inviting else { panic!("{inviting:?}") };
    assert_ne!(channel, 0, "on a channel of the invite's own");
    assert_eq!((invite.role, invite.waiting, invite.expires_in), (Role::Editor, true, Some(600)));

    let ServerMsg::Invites { invites, .. } = kai.ask(|id| ClientMsg::Invites { id }).await else { panic!() };
    assert_eq!(invites.iter().map(|i| i.id).collect::<Vec<_>>(), [invite.id]);
    kai.send(0, &ClientMsg::InviteRemove { id: 99, invite: invite.id }).await;
    // Told on the invite's channel, and answered, in either order.
    let (mut revoked, mut done) = (false, false);
    while !(revoked && done) {
        match kai.told().await {
            (on, ServerMsg::InviteOver { how: InviteEnd::Revoked }) if on == channel => revoked = true,
            (0, ServerMsg::Done { id: 99 }) => done = true,
            (_, ServerMsg::Error { message, .. }) => panic!("{message}"),
            _ => {}
        }
    }
}

/// A request only this machine's own socket may make, and words its
/// refusal to a device over the network holds.
type OwnSocketOnly = (fn(u64) -> ClientMsg, &'static str);

#[tokio::test]
async fn a_device_over_the_network_is_refused_what_only_this_machine_asks_in_major_1_as_in_legacy() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let laptop = DeviceKey::generate().unwrap();
    let mut kai = One::owner(&daemon).await;
    let add = |id| ClientMsg::TrustAdd { id, key: *laptop.public().as_bytes(), name: "laptop".into() };
    assert!(matches!(kai.ask(add).await, ServerMsg::Trusted { .. }));
    let only_here = "never over the network";
    let refusals: [OwnSocketOnly; 7] = [
        (|id| ClientMsg::TrustAdd { id, key: [9; 32], name: "other".into() }, "trust is added only on this machine"),
        (
            |id| ClientMsg::MachineAdd {
                id,
                key: [9; 32],
                name: "studio".into(),
                addresses: vec![],
                gives: Gives::Owner,
                let_in_by: None,
            },
            "a machine is added only on this machine",
        ),
        (|id| ClientMsg::Key { id, new: true }, only_here),
        (|id| ClientMsg::MachineSsh { id, who: "studio".into(), ssh: None }, only_here),
        (|id| ClientMsg::MachineReached { id, key: [9; 32], refused: None }, only_here),
        (|id| ClientMsg::ReachedMachine { id, key: [9; 32], kind: proto::ReachKind::GotIn }, only_here),
        (
            |id| {
                ClientMsg::Relay(RelayAsk::MachineRelay {
                    id,
                    who: "studio".into(),
                    change: MachineRelayChange::Dial(true),
                })
            },
            only_here,
        ),
    ];
    let mut far = One::let_in(&daemon, LetIn::Admitted(daemon.admit(&laptop.public()).unwrap()), 1 << 20).await;
    assert_eq!(far.welcome.role, Role::Owner, "a trusted device");
    let mut far_legacy = legacy_admitted(&daemon, daemon.admit(&laptop.public()).unwrap()).await;
    for (n, (msg, words)) in refusals.into_iter().enumerate() {
        let ServerMsg::Error { message, .. } = far.ask(msg).await else {
            panic!("request {n} served over the network")
        };
        assert!(message.contains(words), "request {n}: {message}");
        let ServerMsg::Error { message: legacy, .. } = far_legacy.ask(msg).await else {
            panic!("request {n} in legacy")
        };
        assert_eq!(message, legacy, "request {n}");
    }
}

#[tokio::test]
async fn a_key_an_owner_removes_in_major_1_is_hung_up_on_in_both_majors() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let laptop = DeviceKey::generate().unwrap();
    let mut kai = One::owner(&daemon).await;
    let add = |id| ClientMsg::TrustAdd { id, key: *laptop.public().as_bytes(), name: "laptop".into() };
    assert!(matches!(kai.ask(add).await, ServerMsg::Trusted { .. }));
    let mut far_one = One::let_in(&daemon, LetIn::Admitted(daemon.admit(&laptop.public()).unwrap()), 1 << 20).await;
    let mut far_legacy = legacy_admitted(&daemon, daemon.admit(&laptop.public()).unwrap()).await;
    assert!(matches!(far_one.ask(|id| ClientMsg::Status { id }).await, ServerMsg::Status { .. }));
    assert!(matches!(far_legacy.ask(|id| ClientMsg::Status { id }).await, ServerMsg::Status { .. }));

    let untrust = kai.ask(|id| ClientMsg::Untrust { id, who: "laptop".into(), session: None, check: false }).await;
    let ServerMsg::Untrusted { untrusted, .. } = untrust else { panic!("{untrust:?}") };
    assert_eq!(untrusted.disconnected, 2, "both its connections");

    let last_one = async {
        let mut last = None;
        while let Ok(Some(frame)) = proto::recv_frame(&mut far_one.rd).await {
            last = Some(m1::decode_told(&frame).unwrap());
        }
        last
    };
    let last = timeout(WAIT, last_one).await.expect("still served in major 1 after its key was removed");
    let Some(Told::Message { channel: 0, msg: ServerMsg::LetInNoMore { why } }) = last else {
        panic!("not told why it was hung up on in major 1: {last:?}")
    };
    assert!(why.contains("no longer trusts your key"), "{why}");

    let last_legacy = async {
        let mut last = None;
        while let Ok(Some((_, msg))) = proto::recv_on::<_, ServerMsg>(&mut far_legacy.rd).await {
            last = Some(msg);
        }
        last
    };
    let last = timeout(WAIT, last_legacy).await.expect("still served in legacy after its key was removed");
    let Some(ServerMsg::LetInNoMore { why }) = last else { panic!("not told why in legacy: {last:?}") };
    assert!(why.contains("no longer trusts your key"), "{why}");
}

/// A connection in legacy, let in as a transport that proved a key is.
async fn legacy_admitted(daemon: &Arc<Daemon>, admission: Admission) -> Legacy {
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (r, w) = tokio::io::split(theirs);
    drop(tokio::spawn(daemon.clone().serve_admitted(r, w, admission)));
    let (r, w) = tokio::io::split(ours);
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    proto::send_hello(&mut wr, &Hello { version: PROTOCOL_VERSION, name: "laptop".into() }).await.unwrap();
    let greeting = timeout(WAIT, proto::recv_greeting(&mut rd)).await.unwrap().unwrap();
    assert!(matches!(greeting, Some(Greeting::Welcome(_))), "{greeting:?}");
    Legacy { rd, wr, next: 0 }
}
