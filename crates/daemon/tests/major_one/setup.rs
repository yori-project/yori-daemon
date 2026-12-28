//! Who may ask about setting up a machine, and which answers are kept. These
//! daemons' homes are scratch ones, so no agent's settings are ever touched.

use super::*;
use yori_net::DeviceKey;
use yori_proto::Refusal;
use yori_proto::setup::{Answer, Ask, Reply, StepAnswer};

const SETUP: [&str; 2] = [capability::SESSIONS, capability::SETUP];

fn answer(step: &str, revision: u32, answer: Answer) -> StepAnswer {
    StepAnswer { step: step.into(), revision, answer }
}

fn answers(given: Vec<StepAnswer>) -> Ask {
    Ask::Answer { answers: given, environment: Vec::new() }
}

async fn ask(who: &mut One, ask: Ask) -> ServerMsg {
    who.ask(|id| ClientMsg::Setup { id, ask }).await
}

fn kept(home: &Scratch) -> Option<Vec<u8>> {
    std::fs::read(home.0.join("state/setup.state")).ok()
}

#[tokio::test]
async fn only_an_owner_may_ask_anything_about_setting_up() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let yes = || answers(vec![answer("agents", 1, Answer::SetUp)]);
    for role in [Role::Editor, Role::Viewer] {
        let let_in = LetIn::Granted(Grant::sessions([(1, role)]));
        let mut member = One::let_in_listing(&daemon, let_in, 1 << 20, &SETUP).await;
        for asked in [Ask::Watch, Ask::Plan { step: "agents".into(), environment: Vec::new() }, yes()] {
            let told = ask(&mut member, asked.clone()).await;
            let refused = matches!(told, ServerMsg::Refused { refusal: Refusal::NotAllowed, .. });
            assert!(refused, "{role:?}, {asked:?}: {told:?}");
        }
    }
    assert_eq!(kept(&home), None);
}

#[tokio::test]
async fn answers_are_kept_together_and_only_for_what_the_person_was_shown() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SETUP).await;
    let good = || answer("agents", 1, Answer::NotNow);

    let told = ask(&mut kai, answers(vec![good(), answer("agents", 2, Answer::SetUp)])).await;
    assert!(matches!(told, ServerMsg::Setup { reply: Reply::StepChanged, .. }), "{told:?}");
    let told = ask(&mut kai, answers(vec![good(), answer("no-such-step", 1, Answer::SetUp)])).await;
    assert!(matches!(told, ServerMsg::Refused { refusal: Refusal::NotFound, .. }), "{told:?}");
    assert_eq!(kept(&home), None, "not even the one that was right");

    let told = ask(&mut kai, answers(vec![good()])).await;
    assert!(matches!(told, ServerMsg::Done { .. }), "{told:?}");
    assert!(kept(&home).is_some());
}

#[tokio::test]
async fn a_record_that_cant_be_read_is_left_alone_and_nothing_is_answered_over_it() {
    let home = Scratch::new();
    std::fs::create_dir_all(home.0.join("state")).unwrap();
    let later = [99u32.to_be_bytes().to_vec(), b"a later release's".to_vec()].concat();
    for theirs in [later, b"x".to_vec()] {
        std::fs::write(home.0.join("state/setup.state"), &theirs).unwrap();
        let daemon = daemon_in(&home).await;
        let mut kai = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SETUP).await;
        let told = ask(&mut kai, answers(vec![answer("agents", 1, Answer::SetUp)])).await;
        assert!(matches!(&told, ServerMsg::Error { message, .. } if message.contains("can't keep")), "{told:?}");
        assert_eq!(kept(&home).unwrap(), theirs);
    }
}

/// The step can't apply in a home with no `yori` in it, so its work stays in
/// the record.
#[tokio::test]
async fn only_a_caller_on_this_machine_is_heeded_about_its_environment() {
    let laptop = DeviceKey::generate().unwrap().public();
    for (far, heeded) in [(false, true), (true, false)] {
        let home = Scratch::new();
        let daemon = daemon_in(&home).await;
        let mut alice = One::owner(&daemon).await;
        let add = |id| ClientMsg::TrustAdd { id, key: *laptop.as_bytes(), name: "laptop".into() };
        assert!(matches!(alice.ask(add).await, ServerMsg::Trusted { .. }));
        let let_in = if far { LetIn::Admitted(daemon.admit(&laptop).unwrap()) } else { LetIn::Granted(Grant::Machine) };
        let mut kai = One::let_in_listing(&daemon, let_in, 1 << 20, &SETUP).await;
        let environment = vec![("PATH".to_string(), b"/kais/own/bin".to_vec())];
        let asked = Ask::Answer { answers: vec![answer("agents", 1, Answer::SetUp)], environment };
        let told = ask(&mut kai, asked).await;
        assert!(matches!(told, ServerMsg::Done { .. }), "{told:?}");
        let kept = kept(&home).unwrap();
        assert_eq!(kept.windows(13).any(|bytes| bytes == b"/kais/own/bin"), heeded, "over the network: {far}");
    }
}

#[tokio::test]
async fn a_value_too_long_to_heed_is_refused_not_left_out() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::let_in_listing(&daemon, LetIn::Granted(Grant::Machine), 1 << 20, &SETUP).await;
    let environment = vec![("PATH".to_string(), vec![b'/'; (32 << 10) + 1])];
    let told = ask(&mut kai, Ask::Answer { answers: vec![answer("agents", 1, Answer::SetUp)], environment }).await;
    assert!(matches!(&told, ServerMsg::Error { message, .. } if message.contains("PATH")), "{told:?}");
    assert_eq!(kept(&home), None);
}
