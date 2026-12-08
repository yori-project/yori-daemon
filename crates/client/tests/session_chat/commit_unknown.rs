//! A `Commit` report the session's machine knows no commit for: refused
//! `CommitUnknown`, the home says the same epoch again as `Missed`, which the
//! machine acts on as any report. Against a daemon the test plays, whose device
//! lets this home in and then commits a change it can't take.

use super::played::Played;
use yori_client::fake::proto;
use yori_client::session_chat::DAMAGE_NEXT_COMMIT;

#[tokio::test]
async fn a_commit_report_the_machine_knows_no_commit_for_is_said_again_as_missed() {
    let Played { studio, chat: _chat, machine: mut played, client: _client } = Played::joined().await;
    // A commit this home can't take: it reports it, and the machine
    // knows no commit of that epoch.
    std::fs::write(studio.home.join("chat").join(DAMAGE_NEXT_COMMIT), b"").unwrap();
    let commit = played.commit();
    played.pass(proto::ChatPassed::ToChat(commit.into())).await;
    let reported = played.next_asked().await;
    let proto::ClientMsg::ChatCannotFollow { id, epoch: 1, why: proto::CannotFollow::Commit, .. } = reported else {
        panic!("not reported as a commit it couldn't take: {reported:?}")
    };
    played.refuse(id, proto::ChatRefusal::CommitUnknown).await;
    let again = played.next_asked().await;
    assert!(
        matches!(again, proto::ClientMsg::ChatCannotFollow { epoch: 1, why: proto::CannotFollow::Missed, .. }),
        "not said again as missed: {again:?}"
    );
}
