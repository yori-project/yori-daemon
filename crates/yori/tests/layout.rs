//! Local layouts in a scratch configuration, with and without a listening app.

use crate::support::machine::{Machine, text};
use serde_json::{Value, json};
use std::fs;
use std::process::Output;

fn layout(m: &Machine, args: &[&str]) -> Output {
    m.cmd()
        .env("YORI_APP_HOME", &m.home)
        .env("YORI_CONFIG_HOME", m.home.join("config"))
        .arg("layout")
        .args(args)
        .output()
        .unwrap()
}

fn success(output: Output) -> Value {
    assert!(output.status.success(), "{}", text(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn offline_list_and_guide_use_the_configured_folder() {
    let m = Machine::start();
    let folder = m.home.join("config/layouts");
    let guide = folder.join("guide-1.md");
    let schema = folder.join("layout-schema-1.json");
    let empty = success(layout(&m, &["list", "--json"]));
    assert_eq!(empty["built_in"], json!(["yori", "focus", "agents", "scene", "zen-cockpit", "command-deck", "glass"]));
    assert_eq!(empty["app_running"], false);
    assert_eq!(empty["showing"], Value::Null);
    assert_eq!(empty["custom"], json!([]));
    assert_eq!(empty["dir"], json!(folder));
    assert_eq!(empty["guide"], json!(guide));
    assert_eq!(empty["schema"], json!(schema));
    assert_eq!(text(&layout(&m, &["guide", "--path"]).stdout).trim(), guide.to_str().unwrap());
    let missing = layout(&m, &["guide"]);
    assert!(!missing.status.success());
    assert!(text(&missing.stderr).contains("launch Yori"));
    assert!(!folder.exists());
    for name in ["z", ".dot", "a", "absent", "FoCuS", "yori"] {
        let path = folder.join(name);
        fs::create_dir_all(&path).unwrap();
        if name != "absent" {
            fs::write(path.join("layout.json"), "{}").unwrap();
        }
    }
    let listed = success(layout(&m, &["list", "--json"]));
    assert_eq!(listed["custom"], json!(["a", "z"]));
    let body = "# Layouts\n\nExample.";
    fs::write(&guide, body).unwrap();
    assert_eq!(text(&layout(&m, &["guide"]).stdout), body);
    let answer = success(layout(&m, &["guide", "--json"]));
    assert_eq!(answer["text"], body);
    assert_eq!(answer["schema_path"], json!(schema));
    assert!(!layout(&m, &["switch", "focus"]).status.success());
}

const DRAFT: &str = "{\n  \"format\":1, \"root\":{\"type\":\"example\"}\n}\n";

#[test]
fn offline_list_skips_broken_entries() {
    use std::os::unix::fs::symlink;
    let m = Machine::start();
    let dir = m.home.join("config/layouts");
    fs::create_dir_all(dir.join("work")).unwrap();
    fs::write(dir.join("work/layout.json"), DRAFT).unwrap();
    symlink("loop", dir.join("loop")).unwrap();
    symlink("missing", dir.join("gone")).unwrap();
    assert_eq!(success(layout(&m, &["list", "--json"]))["custom"], json!(["work"]));
}

#[test]
fn offline_list_limits_custom_results() {
    let m = Machine::start();
    let dir = m.home.join("config/layouts");
    for i in 0..257 {
        let folder = dir.join(format!("work-{i}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("layout.json"), DRAFT).unwrap();
    }
    let listed = success(layout(&m, &["list", "--json"]));
    assert_eq!(listed["custom"].as_array().unwrap().len(), 256);
}

#[test]
fn offline_check_is_partial_and_invalid_layouts_fail() {
    let m = Machine::start();
    let folder = m.home.join("config/layouts/work");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("layout.json"), DRAFT).unwrap();
    let answer = success(layout(&m, &["check", "work", "--json"]));
    assert_eq!(answer["ok"], true);
    assert!(answer["notices"][0].as_str().unwrap().contains("full validation"));
    let file = m.home.join("draft.json");
    fs::write(&file, DRAFT).unwrap();
    assert_eq!(success(layout(&m, &["check", "draft.json", "--json"])), answer);
    assert!(text(&layout(&m, &["check", "work"]).stdout).contains("partial"));
    drop(std::os::unix::net::UnixListener::bind(m.home.join("app.sock")).unwrap());
    assert_eq!(success(layout(&m, &["check", "work", "--json"])), answer);
    for draft in ["{", "[]", r#"{"format":2,"root":{"type":"pane"}}"#, r#"{"format":1,"root":{}}"#] {
        fs::write(&file, draft).unwrap();
        let failed = layout(&m, &["check", "draft.json", "--json"]);
        assert_eq!(failed.status.code(), Some(1));
        let error: Value = serde_json::from_slice(&failed.stdout).unwrap();
        assert_eq!(error["ok"], false);
        assert!(error["error"].is_string());
    }
}

#[test]
fn names_cannot_escape_and_reads_are_bounded_regular_utf8_files() {
    use std::os::unix::fs::symlink;
    let m = Machine::start();
    let dir = m.home.join("config/layouts");
    fs::create_dir_all(dir.join("link")).unwrap();
    fs::write(m.home.join("config/layout.json"), DRAFT).unwrap();
    symlink("..", dir.join("outside")).unwrap();
    symlink("../../layout.json", dir.join("link/layout.json")).unwrap();
    for name in ["..", ".", "", "outside", "link", "../config", "a/b", "a\\b", "/tmp"] {
        let out = layout(&m, &["check", name]);
        assert!(!out.status.success(), "{name}");
    }
    assert_eq!(success(layout(&m, &["list", "--json"]))["custom"], json!([]));
    fs::create_dir(dir.join("work")).unwrap();
    fs::write(dir.join("work/layout.json"), DRAFT).unwrap();
    symlink("work", dir.join("inside")).unwrap();
    assert!(layout(&m, &["check", "inside"]).status.success());
    let file = m.home.join("draft.json");
    let limit = 4 << 20;
    fs::write(&file, format!("{DRAFT}{}", " ".repeat(limit - DRAFT.len()))).unwrap();
    assert!(layout(&m, &["check", "draft.json"]).status.success());
    fs::OpenOptions::new().write(true).open(&file).unwrap().set_len(limit as u64 + 1).unwrap();
    let out = layout(&m, &["check", "draft.json"]);
    assert!(!out.status.success() && text(&out.stderr).contains("4 MiB"));
    fs::rename(&file, dir.join("guide-1.md")).unwrap();
    assert!(!layout(&m, &["guide"]).status.success());
    assert!(layout(&m, &["guide", "--path", "--json"]).status.success());
    fs::write(&file, [0xff]).unwrap();
    assert!(!layout(&m, &["check", "draft.json"]).status.success());
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert!(!layout(&m, &["check", "draft.json"]).status.success());
    assert!(std::process::Command::new("mkfifo").arg(m.home.join("pipe.json")).status().unwrap().success());
    assert!(!layout(&m, &["check", "pipe.json"]).status.success());
}

#[test]
fn platform_defaults_and_xdg_folders_are_independent_of_the_daemon_home() {
    let m = Machine::start();
    let args = ["layout", "list", "--json"];
    let listed = success(m.yori(&args));
    assert_eq!(listed["dir"], json!(m.home.join(".config/yori/layouts")));
    let listed = success(m.cmd().env("XDG_CONFIG_HOME", m.home.join("conf")).args(args).output().unwrap());
    assert_eq!(listed["dir"], json!(m.home.join("conf/yori/layouts")));
    let listed =
        success(m.cmd().env("XDG_CONFIG_HOME", "relative").env("YORI_CONFIG_HOME", "").args(args).output().unwrap());
    assert_eq!(listed["dir"], json!(m.home.join(".config/yori/layouts")));
}

pub(crate) fn app_reply(m: &Machine, expected: Value, reply: String) -> std::thread::JoinHandle<()> {
    use crate::support::{eventually_blocking, machine::WAIT};
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::os::unix::net::UnixListener;
    let path = m.home.join("app.sock");
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    std::thread::spawn(move || {
        let (mut stream, _) = eventually_blocking(WAIT, || listener.accept()).unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.set_write_timeout(Some(WAIT)).unwrap();
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line).unwrap();
        assert!(line.ends_with('\n'));
        assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), expected);
        stream.write_all(reply.as_bytes()).unwrap();
        fs::remove_file(path).unwrap();
    })
}

pub(crate) fn live_list(m: &Machine) -> Value {
    json!({"ok":true,"dir":m.home,"guide":m.home.join("live.md"),"schema":m.home.join("live.json"),
        "showing":"custom","built_in":["focus"],"custom":["custom"],"extra":17})
}

#[test]
fn live_named_checks_use_the_apps_folder_and_never_retry_a_refusal_offline() {
    let m = Machine::start();
    let request = json!({"cmd":"check-layout","name":"Work"});
    let valid = json!({"ok":true,"notices":["adjusted"]});
    let app = app_reply(&m, request.clone(), format!("{valid}\n"));
    assert_eq!(success(layout(&m, &["check", "Work", "--json"])), valid);
    app.join().unwrap();

    let folder = m.home.join("config/layouts/Work");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("layout.json"), DRAFT).unwrap();
    let refused = json!({"ok":false,"error":"unknown layout"});
    let app = app_reply(&m, request, format!("{refused}\n"));
    let out = layout(&m, &["check", "Work", "--json"]);
    app.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), refused);
}

