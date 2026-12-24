//! The machine's usage ID: made when an owner first asks, the same for every
//! owner and after a restart, and never told to a member; and the system the
//! daemon was built for, told with it or without.

use super::*;
use yori_daemon::usage_id::USAGE_ID_FILE;
use yori_proto::{System, UsageId};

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
async fn an_owner_is_told_the_system_with_an_id_and_when_none_can_be_kept() {
    let built_for = System::from_word(std::env::consts::OS);
    assert!(built_for.is_some(), "these tests run on a system with a word");
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let answer = One::owner(&daemon).await.ask(|id| ClientMsg::UsageId { id }).await;
    assert!(
        matches!(answer, ServerMsg::UsageId { usage_id: Some(_), system, .. } if system == built_for),
        "{answer:?}"
    );

    let unkept = Scratch::new();
    std::os::unix::fs::symlink("elsewhere", unkept.0.join(USAGE_ID_FILE)).unwrap();
    let daemon = daemon_in(&unkept).await;
    let answer = One::owner(&daemon).await.ask(|id| ClientMsg::UsageId { id }).await;
    assert!(matches!(answer, ServerMsg::UsageId { usage_id: None, system, .. } if system == built_for), "{answer:?}");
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
