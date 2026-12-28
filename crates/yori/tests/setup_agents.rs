//! `yori setup-agents` against a real daemon, for a person whose home is their
//! real one (a scratch folder that says it is) and whose `yori` is installed.

use crate::support::machine::text;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use yori_client::setup::{Standing, Step};
use yori_client::{Client, Options};

struct Person {
    home: PathBuf,
}

impl Person {
    fn new() -> Person {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        let person = Person { home };
        // Installed: a copy in a build tree is never named in anyone's settings.
        std::fs::create_dir(person.home.join("app")).unwrap();
        std::fs::copy(env!("CARGO_BIN_EXE_yori"), person.home.join("app/yori")).unwrap();
        std::fs::create_dir_all(person.home.join(".yori")).unwrap();
        person.write(".yori/config.toml", "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n");
        person.write("agents/claude", "");
        std::fs::copy("/bin/sh", person.home.join("agents/claude")).unwrap();
        person.start_up(&person.finds_agents());
        person
    }

    /// Known only to their login shell, as many put it.
    fn finds_agents(&self) -> String {
        format!("export PATH={}:$PATH\n", self.home.join("agents").display())
    }

    /// What their login shell reads, whichever of the two it is.
    fn start_up(&self, text: &str) {
        for file in [".zshrc", ".profile"] {
            self.write(file, text);
        }
    }

    fn write(&self, file: &str, text: &str) {
        let file = self.home.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn json(&self, file: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.home.join(file)).unwrap()).unwrap()
    }

    fn yori(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.home.join("app/yori"));
        command
            .args(args)
            .env_clear()
            .envs([yori_proto::timers::short_env()])
            .env("HOME", &self.home)
            .env("YORI_TEST_REAL_HOME", &self.home)
            .env("PATH", "/usr/bin:/bin")
            .env("SHELL", if Path::new("/bin/zsh").exists() { "/bin/zsh" } else { "/bin/sh" })
            .env("USER", "test")
            .env("YORI_TEST_ANY_PORT", "1")
            .env(yori_daemon::TEST_STARTED_VAR, "1")
            .current_dir(&self.home)
            .stdin(std::process::Stdio::null());
        command
    }

    fn done(&self, args: &[&str]) -> String {
        let out = self.yori(args);
        assert!(out.status.success(), "{args:?}: {}{}", text(&out.stdout), text(&out.stderr));
        text(&out.stdout)
    }
}

