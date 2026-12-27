//! Stdio MCP and CLI tools against a real scratch daemon.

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
            vec![list(), call(2, "list_agents", json!({})), call(3, "run_helper", json!({"command":["true"]}))],
        );
        assert_eq!(replies[&1]["result"]["tools"], json!([]));
        for id in [2, 3] {
            assert_eq!(replies[&id]["result"]["isError"], true);
            assert!(replies[&id].to_string().contains("YORI_TERMINAL_TOKEN"));
        }
    }
    let output = m.cmd().env("YORI_TERMINAL_TOKEN", "invalid").args(["diff"]).output().unwrap();
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("unknown or has ended"));
}

#[test]
fn a_live_caller_gets_only_advertised_tools_and_dash_is_literal() {
    let m = Machine::start();
    let address = start(&m, "echo token=$YORI_TERMINAL_TOKEN.; while read -r x; do echo received:$x; done");
    let token = eventually_blocking(WAIT, || {
        let screen = text(&m.yori(&["read", &address]).stdout);
        screen.split_once("token=").and_then(|(_, s)| s.split_once('.')).map(|(s, _)| s.to_owned()).ok_or(screen)
    })
    .unwrap();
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
    assert_eq!(replies[&0]["result"]["protocolVersion"], "2025-03-26");
    let tools = replies[&1]["result"]["tools"].as_array().unwrap();
    assert_eq!(
        tools.iter().map(|v| v["name"].as_str().unwrap()).collect::<Vec<_>>(),
        ["open_file", "open_changes", "list_agents", "list_ports"]
    );
    assert!(
        tools.iter().all(|t| t["annotations"]["readOnlyHint"] == true && t["annotations"]["destructiveHint"] == false)
    );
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
    assert_eq!(replies[&1]["result"]["tools"].as_array().unwrap().len(), 9);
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
    for path in ["literal:19", "config.toml:1", "config.toml:2:4", "config.toml:3-6:2"] {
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
    }
    let out = m
        .cmd()
        .env("YORI_TEST_REAL_HOME", &m.home)
        .env("YORI_HOME", defaults)
        .args(["setup-agents", "--json", "--dry-run"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(serde_json::from_slice::<Value>(&out.stdout).unwrap().as_array().unwrap().len(), 5);
}
