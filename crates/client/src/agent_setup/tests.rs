use super::*;
use serde_json::{Value, json};
use std::fs;
use tempfile::tempdir;

fn catalog() -> Vec<Agent> {
    toml::from_str::<Catalog>(include_str!("agents.toml")).unwrap().agent
}

fn apply(root: &Path, action: Action, dry_run: bool) -> Vec<Outcome> {
    Setup { binary: &root.join("yori"), action, dry_run }.isolated(root, root.as_os_str()).unwrap()
}

#[test]
fn instruction_blocks_round_trip_line_endings_and_reject_broken_markers() {
    for original in ["", "mine", "mine\n", "mine\r\nmore\r\n"] {
        let updated = instructions::merge(original, Action::Install).unwrap();
        assert_eq!(instructions::merge(&updated, Action::Install).unwrap(), updated);
        assert_eq!(instructions::merge(&updated, Action::Remove).unwrap(), original);
    }
    for damaged in ["<!-- yori-tools:begin -->\nmine", "mine\n<!-- yori-helpers:end -->"] {
        assert!(instructions::merge(damaged, Action::Install).is_err());
        assert!(instructions::merge(damaged, Action::Remove).is_err());
    }
}

#[test]
fn only_installed_agents_and_the_shared_directory_requires_its_program() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let agents = catalog();
    assert_eq!(agents.len(), 5);
    assert!(apply(root, Action::Install, false).iter().all(|entry| entry.file.is_none()));
    for agent in &agents {
        fs::create_dir_all(root.join(&agent.directory)).unwrap();
    }
    let checked: Vec<_> = agents.iter().filter(|a| a.binary.is_some()).collect();
    assert_eq!(checked.len(), 2);
    let dry = apply(root, Action::Install, true);
    assert!(dry.iter().filter_map(|e| e.file.as_ref()).all(|file| !file.exists()));
    let first = apply(root, Action::Install, false);
    assert!(first.iter().all(|e| !e.failed()), "{first:?}");
    for agent in &checked {
        assert!(!root.join(&agent.directory).join(&agent.server.as_ref().unwrap().file).exists());
        assert!(!root.join(&agent.directory).join(&agent.instructions).exists());
        fs::copy("/bin/sh", root.join(agent.binary.as_ref().unwrap())).unwrap();
    }
    apply(root, Action::Install, false);
    assert_installed_guides(root, &agents);
    assert_installed_servers(root, &agents);
    assert!(apply(root, Action::Install, false).iter().all(|e| e.outcome == "unchanged"));
    for agent in &checked {
        fs::remove_file(root.join(agent.binary.as_ref().unwrap())).unwrap();
    }
    apply(root, Action::Remove, false);
    for agent in &checked {
        let file = root.join(&agent.directory).join(&agent.server.as_ref().unwrap().file);
        let removed: Value = serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        assert!(removed["mcpServers"].get("yori").is_none());
        assert!(removed["mcpServers"].get("yori-browser").is_none());
    }
    for agent in agents {
        assert_eq!(fs::read_to_string(root.join(agent.directory).join(agent.instructions)).unwrap(), "");
    }
}

fn assert_installed_guides(root: &Path, agents: &[Agent]) {
    for agent in agents {
        let guide = fs::read_to_string(root.join(&agent.directory).join(&agent.instructions)).unwrap();
        for command in ["yori run", "yori read", "yori wait", "yori diff", "yori open", "yori-browser"] {
            assert!(guide.contains(command), "{}: missing {command}", agent.name);
        }
    }
}

fn assert_installed_servers(root: &Path, agents: &[Agent]) {
    for agent in agents {
        let Some(server) = &agent.server else { continue };
        let path = match &agent.home_server {
            Some(name) => root.join(name),
            None => root.join(&agent.directory).join(&server.file),
        };
        match &server.schema {
            servers::Schema::Json(keys) => assert_json_servers(&path, keys, &agent.name),
            servers::Schema::Toml(keys) => assert_toml_servers(&path, keys, &agent.name),
        }
    }
}

fn assert_json_servers(path: &Path, keys: &servers::Json, agent: &str) {
    let installed: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    for (name, args) in [("yori", json!(["mcp"])), ("yori-browser", json!(["browser", "mcp"]))] {
        let entry = &installed[&keys.servers][name];
        assert_eq!(entry["args"], args, "{agent} {name}");
        match &keys.token_reference {
            Some(token_ref) => assert_eq!(entry[&keys.environment], json!({"YORI_TERMINAL_TOKEN": token_ref})),
            None => assert!(entry.get(&keys.environment).is_none(), "{agent}: inherited env must stay unset: {entry}"),
        }
    }
}

