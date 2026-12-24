//! Fork authority and terminal identity on the major-one wire. S-182 runs
//! the native stand-ins on a process machine with a private PATH.

use crate::orchestrate::{self, Client, Scratch, WAIT};
use std::sync::Arc;
use tokio::io::DuplexStream;
use tokio::time::timeout;
use yori_daemon::{Daemon, Grant};
use yori_proto::m1::{self, Told};
use yori_proto::major::{Major, SPOKEN_AFTER_LEGACY};
use yori_proto::settle::dial::{self, Settled};
use yori_proto::{self as proto, ClientMsg, Role, ServerMsg, SessionInfo, TerminalState};
use yori_proto::{capability, id_address};

#[tokio::test]
async fn members_cannot_probe_terminal_ids_and_an_owner_cannot_fork_a_shared_session() {
    let scratch = Scratch::new("fork-shared");
    let daemon = orchestrate::homed_daemon(&scratch, "fork").await;
    let mut owner = Client::connect(&daemon, "alice", Grant::Machine).await;
    owner.create(&scratch.sub("api"), &["/bin/cat"]).await;
    let source = only_session(&mut owner).await;
    let terminal = id_address(source.terminals[0].id);
    let key = yori_net::DeviceKey::generate().unwrap();
    daemon.trust_member(&key.public(), "kai", source.id, Role::Editor).await.unwrap();
    assert!(only_session(&mut owner).await.shared);

    for role in [Role::Editor, Role::Viewer] {
        let grant = Grant::sessions([(source.id, role)]);
        let present = refusal(&daemon, grant.clone(), &terminal).await;
        let missing = refusal(&daemon, grant, &id_address(u64::MAX)).await;
        assert_eq!(present, missing, "{role:?} learned which terminal exists");
        assert!(present.contains("owner"), "{role:?}: {present}");
    }
    let shared = refusal(&daemon, Grant::Machine, &terminal).await;
    assert!(shared.contains("shared") || shared.contains("private"), "{shared}");
    assert_running(&mut owner, &source).await;
}

#[tokio::test]
async fn a_helper_cannot_supply_a_fork_even_in_a_private_session() {
    let scratch = Scratch::new("fork-helper");
    let daemon = orchestrate::homed_daemon(&scratch, "fork").await;
    let mut owner = Client::connect(&daemon, "alice", Grant::Machine).await;
    let args = orchestrate::client_in_terminal(&scratch.socket(), "run:task");
    let parent = owner.create(&scratch.sub("api"), &args.iter().map(String::as_str).collect::<Vec<_>>()).await;
    owner.attach(&parent).await;
    owner.sees("ran api/task").await;
    let source = only_session(&mut owner).await;
    assert!(!source.shared);
    let helper = source.terminals.iter().find(|t| t.parent.is_some()).expect("helper missing");
    let reason = refusal(&daemon, Grant::Machine, &id_address(helper.id)).await;
    assert!(reason.contains("helper"), "{reason}");
    assert_running(&mut owner, &source).await;
}

#[tokio::test]
async fn a_stale_terminal_id_cannot_select_a_replacement_at_the_same_address() {
    let scratch = Scratch::new("fork-stale");
    let daemon = orchestrate::homed_daemon(&scratch, "fork").await;
    let mut owner = Client::connect(&daemon, "alice", Grant::Machine).await;
    let folder = scratch.sub("api");
    let address = owner.create(&folder, &["/bin/cat"]).await;
    let old = only_session(&mut owner).await.terminals[0].id;
    let killed = owner.ask(|id| ClientMsg::Kill { id, terminal: address.clone() }).await;
    assert!(matches!(killed, ServerMsg::Done { .. }), "{killed:?}");
    owner.until(&address, "ended", |t| t.state != TerminalState::Running).await;
    let removed = owner.ask(|id| ClientMsg::Remove { id, terminal: address.clone() }).await;
    assert!(matches!(removed, ServerMsg::Done { .. }), "{removed:?}");
    assert_eq!(owner.create(&folder, &["/bin/cat"]).await, address);
    let new = only_session(&mut owner).await;
    assert_ne!(old, new.terminals[0].id);
    let stale = refusal(&daemon, Grant::Machine, &id_address(old)).await;
    let session = refusal(&daemon, Grant::Machine, &id_address(new.id)).await;
    assert_eq!(stale, session, "a singleton session ID resolved as a terminal");
    let named = refusal(&daemon, Grant::Machine, &address).await;
    assert!(named.contains("stable terminal ID"), "{named}");
    assert_running(&mut owner, &new).await;
}

async fn only_session(owner: &mut Client) -> SessionInfo {
    let reply = owner.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
    let ServerMsg::Snapshot { sessions, .. } = reply else { panic!("{reply:?}") };
    let [session] = sessions.try_into().expect("expected one session");
    session
}

async fn assert_running(owner: &mut Client, before: &SessionInfo) {
    let after = only_session(owner).await;
    assert_eq!(after.id, before.id);
    let ids = |s: &SessionInfo| s.terminals.iter().map(|t| t.id).collect::<Vec<_>>();
    assert_eq!(ids(&after), ids(before));
    assert!(after.terminals.iter().all(|t| t.state == TerminalState::Running), "{after:?}");
    let ended = owner.ask(|id| ClientMsg::KillAll { id, session: after.name }).await;
    assert!(matches!(ended, ServerMsg::Done { .. }), "{ended:?}");
}

// The orchestration fixture speaks legacy, which has no fork request.
async fn refusal(daemon: &Arc<Daemon>, grant: Grant, terminal: &str) -> String {
    let (ours, theirs) = tokio::io::duplex(1 << 20);
    let (read, write) = tokio::io::split(theirs);
    timeout(WAIT, async {
        let (served, message) = tokio::join!(daemon.clone().serve(read, write, grant), ask(ours, terminal));
        served.unwrap();
        message
    })
    .await
    .expect("fork request timed out")
}

async fn ask(stream: DuplexStream, terminal: &str) -> String {
    let mut stream = Some(stream);
    let connect = || std::future::ready(Ok(tokio::io::split(stream.take().expect("no legacy fallback"))));
    let Settled::Major { major: Major::One, mut rd, mut wr } =
        dial::settle(connect, SPOKEN_AFTER_LEGACY).await.unwrap()
    else {
        panic!("expected major one")
    };
    let capabilities = [capability::SESSIONS, capability::FORK_CONVERSATION].map(str::to_owned).to_vec();
    let hello = m1::Hello { name: "device".into(), capabilities };
    proto::send_frame(&mut wr, m1::encode_hello(&hello).into()).await.unwrap();
    let greeting = proto::recv_frame(&mut rd).await.unwrap().unwrap();
    assert!(matches!(m1::decode_greeting(&greeting).unwrap(), m1::Greeting::Welcome(_)));
    let request = ClientMsg::ForkConversation { id: 1, terminal: terminal.into(), cols: 80, rows: 24, keep: false };
    proto::send_frame(&mut wr, m1::encode_client(0, &request).unwrap().into()).await.unwrap();
    loop {
        let frame = proto::recv_frame(&mut rd).await.unwrap().unwrap();
        match m1::decode_told(&frame).unwrap() {
            Told::Message { channel: 0, msg: ServerMsg::Error { id: Some(1), message } } => return message,
            Told::Message { msg, .. } if msg.id().is_none() => continue,
            other => panic!("expected a fork refusal, got {other:?}"),
        }
    }
}
