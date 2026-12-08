//! A scenario that reaches a server (`w.server(…)`: a Docker container, to
//! which `yori connect` sends this code's static Linux build) is tagged
//! `ssh`. The runner goes by the tag: it builds the static build before it
//! runs anything, and a run that finds no Docker is skipped, not failed.
//! Without the tag, a build of an earlier commit was built again inside
//! the run (S-095: a minute of a run whose steps took 5 s, the step that
//! waited for it saying 0 s), and the run failed where there is no Docker.

use crate::Scenario;
use std::path::{Path, PathBuf};

/// A scenario source file.
pub struct Source {
    /// Where it is.
    pub path: PathBuf,
    /// What it says.
    pub text: String,
}

/// The scenarios whose functions reach a server.
pub struct ServerReach {
    /// Their ids, sorted.
    pub reaching: Vec<String>,
    /// One line for each of them that isn't tagged `ssh`.
    pub untagged: Vec<String>,
}

/// Every `.rs` file under `dir`, its folders' too, with its text.
pub fn scenario_sources(dir: &Path) -> std::io::Result<Vec<Source>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(scenario_sources(&path)?);
        } else if path.extension().is_some_and(|x| x == "rs") {
            let text = std::fs::read_to_string(&path)?;
            found.push(Source { path, text });
        }
    }
    Ok(found)
}

/// Which scenarios in `sources` reach a server, and which of those
/// `scenarios` (the end's own, as registered) doesn't tag `ssh`. Fails on
/// a scenario attribute it can't read.
pub fn server_reach(sources: &[Source], scenarios: &[&Scenario]) -> Result<ServerReach, String> {
    let mut reach = ServerReach { reaching: Vec::new(), untagged: Vec::new() };
    for Source { path, text } in sources {
        for id in reaching_ids(text).map_err(|why| format!("{}: {why}", path.display()))? {
            if !scenarios.iter().any(|s| s.id == id && s.tags.contains(&"ssh")) {
                reach.untagged.push(format!("{id} ({}) reaches a server but isn't tagged `ssh`", path.display()));
            }
            reach.reaching.push(id);
        }
    }
    reach.reaching.sort();
    Ok(reach)
}

/// The ids of the scenarios in `source` whose functions reach a server:
/// each scenario is its attribute, then its function, up to the next one's.
fn reaching_ids(source: &str) -> Result<Vec<String>, String> {
    let mut ids = Vec::new();
    for scenario in source.split("#[scenario(").skip(1) {
        let (attribute, body) = scenario.split_once(")]").ok_or("a scenario attribute ends with `)]`")?;
        if !body.contains(".server(\"") {
            continue;
        }
        let id = attribute.split('"').nth(1).ok_or("a scenario attribute starts with its id")?;
        ids.push(id.to_string());
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ScenarioFuture, World};

    fn nothing(_: &mut World) -> ScenarioFuture<'_> {
        Box::pin(async { Ok(()) })
    }

    static TAGGED: Scenario = Scenario { id: "S-001", name: "tagged", tags: &["ssh"], story: "", run: nothing };
    static UNTAGGED: Scenario = Scenario { id: "S-002", name: "untagged", tags: &["cli"], story: "", run: nothing };

    const SOURCE: &str = "#[scenario(id = \"S-001\", tags = [\"ssh\"])]\nasync fn tagged() { w.server(\"box\") }\n\
        #[scenario(id = \"S-002\", tags = [\"cli\"])]\nasync fn untagged() { w.server(\"box\") }\n\
        #[scenario(id = \"S-003\", tags = [\"cli\"])]\nasync fn stays_home() {}\n";

    #[test]
    fn a_scenario_that_reaches_a_server_untagged_is_named() {
        let sources = [Source { path: "a.rs".into(), text: SOURCE.into() }];
        let reach = server_reach(&sources, &[&TAGGED, &UNTAGGED]).unwrap();
        assert_eq!(reach.reaching, ["S-001", "S-002"]);
        assert_eq!(reach.untagged, ["S-002 (a.rs) reaches a server but isn't tagged `ssh`"]);
    }
}
