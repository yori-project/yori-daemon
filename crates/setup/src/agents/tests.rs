use super::*;
use crate::{Answer, Pending, Standing, Wanted, reconcile};
use serde_json::{Value, json};
use std::fs;

/// A stand-in home with programs of its own on `PATH`.
struct Home {
    folder: tempfile::TempDir,
    environment: Environment,
}

impl Home {
    fn new() -> Home {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("bin")).unwrap();
        let path = folder.path().join("bin").into_os_string();
        Home { environment: [("PATH".to_string(), path)].into(), folder }
    }

    fn path(&self) -> PathBuf {
        self.folder.path().canonicalize().unwrap()
    }

    fn installs(&self, program: &str) {
        fs::copy("/bin/sh", self.path().join("bin").join(program)).unwrap();
    }

    fn agents(&self) -> Agents {
        self.agents_with(Path::new("/h/.yori/bin/yori"))
    }

    fn agents_with(&self, yori: &Path) -> Agents {
        Agents::at(Place::stand_in(self.folder.path(), yori, self.environment.clone()).unwrap())
    }

    fn write(&self, file: &str, text: &str) -> PathBuf {
        let file = self.path().join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, text).unwrap();
        file
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.path().join(file)).unwrap()
    }

    fn json(&self, file: &str) -> Value {
        serde_json::from_str(&self.read(file)).unwrap()
    }

    fn answers(&self, wanted: &mut Wanted, answer: Answer) {
        wanted.answer(answer, REVISION, Environment::new());
        self.works(wanted);
    }

    fn works(&self, wanted: &mut Wanted) {
        let agents = self.agents();
        let outcome = reconcile(&agents, &agents.items(), wanted, &|| false);
        let change = wanted.change;
        wanted.take_in(outcome, change);
    }
}

fn ids(agents: &Agents) -> Vec<String> {
    agents.items().into_iter().map(|item| item.id).collect()
}

fn part(agents: &Agents, item: &str, kind: Kind) -> PartKey {
    let items = agents.items();
    let item = items.iter().find(|there| there.id == item).unwrap();
    item.parts.iter().find(|part| part.key.part == kind.name()).unwrap().key.clone()
}

#[test]
fn an_agent_is_found_by_its_program_or_its_folder_and_one_sharing_a_folder_by_its_program() {
    let mut home = Home::new();
    assert!(ids(&home.agents()).is_empty());
    for folder in [".codex", ".gemini/config"] {
        fs::create_dir_all(home.path().join(folder)).unwrap();
    }
    assert_eq!(ids(&home.agents()), ["codex"], "that folder is two agents'");
    home.installs("agy");
    home.installs("claude");
    assert_eq!(ids(&home.agents()), ["claude-code", "codex", "antigravity"]);
    home.environment.insert("PATH".into(), "bin".into());
    assert_eq!(ids(&home.agents()), ["codex"], "never one a folder you happen to be in supplies");
}

#[test]
fn every_agent_is_set_up_from_nothing_and_left_as_it_was_on_removal() {
    let home = Home::new();
    for program in ["claude", "codex", "gemini", "agy", "opencode", "jq"] {
        home.installs(program);
    }
    let mut wanted = Wanted::default();
    home.answers(&mut wanted, Answer::SetUp);
    assert_eq!(wanted.failures, []);
    assert_eq!(wanted.standing(REVISION, true, false), Standing::SetUp { more: false });
    let agents = home.agents();
    assert_eq!(agents.items().len(), 5);
    for part in agents.items().iter().flat_map(|item| &item.parts) {
        assert_eq!(agents.look(&part.key), Ok(Presence::Ours), "{:?}", part.key);
        assert!(!agents.adds(&part.key).unwrap().is_empty());
    }
    let claude = home.json(".claude.json");
    assert_eq!(claude["mcpServers"]["yori-browser"]["args"], json!(["browser", "mcp"]));
    assert_eq!(claude["mcpServers"]["yori"]["command"], "/h/.yori/bin/yori");
    assert_eq!(claude["mcpServers"]["yori"]["env"], json!({ "YORI_TERMINAL_TOKEN": "${YORI_TERMINAL_TOKEN:-}" }));
    assert!(home.json(".gemini/config/mcp_config.json")["mcpServers"]["yori"].get("env").is_none());
    let codex: toml::Table = home.read(".codex/config.toml").parse().unwrap();
    assert_eq!(codex["mcp_servers"]["yori-browser"]["env_vars"][1].as_str(), Some("YORI_HOME"));

    home.answers(&mut wanted, Answer::Remove);
    assert_eq!((wanted.parts.len(), wanted.failures.len(), wanted.pending), (0, 0, None));
    for part in agents.items().iter().flat_map(|item| &item.parts) {
        assert_eq!(agents.look(&part.key), Ok(Presence::Absent), "{:?}", part.key);
    }
}

