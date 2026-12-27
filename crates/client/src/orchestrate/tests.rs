use super::*;

fn k(c: char) -> proto::NamedKey {
    proto::NamedKey::Char(c)
}

fn press(key: proto::NamedKey, ctrl: bool, alt: bool, shift: bool) -> proto::KeyPress {
    proto::KeyPress { key, ctrl, alt, shift }
}

#[test]
fn keys_are_read_as_keys_toml_names_them() {
    let got = Keys::parse(&[
        "enter",
        "esc",
        "Tab",
        "backspace",
        "up",
        "pageup",
        "f5",
        "space",
        "ctrl-c",
        "alt-x",
        "shift-tab",
        "ctrl--",
        "[",
        "Escape",
    ])
    .unwrap();
    assert_eq!(
        got.0,
        [
            press(proto::NamedKey::Enter, false, false, false),
            press(proto::NamedKey::Escape, false, false, false),
            press(proto::NamedKey::Tab, false, false, false),
            press(proto::NamedKey::Backspace, false, false, false),
            press(proto::NamedKey::Up, false, false, false),
            press(proto::NamedKey::PageUp, false, false, false),
            press(proto::NamedKey::F(5), false, false, false),
            press(proto::NamedKey::Space, false, false, false),
            press(k('c'), true, false, false),
            press(k('x'), false, true, false),
            press(proto::NamedKey::Tab, false, false, true),
            press(k('-'), true, false, false),
            press(k('['), false, false, false),
            press(proto::NamedKey::Escape, false, false, false),
        ]
    );
}

#[test]
fn modifiers_go_together_in_any_order_and_a_lone_f_is_a_character() {
    let got = Keys::parse(&["Shift-Option-Ctrl-F12", "option-x", "f", "ctrl-shift--", " alt-enter "]).unwrap();
    assert_eq!(
        got.0,
        [
            press(proto::NamedKey::F(12), true, true, true),
            press(k('x'), false, true, false),
            press(k('f'), false, false, false),
            press(k('-'), true, false, true),
            press(proto::NamedKey::Enter, false, true, false),
        ]
    );
    for bad in ["fx", "f99", "meta-a"] {
        let e = Keys::parse(&[bad]).unwrap_err();
        assert!(e.starts_with(&format!("there is no key {bad:?}")), "{bad}: {e}");
    }
}

#[test]
fn an_unknown_key_refuses_them_all() {
    for bad in ["enterr", "f13", "f0", "hyper-c", "ctrl-", "é", "ctrl-pagedownn", ""] {
        let e = Keys::parse(&["enter", bad]).unwrap_err();
        assert!(e.contains("nothing was sent"), "{bad}: {e}");
    }
    let too_many = vec!["a"; proto::MAX_KEYS + 1];
    assert!(Keys::parse(&too_many).is_err());
}

fn terminal(state: TerminalState, agent: Option<(AgentState, u64, Option<u64>)>) -> Terminal {
    moved(state, agent, true)
}

fn moved(state: TerminalState, agent: Option<(AgentState, u64, Option<u64>)>, moved: bool) -> Terminal {
    Terminal {
        id: TerminalId::new("#1"),
        session: crate::SessionId::new("#2"),
        name: "1".into(),
        folder: None,
        command: "agent".into(),
        title: None,
        size: crate::Size::new(80, 24),
        state,
        driver: None,
        watchers: vec![],
        keep: false,
        program: None,
        started_by: None,
        agent: agent.map(|(state, turn, asked_at)| crate::Agent {
            state,
            needs: (state == AgentState::Blocked).then_some(AgentNeeds::Question),
            app: None,
            title: None,
            msg: None,
            progress: None,
            turn,
            held_when_heard: std::time::Duration::ZERO,
            heard: std::time::Instant::now(),
            seen: 0,
            asked_at,
            moved_since_asked: moved,
        }),
        parent: None,
        conversation: None,
        ports: Vec::new(),
        mic_ready: false,
    }
}

