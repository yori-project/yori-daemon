use super::*;

const YORI: &str = "/h/.yori/bin/yori";

fn install(shape: Shape, text: &str) -> String {
    merge(shape, text, Action::Install, YORI).unwrap()
}

fn remove(shape: Shape, text: &str) -> String {
    merge(shape, text, Action::Remove, YORI).unwrap()
}

#[test]
fn a_hook_joins_the_persons_own_and_leaves_them_as_they_were() {
    let theirs = r#"{"z":1,"hooks":{"Stop":[{"hooks":[{"type":"command","command":"mine"}]}],"SessionStart":[{"matcher":"x","hooks":[{"type":"command","command":"hello"}]}]}}"#;
    for (shape, before) in
        [(Shape::Grouped, theirs), (Shape::Grouped, r#"{"a":1}"#), (Shape::Named, r#"{"other":{"Stop":[]}}"#)]
    {
        assert!(!is_there(shape, before).unwrap());
        let after = install(shape, before);
        assert!(is_there(shape, &after).unwrap(), "{after}");
        assert!(after.contains("/h/.yori/bin/yori remember-chat"), "{after}");
        assert_eq!(install(shape, &after), after, "a second time changes nothing");
        assert_eq!(remove(shape, &after), before);
    }
}

#[test]
fn an_older_path_is_brought_up_to_date_even_inside_a_group_of_theirs() {
    let old = r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"mine"},{"type":"command","command":"/old/yori remember-chat"}]}]}}"#;
    let after = install(Shape::Grouped, old);
    assert_eq!(after, old.replace("/old/yori", YORI));
    let left = r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"mine"}]}]}}"#;
    assert_eq!(remove(Shape::Grouped, &after), left);
}

#[test]
fn a_command_that_only_resembles_ours_is_theirs() {
    for command in ["yori remember-chat; rm -rf x", "myyori remember-chat", "/x/yori remember-chat --more", "yori"] {
        let theirs = json!({ "hooks": { "SessionStart": [{ "hooks": [{ "type": "command", "command": command }] }] } });
        assert_eq!(remove(Shape::Grouped, &theirs.to_string()), theirs.to_string(), "{command}");
    }
    let named = r#"{"yori-resume":{"SessionStart":[{"type":"command","command":"mine"}]}}"#;
    for action in [Action::Install, Action::Remove] {
        assert_eq!(merge(Shape::Named, named, action, YORI), Err(Reason::Foreign));
    }
}

#[test]
fn only_our_own_hook_in_a_named_entry_is_touched() {
    let ours = r#"{"type":"command","command":"/old/yori remember-chat","timeout":9}"#;
    let mine = r#"{"type":"command","command":"mine"}"#;
    let with = |start: &str| format!(r#"{{"yori-resume":{{"Stop":[{mine}]{start}}}}}"#);
    let both = with(&format!(r#","SessionStart":[{mine},{ours}]"#));
    assert_eq!(install(Shape::Named, &both), both.replace("/old/yori", YORI));
    assert_eq!(remove(Shape::Named, &both), with(&format!(r#","SessionStart":[{mine}]"#)));
    let without = with("");
    assert_eq!(remove(Shape::Named, &without), without);
    let joined = install(Shape::Named, &without);
    assert!(
        joined.contains("remember-chat") && joined.contains(r#""Stop":[{"type":"command","command":"mine"}]"#),
        "{joined}"
    );
    assert_eq!(remove(Shape::Named, &joined), without);
    for theirs in [r#"{"yori-resume":"x"}"#, r#"{"yori-resume":{"SessionStart":"x"}}"#] {
        for action in [Action::Install, Action::Remove] {
            assert_eq!(merge(Shape::Named, theirs, action, YORI), Err(Reason::Foreign), "{theirs}");
        }
    }
}

#[test]
fn groups_of_any_shape_stay_as_they_were() {
    let theirs = r#""x",null,{"matcher":"none"},{"matcher":"empty","hooks":[]},{"hooks":"x"}"#;
    let with = |ours: &str| format!(r#"{{"hooks":{{"SessionStart":[{theirs}{ours}]}}}}"#);
    let old = with(r#",{"hooks":[{"type":"command","command":"/old/yori remember-chat"}]}"#);
    let installed = install(Shape::Grouped, &old);
    assert_eq!(installed, old.replace("/old/yori", YORI));
    assert_eq!(remove(Shape::Grouped, &installed), with(""));
    assert_eq!(install(Shape::Grouped, &with("")), installed);
}

#[test]
fn what_a_person_added_to_our_hook_stays() {
    let old = r#"{"hooks":{"SessionStart":[{"matcher":"resume","hooks":[{"type":"command","command":"/old/yori remember-chat","timeout":9}]}]}}"#;
    assert_eq!(install(Shape::Grouped, old), old.replace("/old/yori", YORI));
}

/// The agent runs the command in a shell.
#[cfg(unix)]
#[test]
fn a_home_with_spaces_and_quotes_runs_and_is_known_as_ours() {
    let folder = tempfile::tempdir().unwrap();
    let home = folder.path().join("it's a home");
    std::fs::create_dir(&home).unwrap();
    let yori = home.join("yori");
    std::fs::write(&yori, "#!/bin/sh\necho \"ran $1\"\n").unwrap();
    std::fs::set_permissions(&yori, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let text = merge(Shape::Grouped, "", Action::Install, yori.to_str().unwrap()).unwrap();
    assert!(is_there(Shape::Grouped, &text).unwrap(), "{text}");
    let doc: Value = serde_json::from_str(&text).unwrap();
    let command = doc["hooks"]["SessionStart"][0]["hooks"][0]["command"].as_str().unwrap();
    let out = std::process::Command::new("/bin/sh").args(["-c", command]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ran remember-chat\n", "{command}");
}
