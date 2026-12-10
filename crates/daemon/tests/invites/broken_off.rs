//! Joins that prove the key code and break off before the inviter is
//! asked: the joiner may know the six
//! digits by then, so each counts against the invite, however it ends.

use super::{Local, Scratch, WAIT, asked, daemon_in};
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use tokio::time::timeout;
use yori_daemon::{Daemon, Grant};
use yori_net::DeviceKey;
use yori_net::code::{EXPORTER_LABEL, KeyCode, Salt, proof};
use yori_net::join::Joining;
use yori_net::pair::{self, Hello, Msg, Purpose, Session, Side, Wire};
use yori_net::quic::{ALPN_PAIR, Connection, Dialer, Timers};
use yori_net::tls::Expect;
use yori_proto::{ClientMsg, InviteEnd, Role, ServerMsg};

/// How far a join goes before it breaks off.
#[derive(Clone, Copy)]
enum Until {
    Proved,
    HasTheNonce,
}

struct Invited {
    _daemon: Arc<Daemon>,
    _on: yori_daemon::network::OnTheNetwork,
    alice: Local,
    channel: u16,
    at: String,
    code: KeyCode,
}

impl Invited {
    async fn new(home: &Scratch) -> Invited {
        let (daemon, on, _) = daemon_in(&home.0).await;
        let mut alice = Local::new(&daemon, Grant::Machine).await;
        alice.session(&home.0, "pair").await;
        let (channel, _, code) = alice.invite("pair", Role::Editor, 600).await;
        let at = alice.listening().await[0].clone();
        Invited { _daemon: daemon, _on: on, alice, channel, at, code: KeyCode::parse(&code).unwrap() }
    }

    /// A join that goes as far as `until`, or why it was refused.
    async fn begins(&self, until: Until) -> Result<(Connection, Wire), String> {
        let key = DeviceKey::generate().unwrap();
        let dialer = Dialer::new(key.clone(), Timers::default());
        let at = std::slice::from_ref(&self.at);
        let conn = dialer.dial("studio", at, Expect::Any, ALPN_PAIR).await.unwrap();
        let (send, recv) = conn.open_stream().await.unwrap();
        let mut wire = Wire::new(conn.major().unwrap(), recv, send);
        let hello = Hello {
            purpose: Purpose::Join { tag: self.code.tag() },
            name: "mallory".into(),
            user: String::new(),
            addresses: Vec::new(),
            capabilities: Vec::new(),
        };
        wire.send(&Msg::Hello(hello)).await.unwrap();
        let Msg::Salt(salt) = wire.recv().await.unwrap() else { panic!("no salt") };
        let exported = conn.export(EXPORTER_LABEL).unwrap();
        let proved = proof(exported.expose(), &self.code.verifier(&Salt(salt)));
        wire.send(&Msg::Proof(proved)).await.unwrap();
        match wire.recv().await.unwrap() {
            Msg::Welcome(_) => {}
            Msg::Refused(why) => return Err(why),
            other => panic!("{} where Welcome was due", other.kind()),
        }
        wire.recv_home_relay().await.unwrap();
        if matches!(until, Until::HasTheNonce) {
            let session = Session::of(&conn, Side::Dialer, key.public()).unwrap();
            let mine = pair::nonce().unwrap();
            wire.send(&Msg::Commit(pair::commitment(&session, &mine))).await.unwrap();
            assert!(matches!(wire.recv().await.unwrap(), Msg::Nonce(_)));
        }
        Ok((conn, wire))
    }

    /// A join that went as far as `until`, and waits, once the one before it
    /// has let the invite go.
    async fn begun(&self, until: Until) -> (Connection, Wire) {
        let begun = async {
            loop {
                match self.begins(until).await {
                    Ok(begun) => return begun,
                    Err(why) if why.contains("someone else is joining") => {
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                    }
                    Err(why) => panic!("refused: {why}"),
                }
            }
        };
        timeout(WAIT, begun).await.expect("the invite was never let go")
    }

