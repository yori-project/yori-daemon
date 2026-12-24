use super::major_one::{
    OneDaemon, connected_in_major_one, establishing_on, establishing_welcomed, welcomed_as_an_owner,
};
use super::{Core, connected_saying};
use crate::agent_handover::{
    HandoverCommand, HandoverError, HandoverRefusal, HandoverSource, HandoverSourceRequest, HandoverStarted,
    ReviewedBrief, StartHandover,
};
use crate::{Client, Error, Runtime, SessionId, Size, TerminalId};
use std::sync::Arc;
use std::time::Duration;
use yori_proto::agent_handover::{Ask, Fingerprint, Reply, Source, SourceAddress, Target};
use yori_proto::{ClientMsg, ServerMsg, capability, m1};

#[tokio::test]
async fn exact_destination_ids_return_without_waiting_for_a_listing() {
    let (client, mut daemon) = connected().await;
    let started = started(&client, &mut daemon).await;
    assert_eq!(started.started.session.as_str(), yori_proto::id_address(81));
    assert_eq!(started.started.terminal.as_str(), yori_proto::id_address(82));
    assert_eq!(started.target.session(), started.started.session);
    assert_eq!(started.target.terminal(), started.started.terminal);
    assert_eq!(started.target.folder(), std::path::PathBuf::from("/project"));
    assert!(client.core.subscribe().borrow().is_empty());
    next_is_update(&client, &mut daemon).await;
}

#[tokio::test]
async fn source_addresses_and_zero_ids_are_refused_without_sending() {
    let (client, mut daemon) = connected().await;
    for (session, terminal) in [
        ("project", "#0000000000000020"),
        ("#000000000000001f", "project/1"),
        ("#0000000000000000", "#0000000000000020"),
        ("#000000000000001f", "#0000000000000000"),
    ] {
        let request = HandoverSourceRequest {
            session: SessionId::new(session),
            terminal: TerminalId::new(terminal),
            folder: "/project".into(),
        };
        let result = tokio::time::timeout(Duration::from_secs(5), client.observe_handover_source(request))
            .await
            .expect("invalid source was sent instead of locally refused");
        assert!(matches!(result, Err(HandoverError::Refused(HandoverRefusal::InvalidRequest))));
    }
    next_is_update(&client, &mut daemon).await;
}

#[tokio::test]
async fn absent_launch_capability_sends_no_observation() {
    let mut welcome = welcomed_as_an_owner();
    welcome.capabilities.retain(|name| name != capability::CHECKED_AGENT_HANDOVER);
    let (core, established, mut daemon) =
        establishing_welcomed(welcome, |id| m1::encode_server(0, &snapshot(id)).unwrap()).await;
    established.unwrap();
    let client = client(core);
    let result = client.observe_handover_source(source_request()).await;
    assert!(matches!(result, Err(HandoverError::Refused(HandoverRefusal::Unsupported))));
    next_is_update(&client, &mut daemon).await;
}

#[tokio::test]
async fn absent_paste_capability_never_falls_back_to_ordinary_input() {
    let mut welcome = welcomed_as_an_owner();
    welcome.capabilities.retain(|name| name != capability::CHECKED_HANDOVER_PASTE);
    let (core, established, mut daemon) =
        establishing_welcomed(welcome, |id| m1::encode_server(0, &snapshot(id)).unwrap()).await;
    established.unwrap();
    let client = client(core);
    let started = started(&client, &mut daemon).await;
    let result = client.paste_handover(&started.target, brief()).await;
    assert!(matches!(result, Err(HandoverError::Refused(HandoverRefusal::Unsupported))));
    next_is_update(&client, &mut daemon).await;
}

#[tokio::test]
async fn legacy_claiming_capabilities_is_never_sent_a_checked_handover() {
    let capabilities = yori_proto::CAPABILITIES.iter().map(|name| name.to_string()).collect();
    let (core, mut daemon) = connected_saying(capabilities).await;
    let client = client(core);
    let result = client.observe_handover_source(source_request()).await;
    assert!(matches!(result, Err(HandoverError::Refused(HandoverRefusal::Unsupported))));
    let checking = client.core.last_update();
    let answering = async {
        let (0, ClientMsg::LastUpdate { id }) = daemon.next().await else { panic!("legacy peer received handover") };
        daemon.send(0, &ServerMsg::LastUpdate { id, update: None }).await;
    };
    let (result, ()) = tokio::join!(checking, answering);
    result.unwrap();
}

