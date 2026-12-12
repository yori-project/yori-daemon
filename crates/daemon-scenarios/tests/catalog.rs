//! The daemon's section of the scenario catalog in
//! docs/engineering/scenarios.md ("The daemon's scenarios") and this
//! crate's scenarios agree, and its scenarios that reach a server are
//! tagged `ssh`, by the core's checks (`yori_scenario::crate_checks`); and
//! none is tagged `app`, which is the app's end's; and every gate here
//! that is locked or done is a milestone the catalog counts built. The
//! app's end checks its own section.

use std::path::Path;
use yori_scenario::crate_checks::catalog::{EndCatalog, Holds, disagreements_in, is_being_built};
use yori_scenario::crate_checks::server_tags::{scenario_sources, server_reach};

#[test]
fn the_catalog_and_the_scenarios_agree() {
    let end = EndCatalog {
        catalog: "docs/engineering/scenarios.md",
        roadmap: "docs/roadmap.md",
        section: "### The daemon's scenarios",
        kinds: &["protocol", "cli"],
        scenarios: &yori_daemon_scenarios::all(),
        holds: Holds::NotTagged("app"),
        waiting: yori_daemon_scenarios::WAITING,
        pending: yori_daemon_scenarios::PENDING,
    };
    let problems = disagreements_in(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."), &end);
    assert!(problems.is_empty(), "the catalog and the scenarios disagree:\n  {}", problems.join("\n  "));
}

#[test]
fn every_gate_locked_or_done_is_a_milestone_being_built() {
    let gates = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/gates");
    let mut held = Vec::new();
    for entry in std::fs::read_dir(&gates).unwrap() {
        let path = entry.unwrap().path();
        let Some(milestone) = path.file_stem().and_then(|s| s.to_str()).filter(|s| s.starts_with('M')) else {
            continue;
        };
        let gate = std::fs::read_to_string(&path).unwrap();
        let status = gate.lines().find_map(|l| l.strip_prefix("Status: ")).unwrap_or_default();
        if status.starts_with("**Locked**") || status.starts_with("**Done**") {
            held.push(milestone.to_string());
        }
    }
    // So the search itself can't quietly find nothing.
    assert!(!held.is_empty(), "no gate in {} is locked or done", gates.display());
    let unbuilt: Vec<_> = held.iter().filter(|m| !is_being_built(m)).collect();
    assert!(unbuilt.is_empty(), "locked or done, but not a milestone the catalog counts built: {unbuilt:?}");
}

#[test]
fn every_scenario_that_reaches_a_server_is_tagged_ssh() {
    let sources = scenario_sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("scenarios")).unwrap();
    let reach = server_reach(&sources, &yori_daemon_scenarios::all()).unwrap();
    // So the search itself can't quietly find nothing.
    assert!(
        reach.reaching.iter().any(|id| id == "S-036"),
        "S-036 reaches a server, but only these were found: {:?}",
        reach.reaching
    );
    assert!(reach.untagged.is_empty(), "{}", reach.untagged.join("\n"));
}