fn assert_toml_servers(path: &Path, keys: &servers::Toml, agent: &str) {
    let installed: toml::Table = fs::read_to_string(path).unwrap().parse().unwrap();
    for (name, args) in [("yori", vec!["mcp"]), ("yori-browser", vec!["browser", "mcp"])] {
        let entry = &installed[&keys.servers][name];
        let got: Vec<_> = entry["args"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(got, args, "{agent} {name}");
        let vars: Vec<_> = entry[&keys.pass_if_set].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(vars, vec!["YORI_TERMINAL_TOKEN", "YORI_HOME"], "{agent} {name}");
    }
}

#[test]
fn damaged_and_commented_servers_are_isolated_and_instructions_migrate() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let agents = catalog();
    let first = agents.iter().find(|a| a.home_server.is_some()).unwrap();
    let second = agents.iter().find(|a| a.server.as_ref().is_some_and(|s| s.file.ends_with(".toml"))).unwrap();
    for a in [first, second] {
        fs::create_dir(root.join(&a.directory)).unwrap();
    }
    let json = root.join(first.home_server.as_ref().unwrap());
    let toml = root.join(&second.directory).join(&second.server.as_ref().unwrap().file);
    let guide = root.join(&first.directory).join(&first.instructions);
    fs::write(&guide, "mine\n<!-- yori-helpers:begin -->\nold\n<!-- yori-helpers:end -->\ntail\n").unwrap();
    fs::write(&json, "{ // comment\n}").unwrap();
    fs::write(&toml, "[").unwrap();
    let results = apply(root, Action::Install, false);
    assert!(results.iter().any(|e| e.outcome == "skipped (contains comments)"), "{results:?}");
    assert!(results.iter().any(|e| e.outcome.contains("damaged")));
    assert_eq!(fs::read_to_string(json).unwrap(), "{ // comment\n}");
    assert_eq!(fs::read_to_string(toml).unwrap(), "[");
    let after = fs::read_to_string(&guide).unwrap();
    assert!(after.contains("yori-tools:begin") && !after.contains("yori-helpers"));
    apply(root, Action::Remove, false);
    assert_eq!(fs::read_to_string(guide).unwrap(), "mine\ntail\n");
}

fn server_kind(path: &Path) -> files::Kind {
    let server = catalog()
        .into_iter()
        .filter_map(|a| a.server)
        .find(|s| Path::new(&s.file).extension() == path.extension())
        .unwrap();
    files::Kind::Server(server.schema)
}

fn server(path: &Path, binary: &Path, action: Action) -> String {
    let setup = Setup { binary, action, dry_run: false };
    files::change(path, None, &setup, server_kind(path)).unwrap()
}

#[test]
fn toml_preserves_comments_inline_tables_settings_and_custom_variables() {
    let temp = tempdir().unwrap();
    let file = temp.path().join("settings.toml");
    let binary = temp.path().join("yori");
    let original = "# mine\n[other]\ninline = { z = 2, a = 1 } # stay\n";
    let block = "[mcp_servers.yori]\ncommand = '/gone/yori' # command\nargs = ['mcp']\ndisabled = true\nenv_vars = ['EXTRA']\nenv = { CUSTOM = 'keep', YORI_HOME = 'stale' }\n";
    fs::write(&file, format!("{original}{block}")).unwrap();
    server(&file, &binary, Action::Install);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with(original) && text.contains("# command"), "{text}");
    assert!(text.contains("CUSTOM") && !text.contains("stale"));
    for key in ["EXTRA", "YORI_TERMINAL_TOKEN", "YORI_HOME", "disabled = true"] {
        assert!(text.contains(key));
    }
    server(&file, &binary, Action::Remove);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    fs::write(&file, "mcp_servers = { other = { command = 'x' } } # keep\n").unwrap();
    server(&file, &binary, Action::Install);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("# keep") && text.contains("yori"), "{text}");
    assert!(text.parse::<toml::Table>().is_ok(), "{text}");
}