#[test]
fn settings_moved_by_a_variable_are_set_up_where_they_are() {
    let mut home = Home::new();
    let moved = home.path().join("elsewhere");
    fs::create_dir(&moved).unwrap();
    home.environment.insert("CLAUDE_CONFIG_DIR".into(), moved.clone().into());
    home.answers(&mut Wanted::default(), Answer::SetUp);
    for file in [".claude.json", "CLAUDE.md", "settings.json"] {
        assert!(moved.join(file).is_file(), "{file}");
    }
    assert!(!home.path().join(".claude.json").exists());
}

#[test]
fn one_of_two_entries_deleted_by_hand_stays_deleted() {
    let home = Home::new();
    home.installs("claude");
    let mut wanted = Wanted::default();
    home.answers(&mut wanted, Answer::SetUp);
    let mut doc = home.json(".claude.json");
    doc["mcpServers"].as_object_mut().unwrap().remove("yori-browser");
    home.write(".claude.json", &doc.to_string());
    home.works(&mut wanted);
    assert!(home.json(".claude.json")["mcpServers"].get("yori-browser").is_none());
    assert!(home.json(".claude.json")["mcpServers"].get("yori").is_some());
}

#[test]
fn a_file_of_only_yoris_that_was_deleted_stays_deleted() {
    let home = Home::new();
    home.installs("claude");
    home.installs("codex");
    let mut wanted = Wanted::default();
    home.answers(&mut wanted, Answer::SetUp);
    let deleted = [".claude.json", ".claude/CLAUDE.md", ".codex/hooks.json"].map(|file| home.path().join(file));
    deleted.iter().for_each(|file| fs::remove_file(file).unwrap());
    for _ in 0..2 {
        home.works(&mut wanted);
        assert!(deleted.iter().all(|file| !file.exists()));
    }
    assert!(home.read(".claude/settings.json").contains("remember-chat"));
    home.answers(&mut wanted, Answer::SetUp);
    assert!(deleted.iter().all(|file| file.exists()), "asked for again");
}

#[test]
fn an_agent_whose_whole_folder_went_is_set_up_as_new_when_it_is_back() {
    let home = Home::new();
    home.installs("claude");
    let mut wanted = Wanted::default();
    home.answers(&mut wanted, Answer::SetUp);
    let uninstall = || {
        fs::remove_dir_all(home.path().join(".claude")).unwrap();
        fs::remove_file(home.path().join(".claude.json")).unwrap();
    };
    let is_whole = |wanted: &Wanted| {
        let agents = home.agents();
        let parts = agents.items().remove(0).parts;
        assert!(parts.iter().all(|part| agents.look(&part.key) == Ok(Presence::Ours)), "{:?}", wanted.parts);
    };
    uninstall();
    home.works(&mut wanted);
    is_whole(&wanted);

    // Looked at while it was away, and back with files of its own.
    uninstall();
    fs::remove_file(home.path().join("bin/claude")).unwrap();
    home.works(&mut wanted);
    home.installs("claude");
    home.write(".claude.json", "{}");
    home.write(".claude/settings.json", "{}");
    home.works(&mut wanted);
    is_whole(&wanted);
}

