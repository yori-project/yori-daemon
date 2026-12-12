//! Nothing at a listing's or a read's path, from a daemon the test plays
//! in major 1: told as a value, it is `Error::NotThere` with the path;
//! told in words, by a daemon of 0.1.3 that can't say it otherwise, it is
//! the daemon's words, never read as "not there"; and a refusal that
//! refuses no listing or read isn't an answer to one.

use super::major_one::{OneDaemon, Welcomed, establishing_welcomed};
use super::*;
use proto::{Refusal, capability, m1};
use std::path::{Path, PathBuf};

/// Where the daemon finds nothing.
const GONE: &str = "/home/kai/gone";

/// A client greeted in major 1 by a daemon listing every registered
/// capability, `not-there` among them unless `as_0_1_3`, whose daemons
/// can't say it.
async fn connected(as_0_1_3: bool) -> (Arc<Core>, OneDaemon) {
    let listed = proto::CAPABILITIES.iter().filter(|c| !as_0_1_3 || **c != capability::NOT_THERE);
    let build = proto::Build { release: "0.1.3".into(), build: "played".into(), made: proto::Made::Unsaid };
    let welcomed = Welcomed { transport: LOCAL, capabilities: listed.map(|c| c.to_string()).collect(), build };
    let empty = |id| ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None };
    let answer = |id| m1::encode_server(0, &empty(id)).expect("major 1 carries it");
    let (core, established, d) = establishing_welcomed(welcomed, answer).await;
    established.unwrap();
    (core, d)
}

/// What a listing of [`GONE`] and a read of it give, each refused with
/// `refused(id)`.
async fn listed_and_read(as_0_1_3: bool, refused: impl Fn(u64) -> ServerMsg) -> [Error; 2] {
    let (core, mut d) = connected(as_0_1_3).await;
    let listing = tokio::spawn({
        let core = core.clone();
        async move { core.list_folder(Path::new(GONE)).await }
    });
    let (0, ClientMsg::ListFolder { id, .. }) = d.next().await else { panic!("no listing asked for") };
    d.send(0, &refused(id)).await;
    let listed = tokio::time::timeout(Duration::from_secs(10), listing).await.expect("never answered").unwrap();
    let reading = tokio::spawn({
        let core = core.clone();
        async move { core.read_file(Path::new(GONE)).await }
    });
    let (0, ClientMsg::ReadFile { id, .. }) = d.next().await else { panic!("no read asked for") };
    d.send(0, &refused(id)).await;
    let read = tokio::time::timeout(Duration::from_secs(10), reading).await.expect("never answered").unwrap();
    [listed.expect_err("listed"), read.expect_err("read")]
}

#[tokio::test]
async fn nothing_at_the_path_told_as_a_value_is_not_there_with_the_path() {
    let not_there = |id| ServerMsg::Refused { id, refusal: Refusal::NotThere { path: GONE.into() } };
    let errors = listed_and_read(false, not_there).await;
    assert_eq!(errors, [Error::NotThere(PathBuf::from(GONE)), Error::NotThere(PathBuf::from(GONE))]);
    assert_eq!(errors[0].to_string(), format!("there is nothing at {GONE}"), "the daemon's own words");
}

#[tokio::test]
async fn the_same_in_an_older_daemons_words_is_its_words_never_not_there() {
    let words = format!("there is nothing at {GONE}");
    let error = |id| ServerMsg::Error { id: Some(id), message: words.clone() };
    let errors = listed_and_read(true, error).await;
    assert_eq!(errors, [Error::Refused(words.clone()), Error::Refused(words.clone())]);
}

#[tokio::test]
async fn a_refusal_that_refuses_no_listing_or_read_is_not_an_answer_to_one() {
    let not_found = |id| ServerMsg::Refused { id, refusal: Refusal::NotFound };
    let errors = listed_and_read(false, not_found).await;
    assert!(errors.iter().all(|e| matches!(e, Error::NotAnswered(_))), "{errors:?}");
}