#[tokio::test]
async fn replacement_connection_invalidates_reviewed_source_and_destination() {
    let (client, mut daemon) = connected().await;
    let target = started(&client, &mut daemon).await.target;
    let source = observed(&client, &mut daemon).await;
    let mut replacement = replace(&client).await;
    let start = client.start_handover(start_request(source)).await;
    assert!(matches!(start, Err(HandoverError::Transport(Error::Disconnected))));
    let paste = client.paste_handover(&target, brief()).await;
    assert!(matches!(paste, Err(HandoverError::Transport(Error::Disconnected))));
    next_is_update(&client, &mut replacement).await;
}

#[tokio::test]
async fn launch_refusal_and_uncertainty_stay_distinct_and_are_not_retried() {
    let (client, mut daemon) = connected().await;
    for reply in [Reply::Refused(yori_proto::agent_handover::Refusal::SourceChanged), Reply::StartUncertain] {
        let source = observed(&client, &mut daemon).await;
        let uncertain = matches!(reply, Reply::StartUncertain);
        let starting = client.start_handover(start_request(source));
        let answering = answer(&mut daemon, reply);
        let (result, asked) = tokio::join!(starting, answering);
        assert!(matches!(asked, Ask::Start(_)));
        if uncertain {
            assert!(matches!(result, Err(HandoverError::StartUncertain)));
        } else {
            assert!(matches!(result, Err(HandoverError::Refused(HandoverRefusal::SourceChanged))));
        }
        next_is_update(&client, &mut daemon).await;
    }
}

#[tokio::test]
async fn lost_launch_reply_is_uncertain_and_never_replayed() {
    let (client, mut daemon) = connected().await;
    let source = observed(&client, &mut daemon).await;
    let starting = client.start_handover(start_request(source));
    let disconnecting = async {
        assert!(matches!(daemon.next().await, (0, ClientMsg::AgentHandover { ask: Ask::Start(_), .. })));
        drop(daemon);
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(starting, disconnecting) }).await.unwrap();
    assert!(matches!(result, Err(HandoverError::Transport(Error::Disconnected))));
    let mut replacement = replace(&client).await;
    next_is_update(&client, &mut replacement).await;
}

#[tokio::test]
async fn explicit_paste_preserves_utf8_and_receipts_without_adding_enter() {
    let (client, mut daemon) = connected().await;
    let target = started(&client, &mut daemon).await.target;
    let text = "reviewed λ\nnext\tstep";
    let bytes_written = u32::try_from(text.len()).unwrap();
    let pasting = client.paste_handover(&target, ReviewedBrief::new(text.into()).unwrap());
    let answering = answer(&mut daemon, Reply::Pasted { bytes_written });
    let (result, asked) = tokio::join!(pasting, answering);
    let Ask::Paste(paste) = asked else { panic!("ordinary input used instead of checked paste") };
    assert_eq!(paste.brief.as_str(), text);
    assert_eq!((paste.target.session, paste.target.terminal), (81, 82));
    assert_eq!(result.unwrap().bytes_written, bytes_written);
    next_is_update(&client, &mut daemon).await;
}

#[tokio::test]
async fn a_complete_receipt_must_cover_the_entire_reviewed_brief() {
    let (client, mut daemon) = connected().await;
    let target = started(&client, &mut daemon).await.target;
    for bytes_written in [0, 1, 64 << 10] {
        let pasting = client.paste_handover(&target, brief());
        let answering = answer(&mut daemon, Reply::Pasted { bytes_written });
        let (result, asked) = tokio::join!(pasting, answering);
        assert!(matches!(asked, Ask::Paste(_)));
        assert!(matches!(result, Err(HandoverError::Transport(Error::NotAnswered(_)))));
        next_is_update(&client, &mut daemon).await;
    }
}

#[tokio::test]
async fn incomplete_paste_receipts_are_never_success_or_zero_effect_refusal() {
    let (client, mut daemon) = connected().await;
    let target = started(&client, &mut daemon).await.target;
    for bytes_written in [None, Some(0), Some(4)] {
        let pasting = client.paste_handover(&target, brief());
        let answering = answer(&mut daemon, Reply::Incomplete { bytes_written });
        let (result, asked) = tokio::join!(pasting, answering);
        assert!(matches!(asked, Ask::Paste(_)));
        assert!(
            matches!(result, Err(HandoverError::PasteIncomplete { bytes_written: actual }) if actual == bytes_written)
        );
        next_is_update(&client, &mut daemon).await;
    }
}