    /// A join at its confirmation, the inviter asked: its id, and the joiner.
    async fn asked_about(&mut self) -> (u64, Joining) {
        let dialer = Dialer::new(DeviceKey::generate().unwrap(), Timers::default());
        let at = std::slice::from_ref(&self.at);
        let joining = timeout(WAIT, Joining::begin(&dialer, at, &self.code, "kai")).await.unwrap().unwrap();
        let (join, _, _) = asked(&mut self.alice, self.channel).await;
        (join, joining)
    }

    async fn answers(&mut self, join: u64, yes: bool) {
        self.alice.ask_on(self.channel, |id| ClientMsg::ConfirmJoin { id, join, yes }).await;
    }

    /// The inviter's next word on its channel, with nobody asked about.
    async fn told(&mut self) -> ServerMsg {
        let word = self.alice.next_on(self.channel, |m| match m {
            ServerMsg::JoinAsked { .. } => panic!("asked about a join that broke off"),
            ServerMsg::PairNotice { .. } | ServerMsg::InviteOver { .. } => Some(m.clone()),
            _ => None,
        });
        timeout(WAIT, word).await.expect("the inviter was told nothing")
    }

    /// A join broken off at `until`, and the inviter told of it.
    async fn breaks_off(&mut self, until: Until) {
        let (conn, wire) = self.begun(until).await;
        drop(wire);
        conn.close();
        let told = self.told().await;
        assert!(
            matches!(&told, ServerMsg::PairNotice { why } if why.contains("ended before you answered")),
            "{told:?}"
        );
    }
}

async fn three_revoke_it(until: Until) {
    let home = Scratch::new();
    let mut invited = Invited::new(&home).await;
    for n in 1..=3 {
        invited.breaks_off(until).await;
        if n < 3 {
            assert_eq!(invited.alice.invites().await[0].failures, n);
        }
    }
    let over = invited.told().await;
    assert!(matches!(over, ServerMsg::InviteOver { how: InviteEnd::Failed }), "{over:?}");
    assert!(invited.alice.invites().await.is_empty());
}

#[tokio::test]
async fn three_joins_that_break_off_once_they_can_know_the_digits_revoke_the_invite() {
    three_revoke_it(Until::HasTheNonce).await;
}

#[tokio::test]
async fn three_joins_that_break_off_once_they_proved_the_code_revoke_the_invite() {
    three_revoke_it(Until::Proved).await;
}

#[tokio::test]
async fn a_join_that_stalls_in_the_exchange_counts_once_its_time_is_up() {
    yori_proto::timers::use_short();
    let home = Scratch::new();
    let mut invited = Invited::new(&home).await;
    let _stalled = invited.begun(Until::HasTheNonce).await;
    let told = invited.told().await;
    assert!(matches!(&told, ServerMsg::PairNotice { why } if why.contains("ended before you answered")), "{told:?}");
    assert_eq!(invited.alice.invites().await[0].failures, 1);
}

#[tokio::test]
async fn a_join_after_two_that_broke_off_is_still_let_in() {
    let home = Scratch::new();
    let mut invited = Invited::new(&home).await;
    invited.breaks_off(Until::HasTheNonce).await;
    invited.breaks_off(Until::Proved).await;
    let (join, joining) = invited.asked_about().await;
    let confirming = tokio::spawn(joining.confirm(true));
    invited.answers(join, true).await;
    timeout(WAIT, confirming).await.unwrap().unwrap().unwrap();
}

#[tokio::test]
async fn a_join_that_cant_be_written_down_is_refused_before_it_gets_anything() {
    // SAFETY: geteuid has no memory effects. Root writes into a read-only folder anyway.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: root writes into any folder");
        return;
    }
    let home = Scratch::new();
    let mut invited = Invited::new(&home).await;
    let may = |mode| std::fs::set_permissions(&home.0, std::fs::Permissions::from_mode(mode)).unwrap();
    may(0o500);
    // Its proof is answered with the refusal itself, not with `Welcome`.
    let refused = invited.begins(Until::Proved).await.err();
    may(0o700);
    assert!(refused.as_ref().is_some_and(|why| why.contains("couldn't write the join down")), "{refused:?}");
    assert_eq!(invited.alice.invites().await[0].failures, 0);
    invited.breaks_off(Until::Proved).await;
    assert_eq!(invited.alice.invites().await[0].failures, 1, "it can be written again");
}

