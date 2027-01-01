//! Stdio MCP and CLI tools against a real scratch daemon.
mod layouts;

use crate::support::{
    eventually_blocking,
    machine::{Machine, WAIT, start, text},
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::process::Stdio;

fn exchange(m: &Machine, token: Option<&str>, args: &[&str], requests: Vec<Value>) -> BTreeMap<u64, Value> {
    let mut cmd = m.cmd();
    cmd.env("YORI_APP_HOME", &m.home).env("YORI_CONFIG_HOME", m.home.join("config"));
    if let Some(t) = token {
        cmd.env("YORI_TERMINAL_TOKEN", t);
    }
    let mut child =
        cmd.arg("mcp").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    for request in requests {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    let mut replies = BTreeMap::new();
    for line in text(&output.stdout).lines() {
        let reply: Value = serde_json::from_str(line).unwrap();
        assert_eq!(reply["jsonrpc"], "2.0");
        assert!(replies.insert(reply["id"].as_u64().unwrap(), reply).is_none());
    }
    replies
}

fn list() -> Value {
    json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})
}

fn call(id: u64, name: &str, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
}

#[test]
fn stripped_and_invalid_tokens_cannot_use_even_explicitly_enabled_tools() {
    let m = Machine::start();
    for token in [None, Some("invalid"), Some("0123456789abcdef0123456789abcdef")] {
        let replies = exchange(
            &m,
            token,
            &["--orchestrate"],
            vec![
                list(),
                call(2, "list_layouts", json!({})),
                call(3, "run_helper", json!({"command":["true"]})),
                call(4, "switch_layout", json!({"name":"focus"})),
            ],
        );
        assert_eq!(replies[&1]["result"]["tools"], json!([]));
        for id in [2, 3, 4] {
            assert_eq!(replies[&id]["result"]["isError"], true);
            assert!(replies[&id].to_string().contains("YORI_TERMINAL_TOKEN"));
        }
    }
    let output = m.cmd().env("YORI_TERMINAL_TOKEN", "invalid").args(["diff"]).output().unwrap();
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("unknown or has ended"));
}

fn live_caller() -> (Machine, String, String) {
    let m = Machine::start();
    let address = start(&m, "echo token=$YORI_TERMINAL_TOKEN.; while read -r x; do echo received:$x; done");
    let token = eventually_blocking(WAIT, || {
        let screen = text(&m.yori(&["read", &address]).stdout);
        screen.split_once("token=").and_then(|(_, s)| s.split_once('.')).map(|(s, _)| s.to_owned()).ok_or(screen)
    })
    .unwrap();
    (m, address, token)
}

#[test]
fn a_live_caller_gets_only_advertised_tools_and_dash_is_literal() {
    let (m, address, token) = live_caller();
    let send = call(2, "send_text", json!({"terminal":address,"text":"-"}));
    let replies = exchange(
        &m,
        Some(&token),
        &[],
        vec![
            json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            list(),
            send.clone(),
            call(3, "open_file", json!({"path":"relative"})),
            call(4, "open_changes", json!({"folder":"/"})),
            call(5, "list_agents", json!({})),
        ],
    );
    assert_eq!(replies[&0]["result"]["protocolVersion"], "2025-11-25");
    let tools = replies[&1]["result"]["tools"].as_array().unwrap();
    assert_eq!(
        tools.iter().map(|v| v["name"].as_str().unwrap()).collect::<Vec<_>>(),
        [
            "open_file",
            "open_changes",
            "list_agents",
            "list_ports",
            "list_layouts",
            "layout_guide",
            "read_layout",
            "write_layout",
            "check_layout",
            "switch_layout"
        ]
    );
    for tool in &tools[4..] {
        let mutates = matches!(tool["name"].as_str(), Some("switch_layout" | "write_layout"));
        assert_eq!(tool["annotations"]["idempotentHint"], !mutates);
    }
    for tool in tools {
        let mutates = matches!(tool["name"].as_str(), Some("switch_layout" | "write_layout"));
        assert_eq!(tool["annotations"]["readOnlyHint"], !mutates, "{tool}");
        assert_eq!(tool["annotations"]["destructiveHint"], tool["name"] == "write_layout", "{tool}");
    }
    assert_eq!(replies[&2]["result"]["isError"], true);
    assert!(replies[&3].to_string().contains("absolute"));
    assert_eq!(replies[&4]["result"]["structuredContent"]["delivered_to"], 0);
    assert_eq!(replies[&5]["result"]["isError"], false);
    let replies = exchange(
        &m,
        Some(&token),
        &["--orchestrate"],
        vec![
            list(),
            send,
            call(3, "run_helper", json!({"command":"true"})),
            call(4, "wait_terminal", json!({"terminal":address,"timeout":1})),
            call(5, "wait_terminal", json!({"terminal":address,"timeout":3600})),
            json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":5}}),
            json!({"jsonrpc":"2.0","method":"ping","id":6}),
            call(7, "run_helper", json!({"command":["/bin/echo","one argument"]})),
        ],
    );
    assert_eq!(replies[&1]["result"]["tools"].as_array().unwrap().len(), 15);
    assert_eq!(replies[&2]["result"]["isError"], false);
    assert_eq!(replies[&3]["result"]["isError"], true);
    assert_eq!(replies[&4]["result"]["structuredContent"]["still_running"], true);
    assert!(!replies.contains_key(&5));
    assert_eq!(replies[&6]["result"], json!({}));
    assert!(replies[&7]["result"]["structuredContent"]["address"].is_string(), "{replies:?}");
    assert!(text(&m.yori(&["read", &address]).stdout).contains("received:-"));
    assert!(m.yori(&["kill", &address]).status.success());
    eventually_blocking(WAIT, || {
        let replies = exchange(&m, Some(&token), &["--orchestrate"], vec![list()]);
        let tools = &replies[&1]["result"]["tools"];
        if tools == &json!([]) { Ok(()) } else { Err(tools.clone()) }
    })
    .unwrap();
    let refused = m.cmd().env("YORI_TERMINAL_TOKEN", token).arg("diff").output().unwrap();
    assert!(!refused.status.success());
    assert!(text(&refused.stderr).contains("unknown or has ended"));
}