/// A wait is over once a turn owed since the last send
/// has ended, never before; at once when it needs you, failed or
/// ended; never, for a program that doesn't report, until it ends.
#[test]
fn a_wait_is_over_once_the_turn_owed_has_ended() {
    // Asked at turn 2: idle still at 2, not moved, owes a turn; working owes it.
    assert_eq!(settled(&moved(TerminalState::Running, Some((AgentState::Idle, 2, Some(2))), false)), None);
    assert_eq!(
        settled(&moved(TerminalState::Running, Some((AgentState::Done, 2, Some(2))), true)),
        Some(Waited::Finished),
        "moved into done without a turn (answered straight from blocked)"
    );
    assert_eq!(settled(&terminal(TerminalState::Running, Some((AgentState::Working, 2, Some(2))))), None);
    assert_eq!(
        settled(&terminal(TerminalState::Running, Some((AgentState::Done, 3, Some(2))))),
        Some(Waited::Finished)
    );
    assert_eq!(
        settled(&terminal(TerminalState::Running, Some((AgentState::Idle, 3, Some(2))))),
        Some(Waited::Finished)
    );
    // Never asked: over once it isn't working.
    assert_eq!(settled(&terminal(TerminalState::Running, Some((AgentState::Idle, 0, None)))), Some(Waited::Finished));
    // Needs you, failed: at once, owed or not.
    assert_eq!(
        settled(&terminal(TerminalState::Running, Some((AgentState::Blocked, 2, Some(2))))),
        Some(Waited::NeedsYou(Some(AgentNeeds::Question)))
    );
    assert_eq!(settled(&terminal(TerminalState::Running, Some((AgentState::Error, 2, Some(2))))), Some(Waited::Failed));
    // Blocked when asked, and not moved since: the asking answers it.
    assert_eq!(settled(&moved(TerminalState::Running, Some((AgentState::Blocked, 2, Some(2))), false)), None);
    assert_eq!(settled(&moved(TerminalState::Running, Some((AgentState::Error, 2, Some(2))), false)), None);
    assert_eq!(
        settled(&moved(TerminalState::Running, Some((AgentState::Blocked, 0, None)), false)),
        Some(Waited::NeedsYou(Some(AgentNeeds::Question))),
        "never asked: it needs you"
    );
    // Not reporting: only its end.
    assert_eq!(settled(&terminal(TerminalState::Running, None)), None);
    assert_eq!(
        settled(&terminal(TerminalState::Exited { code: Some(7), ended_by: None }, None)),
        Some(Waited::Exited(Some(7)))
    );
    assert_eq!(settled(&terminal(TerminalState::Lost, None)), Some(Waited::Exited(None)));
    assert_eq!(settled(&terminal(TerminalState::Unreachable, Some((AgentState::Working, 1, None)))), None);
}

/// Each outcome's exit code and value, and several
/// terminals' one outcome the most urgent of theirs.
#[test]
fn each_outcome_has_its_exit_code_and_several_take_the_most_urgent() {
    let all = [
        (Waited::Finished, 0, "finished"),
        (Waited::NeedsYou(None), 3, "needs_you"),
        (Waited::Failed, 4, "failed"),
        (Waited::Exited(Some(1)), 5, "exited"),
        (Waited::TimedOut, 124, "timed_out"),
    ];
    for (w, code, outcome) in &all {
        assert_eq!((w.code(), w.outcome()), (*code, *outcome));
    }
    assert_eq!(overall(&[Waited::Finished, Waited::Exited(None)]), Waited::Exited(None));
    assert_eq!(overall(&[Waited::Finished, Waited::NeedsYou(None), Waited::Failed]), Waited::NeedsYou(None));
    assert_eq!(overall(&[]), Waited::Finished, "nothing to wait for");
    assert!(Waited::Failed.ends_every_wait() && !Waited::Exited(None).ends_every_wait());
}

#[test]
fn each_refusal_has_its_value_and_words() {
    let kai = Person { name: "kai".into(), fingerprint: None, is_you: false, is_this_device: false };
    assert_eq!(Refusal::DrivenBy(kai.clone()).why(), "driven_by");
    assert_eq!(Refusal::DrivenBy(kai).words("api/2"), "kai drives api/2: nothing was sent");
    assert_eq!(Refusal::NotFound.why(), "not_found");
    assert_eq!(Refusal::Busy.words("api/2"), "someone is typing in api/2: nothing was sent");
    assert_eq!(Refusal::TooManyHelpers(32).why(), "too_many");
}