#[tokio::test]
async fn whoever_waits_again_is_told_of_a_join_that_ended_unanswered() {
    let home = Scratch::new();
    let mut invited = Invited::new(&home).await;
    let invite = invited.alice.invites().await[0].id;
    let (conn, wire) = invited.begun(Until::HasTheNonce).await;
    // The connection that waited goes, and another takes over meanwhile.
    yori_proto::send_on(&mut invited.alice.wr, invited.channel, &ClientMsg::Close).await.unwrap();
    let mut again = Local::new(&invited._daemon, Grant::Machine).await;
    let (channel, waiting) = again.ask(|id| ClientMsg::InviteWait { id, invite }).await;
    assert!(matches!(waiting, ServerMsg::Inviting { .. }), "{waiting:?}");
    drop(wire);
    conn.close();
    let told = again.next_on(channel, |m| match m {
        ServerMsg::PairNotice { why } => Some(why.clone()),
        _ => None,
    });
    let why = timeout(WAIT, told).await.unwrap();
    assert!(why.contains("counts against the key code"), "{why}");
}

#[tokio::test]
async fn a_join_whose_inviter_stops_waiting_counts() {
    let home = Scratch::new();
    let mut invited = Invited::new(&home).await;
    let (_join, joining) = invited.asked_about().await;
    let confirming = tokio::spawn(joining.confirm(true));
    yori_proto::send_on(&mut invited.alice.wr, invited.channel, &ClientMsg::Close).await.unwrap();
    let why = timeout(WAIT, confirming).await.unwrap().unwrap().expect_err("let in").to_string();
    assert!(why.contains("stopped waiting"), "{why}");
    assert_eq!(invited.alice.invites().await[0].failures, 1);
}

#[tokio::test]
async fn a_retry_straight_after_the_inviters_no_is_asked_about() {
    let home = Scratch::new();
    let mut invited = Invited::new(&home).await;
    for _ in 0..2 {
        let (join, joining) = invited.asked_about().await;
        let confirming = tokio::spawn(joining.confirm(true));
        invited.answers(join, false).await;
        timeout(WAIT, confirming).await.unwrap().unwrap().expect_err("let in");
    }
    // The third, the last, may still be let in.
    let (join, joining) = invited.asked_about().await;
    let confirming = tokio::spawn(joining.confirm(true));
    invited.answers(join, true).await;
    timeout(WAIT, confirming).await.unwrap().unwrap().expect("let in");
}

#[tokio::test]
async fn a_join_is_on_disk_before_its_joiner_is_given_anything() {
    let home = Scratch::new();
    let invited = Invited::new(&home).await;
    for taken in 1..=3 {
        let begun = invited.begun(Until::Proved).await;
        let yori_net::trust::TrustLoad::Read(kept) = yori_net::trust::load(&home.0) else { panic!("no store") };
        assert_eq!(kept.invites[0].failures, taken);
        drop(begun);
    }
}

#[tokio::test]
async fn the_inviters_no_frees_the_invite_before_the_joiner_hears_it() {
    let home = Scratch::new();
    let mut invited = Invited::new(&home).await;
    let letting_go = invited._daemon.pause_before_letting_go();
    let (join, joining) = invited.asked_about().await;
    let mut confirming = tokio::spawn(joining.confirm(true));
    invited.answers(join, false).await;
    timeout(WAIT, letting_go.reached.notified()).await.expect("the join never failed");
    let early = timeout(std::time::Duration::from_millis(300), &mut confirming).await;
    assert!(early.is_err(), "the joiner heard no while the invite was still held: {early:?}");
    letting_go.go.notify_one();
    timeout(WAIT, confirming).await.unwrap().unwrap().expect_err("let in");
}