#[tokio::test]
async fn lost_paste_reply_is_not_replayed_after_reconnection() {
    let (client, mut daemon) = connected().await;
    let target = started(&client, &mut daemon).await.target;
    let pasting = client.paste_handover(&target, brief());
    let disconnecting = async {
        assert!(matches!(daemon.next().await, (0, ClientMsg::AgentHandover { ask: Ask::Paste(_), .. })));
        drop(daemon);
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(pasting, disconnecting) }).await.unwrap();
    assert!(matches!(result, Err(HandoverError::Transport(Error::Disconnected))));
    let mut replacement = replace(&client).await;
    next_is_update(&client, &mut replacement).await;
    let result = client.paste_handover(&target, brief()).await;
    assert!(matches!(result, Err(HandoverError::Transport(Error::Disconnected))));
    next_is_update(&client, &mut replacement).await;
}

async fn connected() -> (Client, OneDaemon) {
    let (core, daemon) = connected_in_major_one().await;
    (client(core), daemon)
}

fn client(core: Arc<Core>) -> Client {
    Client { core, runtime: Arc::new(Runtime::new().unwrap()) }
}

fn source_request() -> HandoverSourceRequest {
    HandoverSourceRequest {
        session: SessionId::new(yori_proto::id_address(31)),
        terminal: TerminalId::new(yori_proto::id_address(32)),
        folder: "/project".into(),
    }
}

fn source() -> Source {
    Source {
        address: SourceAddress::new(31, 32, "/project".into()).unwrap(),
        observation: Fingerprint::read(&[7; 32]).unwrap(),
    }
}

fn start_request(source: HandoverSource) -> StartHandover {
    StartHandover {
        source,
        command: HandoverCommand { executable: "/tools/agent".into(), arguments: vec!["--interactive".into()] },
        size: Size::new(100, 30),
        keep: true,
    }
}

fn brief() -> ReviewedBrief {
    ReviewedBrief::new("reviewed task".into()).unwrap()
}

async fn observed(client: &Client, daemon: &mut OneDaemon) -> HandoverSource {
    let observing = client.observe_handover_source(source_request());
    let answering = answer(daemon, Reply::Source(source()));
    let (result, asked) = tokio::join!(observing, answering);
    assert_eq!(asked, Ask::Observe(source().address));
    result.unwrap()
}

async fn started(client: &Client, daemon: &mut OneDaemon) -> HandoverStarted {
    let reviewed = observed(client, daemon).await;
    let target = Target { session: 81, terminal: 82, launch: Fingerprint::read(&[9; 32]).unwrap(), source: source() };
    let starting = client.start_handover(start_request(reviewed));
    let answering = answer(daemon, Reply::Started(target));
    let (result, asked) =
        tokio::time::timeout(Duration::from_secs(10), async { tokio::join!(starting, answering) }).await.unwrap();
    let Ask::Start(start) = asked else { panic!("expected checked launch") };
    assert_eq!(start.source, source());
    assert_eq!(start.command.executable(), "/tools/agent");
    assert_eq!(start.command.arguments(), ["--interactive"]);
    assert_eq!((start.cols, start.rows, start.keep), (100, 30, true));
    result.unwrap()
}

async fn answer(daemon: &mut OneDaemon, reply: Reply) -> Ask {
    let (0, ClientMsg::AgentHandover { id, ask }) = daemon.next().await else {
        panic!("expected checked handover on channel zero")
    };
    daemon.send(0, &ServerMsg::AgentHandover { id, reply }).await;
    ask
}

async fn next_is_update(client: &Client, daemon: &mut OneDaemon) {
    let checking = client.core.last_update();
    let answering = async {
        let (0, ClientMsg::LastUpdate { id }) = daemon.next().await else {
            panic!("checked handover was retried or sent ordinary input")
        };
        daemon.send(0, &ServerMsg::LastUpdate { id, update: None }).await;
    };
    let (result, ()) = tokio::join!(checking, answering);
    result.unwrap();
}

async fn replace(client: &Client) -> OneDaemon {
    let (established, daemon) = establishing_on(&client.core, welcomed_as_an_owner(), |mut daemon, id| async move {
        daemon.send(0, &snapshot(id)).await;
        daemon
    })
    .await;
    established.unwrap();
    daemon
}

fn snapshot(id: u64) -> ServerMsg {
    ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None }
}
