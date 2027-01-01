//! End-to-end tests of the generic daemon App Bridge: both `yori layout` and
//! `yori browser` route through a single registered Owner app host with no
//! local `app.sock` present.

use crate::support::{
    eventually_blocking,
    machine::{Machine, WAIT, start, text},
};
use serde_json::{Value, json};
use std::io::Write as _;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use yori_client::{AppAsk, AppReply, Client, Dials, Options};

fn connect_host(m: &Machine) -> Client {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let dials = Dials::of_this_process(Arc::new(|_| {}));
    let mut opts = Options::new(&m.home);
    opts.dials = dials;
    rt.block_on(async { Client::connect_once(opts).await.unwrap() })
}

#[test]
fn layout_and_browser_commands_share_the_generic_app_bridge() {
    let m = Machine::start();
    let address = start(&m, "echo token=$YORI_TERMINAL_TOKEN.; sleep 30");
    let token = eventually_blocking(WAIT, || {
        let screen = text(&m.yori(&["read", &address]).stdout);
        screen.split_once("token=").and_then(|(_, s)| s.split_once('.')).map(|(s, _)| s.to_owned()).ok_or(screen)
    })
    .unwrap();

    let host = Arc::new(connect_host(&m));
    assert!(host.supports_app_bridge());
    let seen: Arc<Mutex<Vec<AppAsk>>> = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = seen.clone();
    let host_bg = host.clone();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut asks = rt.block_on(async { host_bg.register_app_bridge().await.unwrap() });
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let responder = std::thread::spawn(move || {
        rt.block_on(async move {
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    maybe = asks.recv() => {
                        let Some(ask) = maybe else { break };
                        seen_bg.lock().unwrap().push(ask.clone());
                        let reply = answer_mock(&ask);
                        let _ = host_bg.respond_app_ask(ask.call_id, reply).await;
                    }
                }
            }
        });
    });

    // Ensure no local app.sock exists: every call MUST cross the daemon bridge.
    let run = |args: &[&str], stdin: Option<&str>| {
        let mut cmd = m.cmd();
        cmd.env("YORI_APP_HOME", m.home.join("no-local-app"))
            .env("YORI_CONFIG_HOME", m.home.join("no-local-config"))
            .env("YORI_TERMINAL_TOKEN", &token)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if stdin.is_some() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().unwrap();
        if let Some(body) = stdin {
            child.stdin.take().unwrap().write_all(body.as_bytes()).unwrap();
        }
        child.wait_with_output().unwrap()
    };

    // 1. layout list / guide --schema / read / write / check / switch
    let out = run(&["layout", "list", "--json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let listed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(listed["showing"], "remote-glass");

    let out = run(&["layout", "guide", "--schema", "--json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let guide: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(guide["text"], "# Remote Guide");
    assert_eq!(guide["schema"], r#"{"type":"object"}"#);

    let out = run(&["layout", "read", "glass", "--json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let read_val: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(read_val["built_in"], true);

    let out = run(&["layout", "write", "my-glass", "--json"], Some(r#"{"format":1,"root":{"type":"panes"}}"#));
    assert!(out.status.success(), "{}", text(&out.stderr));
    let written: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(written["name"], "my-glass");

    let bad = run(&["layout", "check", "broken", "--json"], None);
    assert!(!bad.status.success());
    let bad_val: Value = serde_json::from_slice(&bad.stdout).unwrap();
    assert_eq!(bad_val["ok"], false);
    assert_eq!(bad_val["path"], "root.type");
    assert_eq!(bad_val["line"], 2);

    let out = run(&["layout", "switch", "my-glass", "--json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));

    // 2. browser open & status over the EXACT SAME generic app-bridge
    let out = run(&["browser", "open", "http://127.0.0.1:3000", "--json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let opened: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(opened["remote_cdp_port"], 49152);
    assert!(opened["browser_url"].as_str().unwrap().starts_with("http://127.0.0.1:"));

    let out = run(&["browser", "status", "--json"], None);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let status: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(status["open"], true);

    // Verify daemon injected terminal_id on all bridged asks and commands matched.
    let recorded = seen.lock().unwrap().clone();
    let cmds: Vec<&str> = recorded.iter().map(|a| a.command.as_str()).collect();
    assert_eq!(
        cmds,
        [
            "layout.list",
            "layout.guide",
            "layout.read",
            "layout.write",
            "layout.check",
            "layout.switch",
            "browser.cdp_open"
        ]
    );
    assert!(recorded.iter().all(|a| a.terminal_id.is_some()), "daemon must supply terminal_id");

    let _ = stop_tx.send(());
    drop(host);
    let _ = responder.join();
    let _ = m.yori(&["stop"]);
}

#[test]
fn slow_bridge_call_does_not_block_other_daemon_requests_and_bad_tokens_fail() {
    let m = Machine::start();
    let host = Arc::new(connect_host(&m));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let mut asks = rt.block_on(async { host.register_app_bridge().await.unwrap() });
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let (got_first_tx, got_first_rx) = tokio::sync::oneshot::channel::<()>();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let host_bg = host.clone();
    let responder = std::thread::spawn(move || {
        rt.block_on(async move {
            let mut got_first = Some(got_first_tx);
            let mut release = Some(release_rx);
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    maybe = asks.recv() => {
                        let Some(ask) = maybe else { break };
                        if ask.command == "layout.guide" {
                            if let Some(tx) = got_first.take() {
                                let _ = tx.send(());
                            }
                            let host_slow = host_bg.clone();
                            let rel = release.take();
                            tokio::spawn(async move {
                                if let Some(rx) = rel {
                                    let _ = rx.await;
                                }
                                let _ = host_slow
                                    .respond_app_ask(ask.call_id, ok(json!({"ok": true, "slow": true})))
                                    .await;
                            });
                        } else {
                            let _ = host_bg
                                .respond_app_ask(ask.call_id, ok(json!({"ok": true, "fast": true})))
                                .await;
                        }
                    }
                }
            }
        });
    });

    // Launch a slow call on one client, then prove a second call on a fresh
    // client (plus disallowed command & bad token checks) finish without waiting.
    let caller_a = connect_host(&m);
    let slow_handle = std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(caller_a.app_call(yori_client::AppCall {
            session: 0,
            command: "layout.guide".into(),
            params_json: "{}".into(),
        }))
    });
    let _ = got_first_rx.blocking_recv();

    let caller_b = connect_host(&m);
    let fast_rt = tokio::runtime::Runtime::new().unwrap();
    let fast = fast_rt
        .block_on(caller_b.app_call(yori_client::AppCall {
            session: 0,
            command: "layout.list".into(),
            params_json: "{}".into(),
        }))
        .unwrap();
    assert!(fast.ok, "fast call must not be head-of-line blocked by slow call");

    // Non-allowlisted commands must be rejected in the daemon before dispatch.
    let disallowed = fast_rt
        .block_on(caller_b.app_call(yori_client::AppCall {
            session: 0,
            command: "app.quit".into(),
            params_json: "{}".into(),
        }))
        .unwrap();
    assert!(!disallowed.ok);
    assert!(disallowed.error.contains("unsupported"));

    // Unknown/ended YORI_TERMINAL_TOKEN must be refused cleanly.
    let bad_tok = m
        .cmd()
        .env("YORI_APP_HOME", m.home.join("no-local-app"))
        .env("YORI_TERMINAL_TOKEN", "deadbeef-ended-token")
        .args(["layout", "list", "--json"])
        .output()
        .unwrap();
    assert!(!bad_tok.status.success());

    let _ = release_tx.send(());
    let slow = slow_handle.join().unwrap().unwrap();
    assert!(slow.ok);
    let _ = stop_tx.send(());
    drop(host);
    let _ = responder.join();
    let _ = m.yori(&["stop"]);
}

fn answer_mock(ask: &AppAsk) -> AppReply {
    let params: Value = serde_json::from_str(&ask.params_json).unwrap_or_else(|_| json!({}));
    match ask.command.as_str() {
        "layout.list" => ok(json!({
            "ok": true,
            "dir": "/remote/layouts",
            "guide": "/remote/layouts/guide-1.md",
            "schema": "/remote/layouts/layout-schema-1.json",
            "showing": "remote-glass",
            "built_in": ["yori", "focus", "agents", "scene", "zen-cockpit", "command-deck", "glass"],
            "custom": ["my-glass"]
        })),
        "layout.guide" => ok(json!({
            "ok": true,
            "path": "/remote/layouts/guide-1.md",
            "schema_path": "/remote/layouts/layout-schema-1.json",
            "text": "# Remote Guide",
            "schema": r#"{"type":"object"}"#
        })),
        "layout.read" => ok(json!({
            "ok": true,
            "name": params["name"],
            "built_in": true,
            "text": r#"{"format":1,"root":{"type":"panes"}}"#
        })),
        "layout.write" => ok(json!({
            "ok": true,
            "name": params["name"],
            "path": "/remote/layouts/my-glass/layout.json",
            "notices": []
        })),
        "layout.check" => AppReply {
            ok: false,
            result_json: json!({"path": "root.type", "line": 2, "column": 4}).to_string(),
            error: "bad layout".into(),
        },
        "layout.switch" => ok(json!({"ok": true, "showing": params["name"]})),
        "browser.cdp_open" => ok(json!({
            "cdp_port": 49152,
            "ws_path": "/devtools/browser/test",
            "url": params["url"]
        })),
        other => AppReply { ok: false, result_json: String::new(), error: format!("unexpected {other}") },
    }
}

fn ok(val: Value) -> AppReply {
    AppReply { ok: true, result_json: val.to_string(), error: String::new() }
}
