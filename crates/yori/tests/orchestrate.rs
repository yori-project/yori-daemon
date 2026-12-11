//! `yori run`, `send`, `keys`, `read`, `wait` and `agents`, against a real
//! daemon in a scratch home: each exit code and `--json` object a script relies
//! on, from outside every terminal (a person's own script), and `--on` refused
//! from inside one. Terminals are started over the protocol, as the owner;
//! their programs are `/bin/sh` scripts that report their status as agents do.

use crate::support::eventually_blocking;
use crate::support::machine::{Machine, WAIT, start, text};
use std::process::Output;

/// The one JSON object `--json` printed.
fn json(out: &Output) -> serde_json::Value {
    serde_json::from_str(text(&out.stdout).trim())
        .unwrap_or_else(|e| panic!("not one JSON object ({e}): {}\nstderr: {}", text(&out.stdout), text(&out.stderr)))
}

/// An agent in `sh`: says its token, reports itself idle, and makes a
/// turn of each line it reads, a third of a second long.
const AGENT: &str = r#"echo "token=$YORI_TERMINAL_TOKEN."; r() { printf '\033]7501;state=%s\033\\' "$1"; }; r idle
while read -r l; do r working; echo "heard $l"; sleep 0.3; r done; done"#;

/// From a person's own script (no terminal), each
/// command's exit code and `--json`: done is 0 with its object; refused
/// is 1 with `why`; bad usage is 2 with none; `wait` 0 once the turn its
/// `send` owes has ended; `run` outside a terminal is bad usage.
#[test]
fn each_command_says_how_it_went_in_its_exit_code_and_json() {
    let m = Machine::start();
    let api = start(&m, AGENT);
    eventually_blocking(WAIT, || {
        let read = text(&m.yori(&["read", &api]).stdout);
        if read.contains("token=") { Ok(()) } else { Err(read) }
    })
    .unwrap_or_else(|read| panic!("the agent never started: {read}"));

    let sent = m.yori(&["send", &api, "hello", "--json"]);
    assert_eq!(sent.status.code(), Some(0), "{}", text(&sent.stderr));
    let j = json(&sent);
    assert_eq!((j["outcome"].as_str(), j["address"].as_str()), (Some("ok"), Some(api.as_str())), "{j}");
    assert!(j["id"].as_str().is_some_and(|i| i.starts_with('#')), "{j}");

    let waited = m.yori(&["wait", &api, "--json"]);
    assert_eq!(waited.status.code(), Some(0), "{}", text(&waited.stderr));
    let j = json(&waited);
    assert_eq!(
        (j["outcome"].as_str(), j["state"].as_str(), j["turn"].as_u64()),
        (Some("finished"), Some("done"), Some(1))
    );
    assert!(j["waited_secs"].is_number(), "{j}");

    let read = m.yori(&["read", &api, "--json"]);
    assert_eq!(read.status.code(), Some(0));
    let j = json(&read);
    assert!(j["lines"].as_array().unwrap().iter().any(|l| l.as_str() == Some("heard hello")), "{j}");
    assert_eq!(j["agent"]["state"].as_str(), Some("done"));
    assert_eq!(j["agent"]["asked_at"].as_u64(), Some(0));

    let pressed = m.yori(&["keys", &api, "h", "i", "enter", "--json"]);
    assert_eq!(pressed.status.code(), Some(0), "{}", text(&pressed.stderr));
    assert_eq!(m.yori(&["wait", &api]).status.code(), Some(0));
    assert!(text(&m.yori(&["read", &api]).stdout).contains("heard hi"));

    // The text from stdin (`-`).
    let piped = m.yori_with(&["send", &api, "-"], b"from stdin");
    assert_eq!(piped.status.code(), Some(0), "{}", text(&piped.stderr));
    assert_eq!(m.yori(&["wait", &api]).status.code(), Some(0));
    assert!(text(&m.yori(&["read", &api]).stdout).contains("heard from stdin"));

    // Refused: exit 1, why and the words.
    let missing = m.yori(&["send", "nosuch", "x", "--json"]);
    assert_eq!(missing.status.code(), Some(1));
    let j = json(&missing);
    assert_eq!((j["outcome"].as_str(), j["why"].as_str()), (Some("refused"), Some("not_found")), "{j}");
    assert!(j["message"].as_str().is_some_and(|w| w.contains("nosuch")), "{j}");

    // Bad usage: exit 2, no JSON.
    for args in [
        vec!["keys", api.as_str(), "nosuchkey", "--json"],
        vec!["run", "--json", "--", "true"],
        vec!["wait", "--helpers", "--json"],
        vec!["wait", api.as_str(), "--timeout", "0", "--json"],
    ] {
        let out = m.yori(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", text(&out.stderr));
        assert!(text(&out.stdout).trim().is_empty(), "{args:?}: {}", text(&out.stdout));
    }

    // A wait that times out: 124, a check-in.
    let _ = m.yori(&["send", &api, "slowly"]);
    let slow = start(&m, "printf '\\033]7501;state=working\\033\\\\'; exec cat");
    let timed = m.yori(&["wait", &slow, "--timeout", "1", "--json"]);
    assert_eq!(timed.status.code(), Some(124), "{}", text(&timed.stderr));
    assert_eq!(json(&timed)["outcome"].as_str(), Some("timed_out"));

    assert_eq!(m.yori(&["wait", &api]).status.code(), Some(0));
    // `yori agents` lists them, most urgent first; `yori ls` says each one's state.
    let agents = m.yori(&["agents", "--json"]);
    assert_eq!(agents.status.code(), Some(0));
    let j = json(&agents);
    let listed: Vec<&str> = j["agents"].as_array().unwrap().iter().filter_map(|a| a["address"].as_str()).collect();
    assert!(listed.contains(&slow.as_str()) && listed.len() == 2, "{j}");
    assert_eq!(j["agents"][0]["state"].as_str(), Some("finished"), "most urgent first: {j}");
    assert!(text(&m.yori(&["ls"]).stdout).contains("agent Working (working, turn 0)"));

    // From inside a terminal (its token), `--on` is refused.
    let screen = text(&m.yori(&["read", &api]).stdout);
    let token = screen.split("token=").nth(1).and_then(|r| r.split('.').next()).unwrap().to_string();
    let inside =
        m.cmd().env("YORI_TERMINAL_TOKEN", &token).args(["send", "--on", "studio", &api, "x"]).output().unwrap();
    assert_eq!(inside.status.code(), Some(2), "{}", text(&inside.stderr));
    assert!(text(&inside.stderr).contains("an agent orchestrates its own machine"), "{}", text(&inside.stderr));
    // Their programs end, so their holder does with the daemon.
    for t in [&api, &slow] {
        assert!(m.yori(&["kill", t]).status.success());
    }
}
