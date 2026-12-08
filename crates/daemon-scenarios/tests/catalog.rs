//! The daemon's section of the scenario catalog in
//! docs/engineering/scenarios.md ("The daemon's scenarios") and this
//! crate's scenarios agree, and its scenarios that reach a server are
//! tagged `ssh`, by the core's checks (`yori_scenario::crate_checks`); and
//! none is tagged `app`, which is the app's end's. The app's end checks its
//! own section.

use std::path::Path;
use yori_scenario::crate_checks::catalog::{EndCatalog, Holds, disagreements_in};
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
    };
    let problems = disagreements_in(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."), &end);
    assert!(problems.is_empty(), "the catalog and the scenarios disagree:\n  {}", problems.join("\n  "));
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
