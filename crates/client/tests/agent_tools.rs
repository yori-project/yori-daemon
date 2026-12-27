//! Live delivery across real connections, including a reconnect.

use crate::support::{Machine, eventually, within};
use std::time::Duration;
use yori_client::{Connection, Feature, OpenAsked, OpenChanges, OpenFile, OpenInApp, OpenPlacement};

#[tokio::test]
async fn only_opted_in_apps_receive_live_requests_and_reconnects_opt_in_again() {
    let m = Machine::new();
    let cli = m.connect("cli").await;
    let app = m.connect("app").await;
    let old = m.connect_as_0_1_1("old").await;
    assert!(app.can(Feature::AgentTools));
    assert!(!old.can(Feature::AgentTools));
    let target = OpenInApp::Changes(OpenChanges { folder: "/".into(), ..Default::default() });
    assert!(
        old.open_in_app(target.clone())
            .await
            .unwrap_err()
            .to_string()
            .contains(yori_proto::capability::AGENT_TOOLS_SINCE)
    );
    assert_eq!(cli.open_in_app(target.clone()).await.unwrap(), 0);
    let mut first = app.app_actions().await.unwrap();
    let other = m.connect("second").await;
    let mut second = other.app_actions().await.unwrap();
    assert_eq!(cli.open_in_app(target.clone()).await.unwrap(), 2);
    let event = OpenAsked { terminal_id: None, target: target.clone() };
    for stream in [&mut first, &mut second] {
        assert_eq!(within("an open", stream.next()).await, Some(event.clone()));
    }
    let said = m.yori(&["open", "/bin/sh:2-5:4", "--split", "--background", "--json"]);
    assert_eq!(serde_json::from_str::<serde_json::Value>(&said).unwrap()["delivered_to"], 2);
    let sh = std::fs::canonicalize("/bin/sh").unwrap().to_string_lossy().into_owned();
    let bin = std::fs::canonicalize("/bin").unwrap().to_string_lossy().into_owned();
    let file = OpenFile {
        path: sh.clone(),
        line: Some(2),
        end_line: Some(5),
        column: Some(4),
        placement: OpenPlacement::Split,
        focus: Some(false),
    };
    assert_eq!(within("a file", first.next()).await.unwrap().target, OpenInApp::File(file));
    let said = m.yori(&["diff", "/bin/sh", "--tab", "--focus"]);
    assert!(said.contains("told 2 apps"));
    let changes = OpenChanges { folder: bin, file: Some(sh), placement: OpenPlacement::Tab, focus: Some(true) };
    assert_eq!(within("changes", first.next()).await.unwrap().target, OpenInApp::Changes(changes));
    let mut connection = app.connection();
    m.restart();
    while !matches!(connection.now(), Connection::Serving { nth: 2 }) {
        within("reconnected", connection.next()).await.unwrap();
    }
    eventually(Duration::from_secs(5), async || {
        let count = cli.open_in_app(target.clone()).await;
        if count == Ok(2) { Ok(()) } else { Err(count) }
    })
    .await
    .unwrap();
    assert_eq!(within("an open after restart", first.next()).await, Some(event.clone()));
    assert_eq!(within("no previous opens", second.next()).await, Some(event));
    app.close().await;
    assert_eq!(within("closed", first.next()).await, None);
}

#[tokio::test]
async fn an_app_can_subscribe_while_offline() {
    let m = Machine::new();
    let cli = m.connect("cli").await;
    let app = m.connect("app").await;
    app.hold_disconnected(true);
    let mut actions = app.app_actions().await.unwrap();
    app.hold_disconnected(false);
    let target = OpenInApp::Changes(OpenChanges { folder: "/".into(), ..Default::default() });
    eventually(crate::support::WAIT, async || {
        let count = cli.open_in_app(target.clone()).await;
        if count == Ok(1) { Ok(()) } else { Err(count) }
    })
    .await
    .unwrap();
    assert_eq!(within("an open after reconnect", actions.next()).await.unwrap().target, target);
}

#[test]
fn setup_uses_the_config_override_for_both_files_and_reports_failures() {
    let m = Machine::new();
    let catalog: toml::Table = toml::from_str(include_str!("../src/agent_setup/agents.toml")).unwrap();
    let agent = catalog["agent"].as_array().unwrap().iter().find(|a| a.get("home_server").is_some()).unwrap();
    let custom = m.home.join("custom");
    std::fs::create_dir(&custom).unwrap();
    let server = custom.join(agent["server"]["file"].as_str().unwrap());
    std::fs::write(&server, "{").unwrap();
    let out = m
        .yori_command(&["setup-agents", "--dry-run", "--json"])
        .env("YORI_TEST_REAL_HOME", &m.home)
        .env_remove("YORI_HOME")
        .env(agent["override_dir"].as_str().unwrap(), &custom)
        .output()
        .unwrap();
    let results: Vec<serde_json::Value> = serde_json::from_slice(&out.stdout).unwrap();
    let status =
        |path| results.iter().find(|v| v["file"] == serde_json::json!(path)).unwrap()["outcome"].as_str().unwrap();
    assert_eq!(status(custom.join(agent["instructions"].as_str().unwrap())), "would change");
    assert!(status(server).starts_with("failed"));
    assert_eq!(out.status.code(), Some(1));
}