#[test]
fn removing_a_server_preserves_the_order_of_its_neighbors() {
    let temp = tempdir().unwrap();
    let file = temp.path().join("settings.json");
    let entry = r#""yori":{"command":"yori","args":["mcp"]},"#;
    let text = format!(r#"{{"mcpServers":{{"a":{{}},{entry}"z":{{}},"b":{{}}}}}}"#);
    fs::write(&file, &text).unwrap();
    server(&file, &temp.path().join("yori"), Action::Remove);
    assert_eq!(fs::read_to_string(file).unwrap(), text.replace(entry, ""));
}

#[test]
fn foreign_entries_are_untouched_even_on_removal() {
    let temp = tempdir().unwrap();
    for (name, content) in [
        ("settings.json", r#"{"mcpServers":{"yori":{"command":"custom","args":["mcp"]}}}"#),
        ("browser.json", r#"{"mcpServers":{"yori-browser":{"command":"custom","args":["browser","mcp"]}}}"#),
        ("settings.toml", "[mcp_servers.yori]\ncommand='yori'\nargs=['unrelated']"),
        ("browser.toml", "[mcp_servers.yori-browser]\ncommand='yori'\nargs=['browser','other']"),
    ] {
        let file = temp.path().join(name);
        fs::write(&file, content).unwrap();
        for action in [Action::Install, Action::Remove] {
            assert!(server(&file, &temp.path().join("yori"), action).contains("unrecognised"));
            assert_eq!(fs::read_to_string(&file).unwrap(), content);
        }
    }
}

#[test]
fn inherited_env_agents_strip_stale_token_references_and_keep_custom_env() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let agent = catalog()
        .into_iter()
        .find(|a| matches!(a.server.as_ref().map(|s| &s.schema), Some(servers::Schema::Json(j)) if j.token_reference.is_none()))
        .unwrap();
    let dir = root.join(&agent.directory);
    fs::create_dir_all(&dir).unwrap();
    if let Some(bin) = &agent.binary {
        fs::copy("/bin/sh", root.join(bin)).unwrap();
    }
    let cfg = dir.join(&agent.server.unwrap().file);
    let stale = json!({
        "mcpServers": {
            "yori": {
                "command": "/gone/yori",
                "args": ["mcp"],
                "env": {
                    "CUSTOM": "keep",
                    "YORI_TERMINAL_TOKEN": "${YORI_TERMINAL_TOKEN}",
                    "YORI_HOME": "${YORI_HOME}"
                }
            },
            "yori-browser": {
                "command": "/gone/yori",
                "args": ["browser", "mcp"],
                "env": {
                    "YORI_TERMINAL_TOKEN": "${YORI_TERMINAL_TOKEN}"
                }
            }
        }
    });
    fs::write(&cfg, stale.to_string()).unwrap();
    apply(root, Action::Install, false);
    let updated: Value = serde_json::from_str(&fs::read_to_string(&cfg).unwrap()).unwrap();
    assert_eq!(updated["mcpServers"]["yori"]["env"], json!({"CUSTOM": "keep"}));
    assert!(updated["mcpServers"]["yori-browser"].get("env").is_none());
}

#[cfg(unix)]
#[test]
fn symlinks_permissions_order_and_existing_settings_survive_without_rewrites() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
    let temp = tempdir().unwrap();
    let root = temp.path();
    let old = root.join("yori");
    fs::write(&old, "").unwrap();
    let new = root.join("new/yori");
    let link = root.join("server.json");
    let file = root.join("actual");
    symlink(&file, &link).unwrap();
    let content = json!({"z":"https://example.invalid","a":2,"mcpServers":{"yori":{"command":old,"args":["mcp"],"disabled":true,"env":{"CUSTOM":"value","YORI_HOME":"${YORI_HOME}"}}}});
    fs::write(&file, content.to_string()).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    server(&link, &new, Action::Install);
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with(r#"{"z":"https://example.invalid","a":2"#));
    let parsed: Value = serde_json::from_str(&text).unwrap();
    let entry = &parsed["mcpServers"]["yori"];
    assert_eq!(entry["env"]["CUSTOM"], "value");
    assert_eq!(entry["env"]["YORI_TERMINAL_TOKEN"], "${YORI_TERMINAL_TOKEN:-}");
    assert!(entry["env"].get("YORI_HOME").is_none());
    assert_eq!(entry["disabled"], true);
    assert_eq!(entry["command"], json!(old));
    let browser = &parsed["mcpServers"]["yori-browser"];
    assert_eq!(browser["args"], json!(["browser", "mcp"]));
    assert_eq!(browser["env"]["YORI_TERMINAL_TOKEN"], "${YORI_TERMINAL_TOKEN:-}");
    let meta = file.metadata().unwrap();
    assert_eq!(meta.mode() & 0o777, 0o640);
    assert!(link.is_symlink());
    assert_eq!(server(&link, &new, Action::Install), "unchanged");
    assert_eq!(file.metadata().unwrap().ino(), meta.ino());
    fs::remove_file(old).unwrap();
    server(&link, &new, Action::Install);
    assert!(fs::read_to_string(&file).unwrap().contains("new/yori"));
    let other = tempdir().unwrap();
    let setup = Setup { binary: &new, action: Action::Remove, dry_run: false };
    assert!(files::change(&link, Some(other.path()), &setup, server_kind(&link)).is_err());
}

#[test]
fn toml_keeps_crlf_on_install_and_removal() {
    let temp = tempdir().unwrap();
    let file = temp.path().join("settings.toml");
    let binary = temp.path().join("yori");
    let original = "# mine\r\n[other]\r\nkey = 1\r\n";
    fs::write(&file, original).unwrap();
    server(&file, &binary, Action::Install);
    let installed = fs::read_to_string(&file).unwrap();
    assert!(installed.starts_with(original));
    assert!(!installed.replace("\r\n", "").contains(['\r', '\n']));
    server(&file, &binary, Action::Remove);
    assert_eq!(fs::read_to_string(file).unwrap(), original);
}

#[test]
fn copies_anywhere_inside_a_cargo_output_directory_are_unstable() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let staged = root.join("builds/staged/yori");
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    fs::write(&staged, "").unwrap();
    fs::write(root.join("builds/.rustc_info.json"), "{}").unwrap();
    assert!(!guard::stable(&staged));
    #[cfg(unix)]
    {
        let link = root.join("yori");
        std::os::unix::fs::symlink(&staged, &link).unwrap();
        assert!(!guard::stable(&link));
    }
}
