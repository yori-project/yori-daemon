//! A joiner whose invite stops letting anyone in while its join is in
//! progress (#232): withdrawn, expired, or revoked by its third failed
//! join, the invite being the machine's only reason to listen. The
//! machine goes on listening until the joiner's connection has closed,
//! and the joiner is told how its invite ended, never left with a broken
//! connection nor told the codes didn't match.

use super::{Local, Scratch, WAIT, asked, daemon_in};
use std::sync::Arc;
use tokio::time::timeout;
use yori_daemon::{Daemon, Grant};
use yori_net::DeviceKey;
use yori_net::code::KeyCode;
use yori_net::join::Joining;
use yori_net::quic::{Dialer, Timers};
use yori_proto::{ClientMsg, InviteEnd, Role, ServerMsg};

/// A machine with one session and one invite to it for `expires`
/// seconds, waited on by Alice.
struct Invited {
    _daemon: Arc<Daemon>,
    _on: yori_daemon::network::OnTheNetwork,
    alice: Local,
    channel: u16,
    at: String,
    code: KeyCode,
}

impl Invited {
    async fn new(home: &Scratch, expires: u32) -> Invited {
        let (daemon, on, _) = daemon_in(&home.0).await;
        let mut alice = Local::new(&daemon, Grant::Machine).await;
        alice.session(&home.0, "pair").await;
        let (channel, _, code) = alice.invite("pair", Role::Editor, expires).await;
        let at = alice.listening().await[0].clone();
        Invited { _daemon: daemon, _on: on, alice, channel, at, code: KeyCode::parse(&code).unwrap() }
    }

    /// A joiner at its confirmation, Alice asked: its join, not confirmed
    /// yet, and the join's id.
    async fn joining(&mut self) -> (Joining, u64) {
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
        let at = std::slice::from_ref(&self.at);
        let joining = timeout(WAIT, Joining::begin(&dialer, at, &self.code, "kai")).await.unwrap().unwrap();
        let (join, _, _) = asked(&mut self.alice, self.channel).await;
        (joining, join)
    }

    /// Alice says no to `join`.
    async fn refuse(&mut self, join: u64) {
        self.alice.ask_on(self.channel, |id| ClientMsg::ConfirmJoin { id, join, yes: false }).await;
    }

    /// How the invite ended, as Alice is told.
    async fn ended(&mut self) -> InviteEnd {
        let how = self.alice.next_on(self.channel, |m| match m {
            ServerMsg::InviteOver { how } => Some(how.clone()),
            _ => None,
        });
        timeout(WAIT, how).await.unwrap()
    }
}

/// The joiner confirms, and is told why nothing was recorded.
async fn told(joining: Joining) -> String {
    timeout(WAIT, joining.confirm(true)).await.unwrap().expect_err("let in").to_string()
}

#[tokio::test]
async fn a_joiner_whose_invite_is_withdrawn_is_told_so_while_the_machine_listens() {
    let home = Scratch::new();
    let mut invited = Invited::new(&home, 600).await;
    let (joining, _) = invited.joining().await;
    let invite = invited.alice.invites().await[0].id;
    let (_, done) = invited.alice.ask(|id| ClientMsg::InviteRemove { id, invite }).await;
    assert!(matches!(done, ServerMsg::Done { .. }), "{done:?}");
    assert_eq!(invited.ended().await, InviteEnd::Revoked);
    assert!(!invited.alice.listening().await.is_empty(), "stopped listening before the joiner was told");
    let why = told(joining).await;
    assert!(why.contains("took the invite away") && why.contains("nothing was recorded"), "{why}");
}

#[tokio::test]
async fn a_joiner_whose_invite_expires_is_told_so_while_the_machine_listens() {
    let home = Scratch::new();
    let mut invited = Invited::new(&home, 3).await;
    let (joining, _) = invited.joining().await;
    assert_eq!(invited.ended().await, InviteEnd::Expired);
    assert!(!invited.alice.listening().await.is_empty(), "stopped listening before the joiner was told");
    let why = told(joining).await;
    assert!(why.contains("the invite expired") && why.contains("nothing was recorded"), "{why}");
}

#[tokio::test]
async fn a_joiner_whose_failed_join_revokes_the_invite_is_told_why_while_the_machine_listens() {
    let home = Scratch::new();
    let mut invited = Invited::new(&home, 600).await;
    // Two joins with it fail first.
    for _ in 0..2 {
        let (joining, join) = invited.joining().await;
        let confirming = tokio::spawn(joining.confirm(true));
        invited.refuse(join).await;
        timeout(WAIT, confirming).await.unwrap().unwrap().expect_err("let in");
    }
    // The third: Alice says no before the joiner answers.
    let (joining, join) = invited.joining().await;
    invited.refuse(join).await;
    assert_eq!(invited.ended().await, InviteEnd::Failed);
    assert!(!invited.alice.listening().await.is_empty(), "stopped listening before the joiner was told");
    let why = told(joining).await;
    assert!(why.contains("the codes didn't match: nothing was recorded"), "{why}");
}