#[test]
fn human_checks_report_extra_notices() {
    let m = Machine::start();
    fs::write(m.home.join("draft.json"), DRAFT).unwrap();
    let reply = json!({"ok":true,"notices":["changed type"],"more_notices":3});
    let app = app_reply(&m, json!({"cmd":"check-layout","text":DRAFT}), format!("{reply}\n"));
    let out = layout(&m, &["check", "draft.json"]);
    app.join().unwrap();
    assert!(out.status.success());
    assert_eq!(text(&out.stdout), "layout check passed\nchanged type\n3 more notices\n");
}

#[test]
fn syntax_errors_omit_an_empty_path() {
    let m = Machine::start();
    fs::write(m.home.join("draft.json"), "{").unwrap();
    let reply = json!({"ok":false,"error":"syntax error","path":"","line":1,"column":2,"more_notices":0});
    let app = app_reply(&m, json!({"cmd":"check-layout","text":"{"}), format!("{reply}\n"));
    let out = layout(&m, &["check", "draft.json"]);
    app.join().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stderr).trim(), "yori: syntax error (line 1) (column 2)");
}

#[test]
fn live_commands_preserve_app_paths_notices_and_diagnostics() {
    let m = Machine::start();
    let listing = live_list(&m);
    let serve = || app_reply(&m, json!({"cmd":"layouts"}), format!("{listing}\n"));
    let app = serve();
    assert_eq!(success(layout(&m, &["list", "--json"])), listing);
    app.join().unwrap();
    let app = serve();
    let paths = success(layout(&m, &["guide", "--path", "--json"]));
    assert_eq!(paths["path"], listing["guide"]);
    assert_eq!(paths["schema_path"], listing["schema"]);
    assert!(paths.get("text").is_none());
    app.join().unwrap();
    fs::write(m.home.join("live.md"), "live guide").unwrap();
    let app = serve();
    assert_eq!(text(&layout(&m, &["guide"]).stdout), "live guide");
    app.join().unwrap();

    fs::write(m.home.join("draft.json"), DRAFT).unwrap();
    let check = json!({"cmd":"check-layout","text":DRAFT});
    let refused = json!({"ok":false,"error":"unknown type","path":"root.type","line":2,"column":9});
    let app = app_reply(&m, check.clone(), format!("{refused}\n"));
    let out = layout(&m, &["check", "draft.json", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap(), refused);
    app.join().unwrap();
    let app = app_reply(&m, check, "{\"ok\":true,\"notices\":[\"changed type\"]}\n".into());
    let out = layout(&m, &["check", "draft.json"]);
    assert!(out.status.success() && text(&out.stdout).contains("changed type"));
    app.join().unwrap();
    let app = app_reply(&m, json!({"cmd":"check-layout","text":DRAFT}), "{\"ok\":true,\"notices\":42}\n".into());
    assert!(!layout(&m, &["check", "draft.json"]).status.success());
    app.join().unwrap();
    let app = app_reply(&m, json!({"cmd":"do","command":"layout.switch","args":["focus"]}), "{\"ok\":true}\n".into());
    assert_eq!(success(layout(&m, &["switch", "focus", "--json"])), json!({"ok":true}));
    app.join().unwrap();
}

#[test]
fn malformed_or_incomplete_app_replies_never_count_as_success() {
    let m = Machine::start();
    fs::write(m.home.join("draft.json"), DRAFT).unwrap();
    for (args, request) in [
        (["switch", "work"], json!({"cmd":"do","command":"layout.switch","args":["work"]})),
        (["check", "draft.json"], json!({"cmd":"check-layout","text":DRAFT})),
    ] {
        for bad in ["{\"ok\":true}", "{\"ok\":1}\n", "{}\n", "not json\n", "{\"ok\":false,\"error\":\"denied\"}\n"] {
            let app = app_reply(&m, request.clone(), bad.into());
            let out = layout(&m, &args);
            assert!(!out.status.success(), "{args:?} {bad}");
            app.join().unwrap();
        }
        let app = app_reply(&m, request, format!("{{\"ok\":true}}{}\n", " ".repeat(1 << 20)));
        assert!(!layout(&m, &args).status.success());
        app.join().unwrap();
    }
}

#[tokio::test]
async fn an_unanswered_switch_times_out_without_replay() {
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt as _, BufReader};
    use tokio::time::timeout;
    let m = tokio::task::spawn_blocking(Machine::start).await.unwrap();
    let state = if cfg!(target_os = "macos") {
        m.home.join("Library/Application Support/Yori")
    } else {
        m.home.join("state/yori")
    };
    fs::create_dir_all(&state).unwrap();
    let listener = std::os::unix::net::UnixListener::bind(state.join("app.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    let listener = tokio::net::UnixListener::from_std(listener).unwrap();
    let mut cmd = tokio::process::Command::from(m.cmd());
    let child = cmd
        .env("XDG_STATE_HOME", m.home.join("state"))
        .args(["layout", "switch", "focus"])
        .kill_on_drop(true)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (socket, _) = timeout(crate::support::machine::WAIT, listener.accept()).await.unwrap().unwrap();
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    timeout(Duration::from_secs(5), reader.read_line(&mut line)).await.unwrap().unwrap();
    assert_eq!(serde_json::from_str::<Value>(&line).unwrap()["command"], "layout.switch");
    let output = timeout(Duration::from_secs(6), child.wait_with_output()).await.unwrap().unwrap();
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("3 seconds"));
    let listener = listener.into_std().unwrap();
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}

#[test]
fn switch_rejects_paths_before_contacting_the_app() {
    let m = Machine::start();
    let listener = std::os::unix::net::UnixListener::bind(m.home.join("app.sock")).unwrap();
    listener.set_nonblocking(true).unwrap();
    for name in [".draft", "..", "../work", "a/b", "a\\b", "/tmp/work"] {
        let out = layout(&m, &["switch", name]);
        assert!(!out.status.success());
        assert!(text(&out.stderr).contains("single layout name"));
    }
    assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
}