impl Drop for Person {
    fn drop(&mut self) {
        let _ = self.yori(&["stop"]);
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

#[test]
fn agents_are_shown_set_up_kept_over_a_restart_and_taken_out() {
    let person = Person::new();
    person.write(".claude.json", r#"{"mine":"s3cret"}"#);
    let shown = person.done(&["setup-agents", "--dry-run"]);
    assert!(shown.contains(".claude.json") && shown.contains("yori-browser"), "{shown}");
    assert!(!shown.contains("s3cret"), "{shown}");
    assert_eq!(person.json(".claude.json"), serde_json::json!({ "mine": "s3cret" }));

    let said = person.done(&["setup-agents"]);
    assert!(said.contains("Claude Code"), "{said}");
    let settings = person.json(".claude.json");
    let yori = person.home.join(".yori/bin/yori").display().to_string();
    assert_eq!(settings["mcpServers"]["yori-browser"]["command"], Value::from(yori.clone()));
    assert_eq!(settings["mine"], "s3cret");
    let hook = &person.json(".claude/settings.json")["hooks"]["SessionStart"][0]["hooks"][0]["command"];
    assert_eq!(hook, &Value::from(format!("{yori} remember-chat")));

    // The next daemon knows, and brings what is out of date up to date by
    // itself. What was taken out by hand stays out.
    let mut settings = settings;
    settings["mcpServers"]["yori"]["command"] = "/old/yori".into();
    settings["mcpServers"].as_object_mut().unwrap().remove("yori-browser");
    person.write(".claude.json", &settings.to_string());
    person.done(&["stop"]);
    person.done(&["ls"]);
    let refreshed = crate::support::eventually_blocking(crate::support::machine::WAIT, || {
        let now = person.json(".claude.json");
        if now["mcpServers"]["yori"]["command"] == yori.as_str() { Ok(now) } else { Err(now) }
    });
    let now = refreshed.unwrap_or_else(|now| panic!("never refreshed: {now}"));
    assert!(now["mcpServers"].get("yori-browser").is_none(), "{now}");

    person.done(&["setup-agents", "--remove"]);
    assert_eq!(person.json(".claude.json")["mcpServers"], serde_json::json!({}));
    assert_eq!(std::fs::read_to_string(person.home.join(".claude/CLAUDE.md")).unwrap(), "");
}

#[test]
fn what_couldnt_be_done_is_said_and_the_exit_code_says_so() {
    let person = Person::new();
    person.write(".claude.json", "{ damaged");
    let out = person.yori(&["setup-agents"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains(".claude.json: the file can't be read, or is damaged"), "{}", text(&out.stdout));
    assert_eq!(std::fs::read_to_string(person.home.join(".claude.json")).unwrap(), "{ damaged");
    person.write(".claude.json", "{ // mine\n}");
    let said = person.done(&["setup-agents"]);
    assert!(said.contains("it has comments"), "{said}");
}

/// Each says its own folder, and the second answers while the shell is still
/// being asked for the first.
#[test]
fn an_answer_is_carried_out_with_the_environment_it_came_with() {
    let person = Person::new();
    person.start_up(&format!("sleep 2\n{}", person.finds_agents()));
    person.done(&["setup-agents", "--dry-run"]);
    let folders = ["one", "two"].map(|name| person.home.join(name));
    let mut running = Vec::new();
    for folder in &folders {
        std::fs::create_dir(folder).unwrap();
        let mut command = person.command(&["setup-agents"]);
        command.env("CLAUDE_CONFIG_DIR", folder);
        command.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        running.push(command.spawn().unwrap());
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    let second = running.pop().unwrap().wait_with_output().unwrap();
    assert!(second.status.success(), "{}", text(&second.stderr));
    assert!(folders[1].join(".claude.json").is_file(), "said to be done, and isn't");
    assert!(!person.home.join(".claude.json").exists(), "nobody named this one");
    running.pop().unwrap().wait_with_output().unwrap();
}

/// `CLAUDE_CONFIG_DIR` said by the caller alone: the later look goes by the
/// login shell, so the usual folder is set up as well.
#[test]
fn a_folder_only_the_login_shell_names_is_said_set_up_too_and_cleaned_with_the_callers() {
    let person = Person::new();
    let work = person.home.join("work");
    let done = |args: &[&str]| {
        let out = person.command(args).env("CLAUDE_CONFIG_DIR", &work).output().unwrap();
        assert!(out.status.success(), "{args:?}: {}{}", text(&out.stdout), text(&out.stderr));
        text(&out.stdout)
    };
    let usual = person.home.join(".claude.json").display().to_string();
    let shown = done(&["setup-agents", "--dry-run"]);
    let (first, also) = shown.split_once(ALSO).unwrap_or_else(|| panic!("never says so: {shown}"));
    assert!(first.contains("work/.claude.json") && !first.contains(&usual), "{shown}");
    assert!(also.contains(&usual) && !also.contains("work/"), "{shown}");
    let rows: Vec<Value> = serde_json::from_str(&done(&["setup-agents", "--dry-run", "--json"])).unwrap();
    for row in &rows {
        let is_usual = !row["file"].as_str().unwrap().contains("/work/");
        assert_eq!(row.get("also"), is_usual.then_some(&Value::Bool(true)), "{row}");
    }

    let said = done(&["setup-agents"]);
    let (_, also) = said.split_once(ALSO).unwrap_or_else(|| panic!("never says so: {said}"));
    assert_eq!(also.matches(&usual).count(), 1, "each file once: {said}");
    assert!(work.join(".claude.json").is_file());
    let there = || if Path::new(&usual).is_file() { Ok(()) } else { Err(()) };
    crate::support::eventually_blocking(crate::support::machine::WAIT, there).expect("said, and never done");

    // An earlier release wrote both, and kept no record.
    person.done(&["stop"]);
    std::fs::remove_file(person.home.join(".yori/state/setup.state")).unwrap();
    let said = done(&["setup-agents", "--remove"]);
    assert!(said.contains("out of: Claude Code") && !said.contains(ALSO), "{said}");
    for file in ["work/.claude.json", ".claude.json"] {
        assert_eq!(person.json(file)["mcpServers"], serde_json::json!({}), "{file}");
    }
}

const ALSO: &str = "Your login shell has these elsewhere";

#[test]
fn nothing_is_said_of_another_folder_where_the_login_shell_names_the_same_one() {
    let person = Person::new();
    assert!(!person.done(&["setup-agents", "--dry-run"]).contains(ALSO), "neither names one");
    let work = person.home.join("work");
    person.start_up(&format!("{}export CLAUDE_CONFIG_DIR={}\n", person.finds_agents(), work.display()));
    // The same folder by another path, there or not yet.
    std::os::unix::fs::symlink(&person.home, person.home.join("link")).unwrap();
    for folder in [work, person.home.join("link/work")] {
        for args in [&["setup-agents", "--dry-run"][..], &["setup-agents"]] {
            let out = person.command(args).env("CLAUDE_CONFIG_DIR", &folder).output().unwrap();
            let said = text(&out.stdout);
            assert!(out.status.success() && !said.contains(ALSO), "{args:?}, {}: {said}", folder.display());
        }
    }
}

/// Their shell never gets as far as saying its environment.
#[test]
fn a_daemon_stops_at_once_while_it_waits_for_the_login_shell() {
    let person = Person::new();
    person.done(&["setup-agents"]);
    person.done(&["stop"]);
    let asked = person.home.join("asked");
    person.start_up(&format!("touch {}\nexec sleep 60\n", asked.display()));
    person.done(&["ls"]);
    let begun = || if asked.exists() { Ok(()) } else { Err(()) };
    crate::support::eventually_blocking(crate::support::machine::WAIT, begun).expect("the shell is asked");
    person.done(&["stop"]);
}

#[test]
fn an_agent_only_the_callers_path_shows_is_set_up_even_if_the_login_shell_fails() {
    for start_up in ["", "exit 3\n"] {
        let person = Person::new();
        person.start_up(start_up);
        let path = format!("{}:/usr/bin:/bin", person.home.join("agents").display());
        let done = |args: &[&str]| {
            let out = person.command(args).env("PATH", &path).output().unwrap();
            assert!(out.status.success(), "{args:?}, {start_up:?}: {}{}", text(&out.stdout), text(&out.stderr));
            text(&out.stdout)
        };
        assert!(done(&["setup-agents", "--dry-run"]).contains(".claude.json"));
        assert!(!person.home.join(".claude.json").exists());
        assert!(done(&["setup-agents"]).contains("Claude Code"));
        assert!(person.home.join(".claude.json").is_file());
        done(&["setup-agents", "--remove"]);
        assert_eq!(person.json(".claude.json"), serde_json::json!({ "mcpServers": {} }));
    }
}

/// The daemon's words once the step is listed, asked for only once.
async fn listed_after_one_ask(person: &Person) -> Step {
    let mut options = Options::new(person.home.join(".yori"));
    let daemons = person.command(&[]);
    options.yori = Some(daemons.get_program().into());
    options.env = Some(daemons.get_envs().filter_map(|(name, value)| Some((name.into(), value?.into()))).collect());
    let client = Client::connect_with(options).await.unwrap();
    let mut news = client.watch_setup().await.unwrap();
    let listed = async {
        loop {
            if let Some(step) = news.next().await.expect("the client is there").first() {
                return step.clone();
            }
        }
    };
    tokio::time::timeout(crate::support::machine::WAIT, listed).await.expect("never says the machine needs setup")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_look_the_login_shell_failed_is_tried_again_by_itself_and_not_too_often() {
    let person = Person::new();
    let looks = person.home.join("looks");
    person.start_up(&format!(
        "echo look >> {0}\n[ $(grep -c look {0}) -ge 3 ] || exit 3\n{1}",
        looks.display(),
        person.finds_agents()
    ));
    let step = listed_after_one_ask(&person).await;
    assert_eq!(step.standing, Standing::NeedsSetup);
    tokio::time::sleep(yori_proto::timers::get().setup_again_most * 2).await;
    assert_eq!(std::fs::read_to_string(looks).unwrap().lines().count(), 3, "asked again with nothing to learn");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_shell_slower_than_a_programs_start_is_still_heard() {
    let person = Person::new();
    person.start_up(&format!("sleep 6\n{}", person.finds_agents()));
    assert_eq!(listed_after_one_ask(&person).await.standing, Standing::NeedsSetup);
}
