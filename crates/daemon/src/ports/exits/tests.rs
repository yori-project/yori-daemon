use super::*;
use std::process::{Command, Stdio};
use std::time::Duration;

#[tokio::test]
async fn a_watched_process_ending_is_heard_at_once() {
    let mut child = Command::new("sleep").arg("30").stdin(Stdio::null()).spawn().unwrap();
    let exits = Exits::of(&BTreeSet::from([child.id()])).unwrap();
    let early = tokio::time::timeout(Duration::from_millis(100), exits.ended()).await;
    assert!(early.is_err(), "heard before it ended");
    child.kill().unwrap();
    child.wait().unwrap();
    tokio::time::timeout(Duration::from_secs(5), exits.ended()).await.expect("its end heard").unwrap();
}

#[tokio::test]
async fn one_already_ended_is_heard_at_once() {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    let exits = Exits::of(&BTreeSet::from([pid])).unwrap();
    tokio::time::timeout(Duration::from_secs(5), exits.ended()).await.expect("heard").unwrap();
}
