use super::*;
use serde_json::json;

const FIRST: &str = "abcdef11-1111-4111-8111-111111111111";
const NEXT: &str = "fedcba22-2222-4222-8222-222222222222";

#[test]
fn fork_launches_never_show_the_private_parent_id() {
    for command in [vec!["/opt/bin/codex", "fork", FIRST], vec!["/opt/bin/claude", "--resume", FIRST, "--fork-session"]]
    {
        let command: Vec<_> = command.into_iter().map(str::to_owned).collect();
        assert!(!fork_command_shown(&command).unwrap().contains(FIRST));
        assert!(!crate::start_terminal::shown(&Some(command.clone())).contains(FIRST));
        let agent = agent::named(Path::new(&command[0]).file_name().unwrap().to_str().unwrap()).unwrap();
        assert_eq!(agent.fork_command(command[0].clone(), FIRST).unwrap(), command);
        let args: Vec<_> = command[1..].iter().map(|s| s.as_bytes().to_vec()).collect();
        assert!(matches!(agent.interactive(&args), Some(Interactive::Fork(_))));
    }
    for command in [
        vec!["codex", "fork", "--last"],
        vec!["claude", "--resume", FIRST],
        vec!["agy", "--resume", FIRST, "--fork-session"],
        vec!["codex", "fork", FIRST, "extra"],
    ] {
        let command: Vec<_> = command.into_iter().map(str::to_owned).collect();
        assert!(fork_origin(&command).is_none());
        assert!(fork_command_shown(&command).is_none());
    }
}

#[test]
fn fork_recovery_rejects_a_hook_repeating_its_parent() {
    let scratch = super::super::tests::Scratch::new("fork-chat");
    let home = &scratch.0;
    crate::state::make_dir(home).unwrap();
    let hash = TokenHash::of("fork");
    let files = Files::new(home, hash);
    let process = Process { group: 12, started: 35 };
    let active = serde_json::from_value(json!({
        "process": {"group": 12, "started": 35},
        "agent": {"name": "codex", "fork_parent": FIRST.to_uppercase()}, "id": null,
    }))
    .unwrap();
    files.observe(&active).unwrap();
    files.remember(&Report { process, agent: "codex".into(), id: FIRST.into() }).unwrap();
    assert!(saved(home, hash).unwrap().id.is_none());
    files.remember(&Report { process, agent: "codex".into(), id: NEXT.to_uppercase() }).unwrap();
    assert_eq!(saved(home, hash).unwrap().id.as_deref(), Some(NEXT));
    files.remember(&Report { process, agent: "codex".into(), id: FIRST.to_uppercase() }).unwrap();
    assert!(saved(home, hash).unwrap().id.is_none());
}

#[test]
fn only_ordinary_observations_are_readable_by_the_old_decoder() {
    #[derive(Deserialize)]
    struct Old {
        process: Process,
        agent: String,
        id: Option<String>,
    }
    let old_saved = |value, report: Option<Report>| {
        let active: Old = serde_json::from_value(value).ok()?;
        let report = report.filter(|report| report.process == active.process && report.agent == active.agent);
        report.map(|report| report.id).or(active.id)
    };
    let mut record = json!({"process": {"group": 1, "started": 2}, "agent": "codex", "id": FIRST});
    let roundtrip = |value| serde_json::to_value(serde_json::from_value::<Active>(value).unwrap()).unwrap();
    assert_eq!(serde_json::from_value::<Old>(roundtrip(record.clone())).unwrap().agent, "codex");
    assert_eq!(old_saved(roundtrip(record.clone()), None).as_deref(), Some(FIRST));
    record["agent"] = json!({"name": "codex", "fork_parent": FIRST});
    assert!(serde_json::from_value::<Old>(roundtrip(record.clone())).is_err());
    for child in [None, Some(FIRST), Some(NEXT)] {
        let report =
            child.map(|id| Report { process: Process { group: 1, started: 2 }, agent: "codex".into(), id: id.into() });
        assert!(old_saved(roundtrip(record.clone()), report).is_none());
    }
    for invalid in [json!(""), json!("--last"), json!(null), json!(42)] {
        record["agent"]["fork_parent"] = invalid;
        assert!(serde_json::from_value::<Active>(record.clone()).is_err());
    }
    record["agent"] = json!({"name": "codex"});
    assert!(serde_json::from_value::<Active>(record).is_err());
    let misplaced = json!({"process": {"group": 1, "started": 2}, "agent": "codex", "fork_parent": FIRST});
    assert!(serde_json::from_value::<Active>(misplaced).is_err());
}

