//! The machine's usage ID: made when an owner first asks, the same for every
//! owner and after a restart, and never told to a member.

use super::*;
use yori_daemon::usage_id::USAGE_ID_FILE;
use yori_proto::UsageId;

async fn told(client: &mut One) -> UsageId {
    match client.ask(|id| ClientMsg::UsageId { id }).await {
        ServerMsg::UsageId { usage_id: Some(told), .. } => told,
        other => panic!("no usage ID: {other:?}"),
    }
}

#[tokio::test]
async fn a_usage_id_is_made_when_an_owner_asks_and_is_the_same_for_every_owner_and_daemon() {
    let home = Scratch::new();
    let file = home.0.join(USAGE_ID_FILE);
    let daemon = daemon_in(&home).await;
    let (mut kai, mut alice) = (One::owner(&daemon).await, One::owner(&daemon).await);
    assert!(!file.exists(), "made before anyone asked");
    let (first, second) = tokio::join!(told(&mut kai), told(&mut alice));
    assert_eq!(first, second, "two owners asking at once");
    assert_eq!(std::fs::read(&file).unwrap(), first.0);

    // The next daemon of the home knows it.
    daemon.stop_writing();
    drop((kai, alice, daemon));
    let next = daemon_in(&home).await;
    assert_eq!(told(&mut One::owner(&next).await).await, first);
}

#[tokio::test]
async fn a_member_is_refused_the_usage_id_and_none_is_made() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut member = One::let_in(&daemon, LetIn::Granted(Grant::sessions([])), 1 << 20).await;
    let answer = member.ask(|id| ClientMsg::UsageId { id }).await;
    let ServerMsg::Error { message, .. } = &answer else { panic!("{answer:?}") };
    assert!(message.contains("only an owner"), "{message}");
    assert!(!home.0.join(USAGE_ID_FILE).exists());
}