#[test]
fn cli_prefers_existing_names_and_never_claims_the_app_opened() {
    let m = Machine::start();
    std::fs::write(m.home.join("literal:19"), "").unwrap();
    for path in ["literal:19", "literal:19:4", "config.toml:1", "config.toml:2:4", "config.toml:3-6:2"] {
        let out = m.yori(&["open", path, "--json", "--tab", "--background"]);
        assert!(out.status.success(), "{}", text(&out.stderr));
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(reply["delivered_to"], 0);
        assert!(reply["message"].as_str().unwrap().contains("no Yori app"));
    }
    assert!(m.yori(&["diff", "config.toml", "--focus", "--split"]).status.success());
    for args in [
        vec!["open", "config.toml:0"],
        vec!["diff", "--split", "--tab"],
        vec!["diff", "--focus", "--background"],
        vec!["setup-agents", "--remove"],
    ] {
        assert!(!m.yori(&args).status.success());
    }
}

#[test]
fn every_yori_home_must_be_at_its_default_before_agent_setup() {
    let m = Machine::start();
    std::fs::create_dir(m.home.join(".claude")).unwrap();
    let defaults = m.home.join(".yori");
    for name in ["YORI_HOME", "YORI_APP_HOME", "YORI_CONFIG_HOME"] {
        let out = m
            .cmd()
            .env("YORI_TEST_REAL_HOME", &m.home)
            .env("YORI_HOME", &defaults)
            .env(name, m.home.join("trial"))
            .args(["setup-agents", "--json"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{name}");
        assert!(text(&out.stderr).contains("scratch"), "{name}");
        assert_eq!(std::fs::read_dir(m.home.join(".claude")).unwrap().count(), 0, "{name}");
        m.cmd().env("YORI_HOME", &defaults).env(name, m.home.join("trial")).arg("stop").output().unwrap();
    }
}

#[test]
fn outside_yori_initialize_and_refusals_need_no_home_or_daemon() {
    let m = Machine::start();
    for token in [None, Some(""), Some("present")] {
        let home = m.home.join(".yori");
        let mut cmd = m.cmd();
        cmd.env_remove("YORI_HOME");
        if let Some(token) = token {
            cmd.env("YORI_TERMINAL_TOKEN", token).env("YORI_HOME", &home);
        }
        let mut server = cmd.arg("mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = server.stdin.take().unwrap();
        let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05"}});
        writeln!(input, "{init}\n{}\n{}", list(), call(2, "list_agents", json!({}))).unwrap();
        drop(input);
        let out = server.wait_with_output().unwrap();
        if home.join("daemon.lock").exists() {
            m.cmd().env("YORI_HOME", &home).arg("stop").output().unwrap();
        }
        assert!(!home.exists());
        assert!(out.status.success());
        let mut replies: Vec<Value> = text(&out.stdout).lines().map(|s| serde_json::from_str(s).unwrap()).collect();
        replies.sort_by_key(|v| v["id"].as_u64().unwrap());
        assert_eq!(replies[0]["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(replies[1]["result"]["tools"], json!([]));
        assert_eq!(replies[2]["result"]["isError"], true);
        let why = replies[2]["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(why.contains("YORI_TERMINAL_TOKEN"), token != Some("present"), "{why}");
    }
}

#[test]
fn invalid_homes_are_refused_before_connecting() {
    let m = Machine::start();
    let literal = m.home.join("${YORI_HOME}");
    for path in ["", "relative", "${YORI_HOME}", literal.to_str().unwrap()] {
        let out = m.cmd().env("YORI_HOME", path).env("YORI_TERMINAL_TOKEN", "present").arg("mcp").output().unwrap();
        assert_eq!(out.status.code(), Some(1));
        assert!(text(&out.stderr).contains("YORI_HOME"));
    }
    assert!(!m.home.join("relative").exists());
    assert!(!m.home.join("${YORI_HOME}").exists());
}

#[test]
fn oversized_and_malformed_lines_do_not_end_the_stream() {
    let m = Machine::start();
    let huge = "x".repeat((1 << 20) + 10000);
    let ping = json!({"jsonrpc":"2.0","id":2,"method":"ping"});
    let input = format!("{}\n{huge}\n{{\n[]\n{ping}\n", list());
    let out = m.yori_with(&["mcp"], input.as_bytes());
    assert!(out.status.success(), "{}", text(&out.stderr));
    let replies: Vec<Value> = text(&out.stdout).lines().map(|s| serde_json::from_str(s).unwrap()).collect();
    let errors: Vec<_> =
        replies.iter().filter(|r| r["id"].is_null()).map(|r| r["error"]["code"].as_i64().unwrap()).collect();
    assert_eq!(errors, [-32600, -32700, -32600]);
    assert!(replies.iter().any(|r| r["id"] == 1 && r["result"]["tools"] == json!([])));
    assert!(replies.iter().any(|r| r["id"] == 2 && r["result"] == json!({})));
}

#[test]
fn build_tree_binaries_cannot_be_registered_in_real_agent_files() {
    let m = Machine::start();
    std::fs::create_dir(m.home.join(".claude")).unwrap();
    let yori =
        |arg: &str| m.cmd().env("YORI_TEST_REAL_HOME", &m.home).env_remove("YORI_HOME").arg(arg).output().unwrap();
    let out = yori("setup-agents");
    yori("stop");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(std::fs::read_dir(m.home.join(".claude")).unwrap().count(), 0);
}

#[tokio::test]
async fn initialize_does_not_wait_for_a_silent_daemon() {
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::time::timeout;

    let m = Machine::start();
    let home = m.home.join("silent");
    std::fs::create_dir(&home).unwrap();
    let listener = tokio::net::UnixListener::bind(home.join("daemon.sock")).unwrap();
    let mut child = tokio::process::Command::from(m.cmd())
        .env("YORI_HOME", &home)
        .env("YORI_TERMINAL_TOKEN", "present")
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let _silent = timeout(WAIT, listener.accept()).await.unwrap().unwrap();
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}});
    child.stdin.as_mut().unwrap().write_all(format!("{init}\n").as_bytes()).await.unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
    let line = timeout(WAIT, output.next_line()).await.unwrap().unwrap().unwrap();
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
    assert!(timeout(WAIT, child.wait()).await.unwrap().unwrap().success());
}

#[test]
fn browser_mcp_outside_yori_is_dormant_without_daemon_or_npx() {
    let m = Machine::start();
    for token in [None, Some(""), Some("${YORI_TERMINAL_TOKEN}"), Some("invalid")] {
        let home = m.home.join(".yori");
        let mut cmd = m.cmd();
        cmd.env_remove("YORI_HOME").env("PATH", "");
        if let Some(token) = token {
            cmd.env("YORI_TERMINAL_TOKEN", token).env("YORI_HOME", &home);
        }
        let mut server = cmd.args(["browser", "mcp"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let mut input = server.stdin.take().unwrap();
        let init = json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}});
        writeln!(input, "{init}\n{}\n{}", list(), call(2, "navigate_page", json!({"url":"https://example.invalid"})))
            .unwrap();
        drop(input);
        let out = server.wait_with_output().unwrap();
        assert!(!home.exists());
        assert!(out.status.success(), "{}", text(&out.stderr));
        let mut replies: Vec<Value> = text(&out.stdout).lines().map(|s| serde_json::from_str(s).unwrap()).collect();
        replies.sort_by_key(|v| v["id"].as_u64().unwrap());
        assert_eq!(replies[0]["result"]["serverInfo"]["name"], "yori-browser");
        assert_eq!(replies[1]["result"]["tools"], json!([]));
        assert_eq!(replies[2]["result"]["isError"], true);
        assert!(replies[2]["result"]["content"][0]["text"].as_str().unwrap().contains("YORI_TERMINAL_TOKEN"));
    }
}
