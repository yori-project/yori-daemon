//! `yori agents`: every agent, most urgent first, as the
//! Agents view lists them.

use super::{Ended, JSON, client, failed, refused};
use serde_json::{Value, json};
use std::time::Duration;
use yori_client::Client;

/// A machine to list the agents of: how to dial it (`None`: this one),
/// and what to call it in the list (`None`: this one).
type ListedMachine = (Option<String>, Option<String>);

/// `yori agents`: every agent, most urgent first, from the
/// client crate's model, as the Agents view lists them.
pub async fn agents(on: Option<&str>, all: bool, mine: bool, dials: &yori_client::Dials) -> Ended {
    let targets = match listed_machines(on, all, dials).await {
        Ok(targets) => targets,
        Err(e) => return e,
    };
    let mut rows = Vec::new();
    for (dial, name) in targets {
        let c = match dial.as_deref() {
            Some(fingerprint) if all => {
                let options = match crate::attach::options(dials) {
                    Ok(o) => o,
                    Err(e) => return refused("no_daemon", format!("{e:#}"), "", None),
                };
                Client::connect_to_with(options, &fingerprint.replace(' ', "")).await.map_err(|e| failed(&e, ""))
            }
            dial => client(dial, dials).await,
        };
        match c {
            Ok(c) => rows.extend(yori_client::agents::rows(&c.sessions_now(), name.as_deref())),
            // One that can't be reached said so (on stderr); the rest are listed.
            Err(_) if all => {}
            Err(e) => return e,
        }
    }
    if mine {
        rows = yori_client::agents::mine(rows);
    }
    yori_client::agents::by_urgency(&mut rows);
    if !JSON.load(std::sync::atomic::Ordering::Relaxed) {
        if rows.is_empty() {
            println!("no agents on your machines or in sessions shared with you");
        }
        for r in &rows {
            println!("{}", row_words(r));
        }
    }
    let listed: Vec<Value> = rows.iter().map(row_json).collect();
    Ended { code: 0, json: json!({ "outcome": "ok", "agents": listed }) }
}

/// The machines whose agents are listed: `on`, this one, or (`all`) this
/// one and every machine this home dials; or how it ended.
async fn listed_machines(on: Option<&str>, all: bool, dials: &yori_client::Dials) -> Result<Vec<ListedMachine>, Ended> {
    let mut targets: Vec<ListedMachine> = Vec::new();
    match (on, all) {
        (Some(m), _) => targets.push((Some(m.to_string()), Some(m.to_string()))),
        (None, false) => targets.push((None, None)),
        (None, true) => {
            targets.push((None, None));
            let here = client(None, dials).await?;
            match here.machines().await {
                Ok(ms) => targets.extend(ms.into_iter().map(|m| (Some(m.fingerprint.to_string()), Some(m.name)))),
                Err(e) => return Err(failed(&e, "")),
            }
        }
    }
    Ok(targets)
}

/// One row in `--json`.
pub(crate) fn row_json(r: &yori_client::agents::Row) -> Value {
    json!({
        "state": r.state.value(),
        "line": r.line,
        "address": r.address(),
        "id": r.terminal.id.as_str(),
        "machine": r.machine,
        "started_by": r.started_by.as_ref().map(|p| json!({ "name": p.name, "you": p.is_you })),
        "parent": r.parent,
        "since": r.held.as_secs(),
        "needs": yori_client::agents::need(&r.terminal),
    })
}

/// One row as people read it: `Needs you  Run the migration?  api/1 on
/// studio  started by you  2m`.
fn row_words(r: &yori_client::agents::Row) -> String {
    let at = match &r.machine {
        Some(m) => format!("{} on {m}", r.address()),
        None => r.address(),
    };
    let who = match (&r.parent, &r.started_by) {
        (Some(p), _) => format!("helper of {p}"),
        (None, Some(p)) if p.is_you => "started by you".to_string(),
        (None, Some(p)) => format!("{}'s agent", p.name),
        (None, None) => String::new(),
    };
    let word = match yori_client::agents::need(&r.terminal) {
        Some(need) if r.state == yori_client::agents::State::NeedsYou => format!("{} ({need})", r.state.label()),
        _ => r.state.label().to_string(),
    };
    format!("{word}\t{}\t{at}\t{who}\t{}", r.line, held(r.held))
}

/// How long, as the view shows it: `45s`, `2m`, `3h`, `2d`.
pub(super) fn held(d: Duration) -> String {
    match d.as_secs() {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3600),
        s => format!("{}d", s / 86_400),
    }
}