#[test]
fn entries_an_earlier_release_left_are_taken_over_by_a_yes_and_out_by_a_removal() {
    let earlier = |home: &Home| {
        home.write(".claude/CLAUDE.md", "mine\n<!-- yori-helpers:begin -->\nold\n<!-- yori-helpers:end -->\ntail\n");
        home.write(
            ".claude.json",
            r#"{"a":1,"mcpServers":{"mine":{},"yori":{"command":"/gone/yori","args":["mcp","--orchestrate"],"disabled":true,"env":{"CUSTOM":"keep","YORI_HOME":"old"}}}}"#,
        );
    };
    let home = Home::new();
    earlier(&home);
    home.works(&mut Wanted::default());
    assert!(home.read(".claude/CLAUDE.md").contains("yori-helpers"), "untouched until answered");

    let mut wanted = Wanted::default();
    home.answers(&mut wanted, Answer::SetUp);
    assert!(wanted.untold.is_empty());
    let guide = home.read(".claude/CLAUDE.md");
    assert!(guide.contains("yori-tools:begin") && !guide.contains("yori-helpers"), "{guide}");
    let entry = &home.json(".claude.json")["mcpServers"]["yori"];
    assert_eq!(entry["command"], "/h/.yori/bin/yori");
    assert_eq!((&entry["args"], &entry["disabled"]), (&json!(["mcp", "--orchestrate"]), &json!(true)));
    assert_eq!(entry["env"], json!({ "CUSTOM": "keep", "YORI_TERMINAL_TOKEN": "${YORI_TERMINAL_TOKEN:-}" }));

    let home = Home::new();
    earlier(&home);
    home.answers(&mut Wanted::default(), Answer::Remove);
    assert_eq!(home.read(".claude/CLAUDE.md"), "mine\ntail\n");
    assert_eq!(home.read(".claude.json"), r#"{"a":1,"mcpServers":{"mine":{}}}"#);
}

#[test]
fn an_entry_that_isnt_yoris_is_never_touched_and_is_told() {
    let home = Home::new();
    let theirs = r#"{"mcpServers":{"yori":{"command":"custom","args":["mcp"]},"yori-browser":{"command":"yori","args":["browser","other"]}}}"#;
    home.write(".claude.json", theirs);
    home.installs("claude");
    let mut wanted = Wanted::default();
    for answer in [Answer::SetUp, Answer::Remove] {
        home.answers(&mut wanted, answer.clone());
        assert_eq!(home.read(".claude.json"), theirs);
        let told = wanted.failures.iter().filter(|failure| failure.reason == Reason::Foreign).count();
        assert_eq!(told, if answer == Answer::SetUp { 2 } else { 0 });
        assert_eq!(wanted.pending, None);
    }
}

#[test]
fn a_file_that_cant_be_edited_safely_is_left_and_said_and_the_rest_is_done() {
    let home = Home::new();
    let commented = "{ // mine\n}";
    home.write(".claude.json", commented);
    home.write(".codex/config.toml", "[");
    home.installs("claude");
    let mut wanted = Wanted::default();
    home.answers(&mut wanted, Answer::SetUp);
    let why = |item: &str| {
        let failure = wanted.failures.iter().find(|failure| failure.key.item == item);
        failure.map(|failure| failure.reason.clone())
    };
    assert_eq!((why("claude-code"), why("codex")), (Some(Reason::HasComments), Some(Reason::Unreadable)));
    assert_eq!((home.read(".claude.json").as_str(), home.read(".codex/config.toml").as_str()), (commented, "["));
    assert!(home.read(".claude/CLAUDE.md").contains("yori run"));
    assert_eq!(wanted.standing(REVISION, true, false), Standing::Failed);
}

#[test]
fn nothing_in_a_settings_file_is_in_what_is_shown_of_a_part() {
    let home = Home::new();
    home.installs("claude");
    home.write(".claude.json", r#"{"mcpServers":{"yori":{"command":"yori","args":["mcp"],"env":{"KEY":"s3cret"}}}}"#);
    let agents = home.agents();
    for part in agents.items().iter().flat_map(|item| &item.parts) {
        assert!(!agents.adds(&part.key).unwrap().contains("s3cret"));
    }
}

#[test]
fn a_part_that_would_be_left_alone_is_shown_as_such() {
    let home = Home::new();
    for program in ["claude", "codex", "agy"] {
        home.installs(program);
    }
    home.write(".claude.json", r#"{"mcpServers":{"yori":{"command":"mine"}}}"#);
    home.write(".claude/settings.json", "{ // mine\n}");
    home.write(".codex/config.toml", "[");
    let agents = home.agents();
    let shown = |item: &str, kind| agents.adds(&part(&agents, item, kind));
    assert_eq!(shown("claude-code", Kind::Tools), Err(Reason::Foreign));
    assert!(shown("claude-code", Kind::Browser).is_ok());
    assert_eq!(shown("claude-code", Kind::Hook), Err(Reason::HasComments));
    assert_eq!(shown("codex", Kind::Tools), Err(Reason::Unreadable));
    assert_eq!(shown("antigravity", Kind::Title), Err(Reason::NeedsProgram("jq".into())));
}

#[test]
fn an_agent_that_passes_its_environment_on_is_shown_no_token_entry() {
    let home = Home::new();
    home.installs("agy");
    let agents = home.agents();
    let shown = agents.adds(&part(&agents, "antigravity", Kind::Tools)).unwrap();
    let entry = json!({ "mcpServers": { "yori": { "command": "/h/.yori/bin/yori", "args": ["mcp"] } } });
    assert_eq!(serde_json::from_str::<Value>(&shown).unwrap(), entry);
}

/// The text of a file that held nothing before is what was shown of its part.
#[test]
fn what_is_shown_of_a_part_is_what_is_written() {
    for program in ["claude", "codex", "gemini", "agy", "opencode"] {
        let home = Home::new();
        home.installs(program);
        home.installs("jq");
        let agents = home.agents();
        for part in agents.items().remove(0).parts {
            let _ = fs::remove_file(&part.key.file);
            agents.write(&part.key, 1).unwrap();
            assert_eq!(agents.adds(&part.key).unwrap(), fs::read_to_string(&part.key.file).unwrap(), "{:?}", part.key);
        }
    }
}

#[test]
fn a_title_needs_its_program_and_never_replaces_the_persons_own() {
    let home = Home::new();
    home.installs("agy");
    let agents = home.agents();
    let title = part(&agents, "antigravity", Kind::Title);
    assert_eq!(agents.write(&title, 1), Err(Reason::NeedsProgram("jq".into())));
    home.installs("jq");
    fs::create_dir_all(title.file.parent().unwrap()).unwrap();
    fs::write(&title.file, r#"{"title":"mine"}"#).unwrap();
    assert_eq!(agents.write(&title, 1), Err(Reason::Foreign));
    agents.take_out(&title).unwrap();
    assert_eq!(fs::read_to_string(&title.file).unwrap(), r#"{"title":"mine"}"#);
}

#[test]
fn toml_keeps_comments_inline_tables_and_line_endings() {
    let home = Home::new();
    let yori = "[mcp_servers.yori]\ncommand = '/gone/yori' # command\nargs = ['mcp']\ndisabled = true\nenv_vars = ['EXTRA']\nenv = { CUSTOM = 'keep', YORI_HOME = 'stale' }\n";
    for original in ["# mine\n[other]\ninline = { z = 2, a = 1 } # stay\n", "# mine\r\n[other]\r\nkey = 1\r\n"] {
        home.write(".codex/config.toml", original);
        let agents = home.agents();
        let keys = [Kind::Tools, Kind::Browser].map(|kind| part(&agents, "codex", kind));
        keys.iter().for_each(|key| agents.write(key, 1).unwrap());
        let installed = home.read(".codex/config.toml");
        assert!(installed.starts_with(original), "{installed}");
        assert_eq!(installed.contains("\r\n"), original.contains("\r\n"));
        assert!(!original.contains('\r') || !installed.replace("\r\n", "").contains('\n'));
        keys.iter().for_each(|key| agents.take_out(key).unwrap());
        assert_eq!(home.read(".codex/config.toml"), original);
    }
    home.write(".codex/config.toml", yori);
    let agents = home.agents();
    agents.write(&part(&agents, "codex", Kind::Tools), 1).unwrap();
    let text = home.read(".codex/config.toml");
    for kept in ["# command", "CUSTOM", "EXTRA", "YORI_TERMINAL_TOKEN", "disabled = true", "/h/.yori/bin/yori"] {
        assert!(text.contains(kept), "{kept}: {text}");
    }
    assert!(!text.contains("stale"));
    home.write(".codex/config.toml", "mcp_servers = { other = { command = 'x' } } # keep\n");
    agents.write(&part(&agents, "codex", Kind::Tools), 1).unwrap();
    let text = home.read(".codex/config.toml");
    assert!(text.contains("# keep") && text.parse::<toml::Table>().is_ok(), "{text}");
}

#[cfg(unix)]
#[test]
fn links_modes_and_order_survive_and_an_unchanged_file_isnt_written() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
    let home = Home::new();
    let actual = home.write("dotfiles/claude.json", r#"{"z":"https://example.invalid","a":2}"#);
    fs::set_permissions(&actual, fs::Permissions::from_mode(0o640)).unwrap();
    symlink(&actual, home.path().join(".claude.json")).unwrap();
    home.installs("claude");
    let agents = home.agents();
    let key = part(&agents, "claude-code", Kind::Tools);
    agents.write(&key, 1).unwrap();
    let meta = actual.metadata().unwrap();
    assert_eq!(meta.mode() & 0o777, 0o640);
    assert!(key.file.is_symlink());
    assert!(fs::read_to_string(&actual).unwrap().starts_with(r#"{"z":"https://example.invalid","a":2"#));
    agents.write(&key, 1).unwrap();
    assert_eq!(actual.metadata().unwrap().ino(), meta.ino());

    fs::remove_file(&actual).unwrap();
    assert_eq!(agents.write(&key, 1), Err(Reason::Unreadable), "a link that leads nowhere");
    let outside = tempfile::tempdir().unwrap();
    let theirs = outside.path().join("real.json");
    fs::write(&theirs, "{}").unwrap();
    fs::remove_file(&key.file).unwrap();
    symlink(&theirs, &key.file).unwrap();
    assert_eq!(agents.write(&key, 1), Err(Reason::NotWritable), "a test never leaves its home");
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "{}");
}

#[test]
fn instruction_blocks_round_trip_and_broken_markers_are_left() {
    for original in ["", "mine", "mine\n", "mine\r\nmore\r\n"] {
        let updated = instructions::merge(original, Action::Install).unwrap();
        assert_eq!(instructions::merge(&updated, Action::Install).unwrap(), updated);
        assert_eq!(instructions::merge(&updated, Action::Remove).unwrap(), original);
    }
    for damaged in ["<!-- yori-tools:begin -->\nmine", "mine\n<!-- yori-helpers:end -->"] {
        for action in [Action::Install, Action::Remove] {
            assert_eq!(instructions::merge(damaged, action), Err(Reason::Unreadable));
        }
    }
}

#[test]
fn a_yori_inside_a_build_tree_is_never_named_in_real_settings() {
    let home = Home::new();
    let built = home.write("builds/staged/yori", "");
    home.write("builds/.rustc_info.json", "{}");
    assert!(!guard::stable(&built));
    #[cfg(unix)]
    {
        let link = home.path().join("yori");
        std::os::unix::fs::symlink(&built, &link).unwrap();
        assert!(!guard::stable(&link));
    }
}

#[test]
fn an_undone_agent_loses_only_its_own() {
    let home = Home::new();
    home.installs("claude");
    home.installs("codex");
    let mut wanted = Wanted::default();
    home.answers(&mut wanted, Answer::SetUp);
    home.answers(&mut wanted, Answer::Undo(["codex".to_string()].into()));
    assert!(!home.read(".codex/config.toml").contains("yori"));
    assert!(home.read(".claude.json").contains("yori"));
    assert_eq!(wanted.pending, None::<Pending>);
}
