use super::*;
use serde_json::json;

const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const NEXT: &str = "22222222-2222-4222-8222-222222222222";

#[test]
fn accepts_only_interactive_starts_and_whole_uuid_arguments() {
    for name in ["claude", "codex", "agy"] {
        let agent = agent::named(name).unwrap();
        assert!(matches!(agent.interactive(&[]), Some(Interactive::Unidentified)));
        let resume = agent.resume.as_bytes().to_vec();
        assert_eq!(agent.interactive(std::slice::from_ref(&resume)).is_some(), agent.picker);
        assert!(
            matches!(agent.interactive(&[resume.clone(), FIRST.as_bytes().to_vec()]), Some(Interactive::Exact(id)) if id == FIRST)
        );
        for rejected in ["", "--last", "-p", "a name", "../path", ";echo", "not-a-uuid"] {
            assert!(agent.interactive(&[resume.clone(), rejected.as_bytes().to_vec()]).is_none());
        }
        assert!(agent.interactive(&[resume, FIRST.as_bytes().to_vec(), b"extra".to_vec()]).is_none());
        for arg in ["exec", "--print", "--dangerously-skip-permissions", "prompt"] {
            assert!(agent.interactive(&[arg.as_bytes().to_vec()]).is_none());
        }
    }
    assert!(agent::named("other").is_none());
}

#[test]
fn reads_only_top_level_unambiguous_hook_ids() {
    let read = |input| hook::reported(&serde_json::to_vec(&input).unwrap());
    for report in [
        json!({"session_id": FIRST, "hook_event_name":"SessionStart", "transcript_path":"ignored"}),
        json!({"conversationId": FIRST, "rootConversationId": FIRST, "hookEventName":"SessionStart"}),
        json!({"session_id": FIRST, "conversation_id": FIRST}),
    ] {
        assert_eq!(read(report).as_deref(), Some(FIRST));
    }
    for rejected in [
        json!({"agent_id": "child", "session_id": FIRST}),
        json!({"agent_type": "child", "session_id": FIRST}),
        json!({"session_id": FIRST, "conversation_id": NEXT}),
        json!({"conversationId": FIRST, "rootConversationId": NEXT}),
        json!({"conversation_id": "--last"}),
        json!({"session_id": FIRST, "ignored": "x".repeat(65536)}),
        json!({"session_id": 1}),
    ] {
        assert_eq!(read(rejected), None);
    }
    assert_eq!(hook::reported(b"bad"), None);
}

#[test]
fn matching_updates_win_but_foreign_stale_or_ended_launches_never_supply_an_id() {
    let scratch = super::super::tests::Scratch::new("kept-chat");
    let home = &scratch.0;
    crate::state::make_dir(home).unwrap();
    let hash = TokenHash::of("first");
    let files = Files::new(home, hash);
    let process = Process { group: 12, started: 35 };
    let mut report = Report { process, agent: "codex".into(), id: NEXT.into() };
    files.remember(&report).unwrap();
    assert!(saved(home, hash).is_none());
    let mut active = Active { process, agent: "codex".into(), id: Some(FIRST.into()) };
    files.observe(&active).unwrap();
    assert_eq!(saved(home, hash).unwrap().id.as_deref(), Some(NEXT));
    assert!(saved(home, TokenHash::of("another")).is_none());
    report.process.started += 1;
    files.remember(&report).unwrap();
    assert_eq!(saved(home, hash).unwrap().id.as_deref(), Some(FIRST));
    active.id = None;
    files.observe(&active).unwrap();
    assert!(saved(home, hash).unwrap().id.is_none());
    active.agent = "antigravity".into();
    files.observe(&active).unwrap();
    assert!(saved(home, hash).is_none());
    active.id = Some("--continue".into());
    files.observe(&active).unwrap();
    assert!(saved(home, hash).is_none());
    active.id = Some(FIRST.into());
    files.observe(&active).unwrap();
    prune(home, vec![hash]).unwrap();
    assert_eq!(saved(home, hash).unwrap().id.as_deref(), Some(FIRST));
    files.clear_active().unwrap();
    assert!(saved(home, hash).is_none());
    prune(home, vec![]).unwrap();
    assert!(files.report().is_none());
}