#[test]
fn an_unwritable_fork_observation_never_downgrades_to_an_ordinary_chat() {
    let scratch = super::super::tests::Scratch::new("fork-write");
    let home = &scratch.0;
    crate::state::make_dir(home).unwrap();
    let hash = TokenHash::of("unwritable");
    let command = ["codex", "fork", FIRST].map(String::from);
    let files = Files::for_launch(home, hash, &command, &[]).unwrap();
    let process = Process { group: 12, started: 35 };
    let active = Active {
        process,
        image: None,
        agent: ObservedAgent::Fork { name: "codex".into(), fork_parent: fork_origin(&command).unwrap() },
        id: None,
    };
    files.remember(&Report { process, agent: "codex".into(), id: FIRST.into() }).unwrap();
    let path = home.join("state/kept-chats").join(format!("{}.active", crate::terminal_token::hex(&hash.0)));
    std::fs::create_dir(&path).unwrap();
    assert!(files.observe(&active).is_err());
    assert!(saved(home, hash).is_none());
    std::fs::remove_dir(&path).unwrap();
    files.observe(&active).unwrap();
    assert!(saved(home, hash).unwrap().id.is_none());
    std::fs::write(path, br#"{"process":{"group":12,"started":35},"agent":{"name":"codex"},"id":null}"#).unwrap();
    assert!(saved(home, hash).is_none());
}

#[test]
fn a_fork_keeps_its_exclusion_after_recovery_and_a_foreground_change() {
    let scratch = super::super::tests::Scratch::new("fork-launch");
    let home = &scratch.0;
    crate::state::make_dir(home).unwrap();
    let hash = TokenHash::of("native");
    let command = ["claude", "--resume", FIRST, "--fork-session"].map(String::from);
    let files = Files::for_launch(home, hash, &command, &[]).unwrap();
    let observed = |files: &Files, group, command: &[String]| {
        let image = Image { started: Some(42), comm: Some(b"claude".to_vec()), exe: Some(b"/bin/claude".to_vec()) };
        let seen = Seen { image, program: yori_proto::Program { name: "claude".into(), script: None } };
        let args: Vec<_> = command.iter().map(|s| s.as_bytes().to_vec()).collect();
        let active = observe(group, &seen, recognise(&seen).unwrap(), &args, files.exclusion.as_ref()).unwrap();
        files.observe(&active).unwrap();
        active.process
    };
    let process = observed(&files, 12, &command);
    assert!(saved(home, hash).unwrap().id.is_none());
    let report = |process, id: &str| Report { process, agent: "claude-code".into(), id: id.to_uppercase() };
    files.remember(&report(process, NEXT)).unwrap();
    let mut chat = saved(home, hash).unwrap();
    files.clear().unwrap();
    for token in ["recovered", "recovered-again"] {
        let hash = TokenHash::of(token);
        let env = [chat.exclusion.unwrap().environment()];
        assert_eq!(env[0].1, FIRST);
        let resume = ["claude", "--resume", chat.id.as_deref().unwrap()].map(String::from);
        let files = Files::for_launch(home, hash, &resume, &env).unwrap();
        let process = observed(&files, 13, &resume);
        assert_eq!(saved(home, hash).unwrap().id.as_deref(), Some(NEXT));
        files.remember(&report(process, FIRST)).unwrap();
        assert!(saved(home, hash).unwrap().id.is_none());
        observed(&files, 14, &["claude".into(), "--resume".into(), FIRST.to_uppercase()]);
        assert!(saved(home, hash).unwrap().id.is_none());
        let next = observed(&files, 15, &["claude".into(), "--resume".into()]);
        files.remember(&report(next, FIRST)).unwrap();
        assert!(saved(home, hash).unwrap().id.is_none());
        files.remember(&report(next, NEXT)).unwrap();
        chat = saved(home, hash).unwrap();
        assert_eq!(chat.id.as_deref(), Some(NEXT));
        files.clear().unwrap();
    }
    for invalid in ["not-an-id", NEXT] {
        let env = [(EXCLUSION_ENV.into(), invalid.into())];
        assert!(Files::for_launch(home, hash, &command, &env).is_err());
    }
}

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
fn accepts_guarded_initial_prompts_and_rejects_extra_flags() {
    let bytes = |items: &[&str]| -> Vec<Vec<u8>> { items.iter().map(|s| s.as_bytes().to_vec()).collect() };
    let claude = agent::named("claude").unwrap();
    assert!(matches!(
        claude.interactive(&bytes(&["--session-id", FIRST, "--", "fix the tests"])),
        Some(Interactive::Exact(id)) if id == FIRST
    ));
    assert!(matches!(claude.interactive(&bytes(&["--", "fix the tests"])), Some(Interactive::Unidentified)));
    assert!(claude.interactive(&bytes(&["--resume", FIRST, "--", "fix the tests"])).is_none());
    assert!(claude.interactive(&bytes(&["--print", "--", "fix the tests"])).is_none());
    assert!(claude.interactive(&bytes(&["--session-id", FIRST, "--", ""])).is_none());
    assert!(claude.interactive(&bytes(&["--session-id", FIRST, "--", "fix", "--print"])).is_none());

    let codex = agent::named("codex").unwrap();
    assert!(matches!(codex.interactive(&bytes(&["--", "fix the tests"])), Some(Interactive::Unidentified)));
    assert!(codex.interactive(&bytes(&["--dangerously-skip-permissions", "--", "fix"])).is_none());

    let agy = agent::named("agy").unwrap();
    assert!(matches!(
        agy.interactive(&bytes(&["--prompt-interactive", "fix the tests"])),
        Some(Interactive::Unidentified)
    ));
    assert!(matches!(
        agy.interactive(&bytes(&["--conversation", FIRST, "--prompt-interactive", "fix the tests"])),
        Some(Interactive::Exact(id)) if id == FIRST
    ));
    assert!(agy.interactive(&bytes(&["--prompt", "fix the tests"])).is_none());
}

#[test]
fn strips_leading_configured_launch_options_without_relaxing_validation() {
    let bytes = |items: &[&str]| -> Vec<Vec<u8>> { items.iter().map(|s| s.as_bytes().to_vec()).collect() };
    let mcp = r#"{"mcpServers":{"yori-browser":{"command":"yori","args":["browser","mcp"]}}}"#;

    let claude = agent::named("claude").unwrap();
    assert!(matches!(claude.interactive(&bytes(&["--mcp-config", mcp])), Some(Interactive::Unidentified)));
    assert!(matches!(
        claude.interactive(&bytes(&["--mcp-config", mcp, "--session-id", FIRST])),
        Some(Interactive::Exact(id)) if id == FIRST
    ));
    assert!(matches!(
        claude.interactive(&bytes(&["--mcp-config", mcp, "--resume", FIRST])),
        Some(Interactive::Exact(id)) if id == FIRST
    ));
    assert!(matches!(
        claude.interactive(&bytes(&["--mcp-config", mcp, "--resume", FIRST, "--fork-session"])),
        Some(Interactive::Fork(_))
    ));
    assert!(matches!(
        claude.interactive(&bytes(&["--mcp-config", mcp, "--session-id", FIRST, "--", "open browser"])),
        Some(Interactive::Exact(id)) if id == FIRST
    ));
    assert!(claude.interactive(&bytes(&["--mcp-config", mcp, "--print"])).is_none());
    assert!(claude.interactive(&bytes(&["--mcp-config", "--print"])).is_none());
    assert!(claude.interactive(&bytes(&["--mcp-config", ""])).is_none());

    let codex = agent::named("codex").unwrap();
    let c1 = r#"mcp_servers.yori-browser.command="yori""#;
    let c2 = r#"mcp_servers.yori-browser.args=["browser","mcp"]"#;
    assert!(matches!(codex.interactive(&bytes(&["-c", c1, "-c", c2])), Some(Interactive::Unidentified)));
    assert!(matches!(
        codex.interactive(&bytes(&["-c", c1, "-c", c2, "resume", FIRST])),
        Some(Interactive::Exact(id)) if id == FIRST
    ));
    assert!(matches!(codex.interactive(&bytes(&["-c", c1, "-c", c2, "fork", FIRST])), Some(Interactive::Fork(_))));
    assert!(matches!(
        codex.interactive(&bytes(&["-c", c1, "-c", c2, "--", "open browser"])),
        Some(Interactive::Unidentified)
    ));
    assert!(codex.interactive(&bytes(&["-c", c1, "--dangerously-skip-permissions"])).is_none());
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
    let mut active =
        Active { process, image: None, agent: ObservedAgent::Ordinary("codex".into()), id: Some(FIRST.into()) };
    files.observe(&active).unwrap();
    assert_eq!(saved(home, hash).unwrap().id.as_deref(), Some(NEXT));
    assert!(saved(home, TokenHash::of("another")).is_none());
    report.process.started += 1;
    files.remember(&report).unwrap();
    assert_eq!(saved(home, hash).unwrap().id.as_deref(), Some(FIRST));
    active.id = None;
    files.observe(&active).unwrap();
    assert!(saved(home, hash).unwrap().id.is_none());
    active.agent = ObservedAgent::Ordinary("antigravity".into());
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
