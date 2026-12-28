use super::*;

fn after(answers: &[(Answer, u32)]) -> Wanted {
    let mut wanted = Wanted::default();
    for (answer, revision) in answers {
        wanted.answer(answer.clone(), *revision, Environment::new());
    }
    wanted
}

#[test]
fn each_standing_is_told_when_its_row_says() {
    let quiet = |wanted: &Wanted| wanted.standing(1, false, false);
    let nobody = Wanted::default();
    assert_eq!(nobody.standing(1, true, false), Standing::NeedsSetup);
    assert_eq!(quiet(&nobody), Standing::NotNow, "one that never asks");
    assert_eq!(nobody.standing(1, true, true), Standing::Working);
    assert_eq!(after(&[(Answer::NotNow, 1)]).standing(1, true, false), Standing::NotNow);
    assert_eq!(after(&[(Answer::NotNow, 1)]).standing(2, true, false), Standing::NeedsSetup);
    assert_eq!(after(&[(Answer::SetUp, 1)]).standing(1, true, false), Standing::Failed, "agreed, and not done");
}

#[test]
fn how_a_persons_own_settings_are_is_no_failure() {
    let key = PartKey { item: "a".into(), part: "tools".into(), file: "/f".into() };
    let with = |reason| Wanted { agreed: 1, failures: vec![Failure { key: key.clone(), reason }], ..Wanted::default() };
    for reason in [Reason::Foreign, Reason::HasComments, Reason::NeedsProgram("jq".into())] {
        assert_eq!(with(reason).standing(1, true, false), Standing::SetUp { more: false });
    }
    assert_eq!(with(Reason::Unreadable).standing(1, true, false), Standing::Failed);
}

#[test]
fn an_answer_after_a_downgrade_never_lowers_what_was_answered() {
    let wanted = after(&[(Answer::SetUp, 2), (Answer::SetUp, 1), (Answer::NotNow, 1)]);
    assert_eq!((wanted.agreed, wanted.standing(2, true, false)), (2, Standing::Failed), "never asked again");
    assert_eq!(after(&[(Answer::NotNow, 2), (Answer::NotNow, 1)]).declined, 2);
}

#[test]
fn a_retry_never_turns_a_removal_into_anything_else() {
    let wanted = after(&[(Answer::SetUp, 1), (Answer::Remove, 1), (Answer::Retry, 1)]);
    assert_eq!((wanted.agreed, wanted.pending), (0, Some(Pending::Remove)));
}

#[test]
fn work_is_done_with_the_environment_of_the_one_who_asked_for_it() {
    let said = |folder: &str| Environment::from([("FOLDER".to_string(), folder.into())]);
    let mut wanted = Wanted::default();
    wanted.answer(Answer::SetUp, 1, said("a"));
    for joining in [Answer::Retry, Answer::Undo(["x".to_string()].into()), Answer::NotNow, Answer::Told([].into())] {
        wanted.answer(joining, 1, said("b"));
        assert_eq!(wanted.caller, said("a"), "it started no work of its own");
    }
    wanted.answer(Answer::SetUp, 1, Environment::new());
    assert_eq!(wanted.caller, Environment::new(), "never another caller's");
    wanted.answer(Answer::Remove, 1, said("c"));
    let nothing = Outcome { parts: [].into(), failures: Vec::new(), added: [].into(), finished: true };
    wanted.take_in(nothing.clone(), wanted.change - 1);
    assert_eq!(wanted.caller, said("c"), "work of the answer before");
    wanted.take_in(nothing, wanted.change);
    assert_eq!((wanted.pending, wanted.caller), (None, Environment::new()));
}
