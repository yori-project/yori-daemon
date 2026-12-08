//! A person's part of a report: their folder with each terminal's last screen,
//! their titles and presence changes, an app person's shot, state and log, and
//! their entry in report.json.

use super::{Files, SkippedJson, seconds, unique};
use crate::story::role_word;
use crate::transcript::{ClientKind, PersonRecord};
use serde::Serialize;
use std::collections::BTreeSet;

/// A person's folder: each terminal's last screen as text and with
/// colours, their titles and their presence changes.
pub(super) fn write_person(files: &mut Files, p: &PersonRecord, folder: String) -> PersonJson {
    let made = files.folder(&folder);
    let mut used = BTreeSet::new();
    let mut screens = Vec::new();
    let mut titles = Vec::new();
    let mut presence = Vec::new();
    for sr in &p.screens {
        let base = unique(&mut used, &sr.terminal);
        let mut shown = sr.text.clone();
        if !shown.ends_with('\n') {
            shown.push('\n');
        }
        let text = files.file(made, format!("{folder}/{base}.screen.txt"), shown.as_bytes());
        let ansi = files.file(made, format!("{folder}/{base}.screen.ansi"), &sr.styled);
        screens.push(ScreenJson {
            terminal: sr.terminal.clone(),
            cols: sr.size.0,
            rows: sr.size.1,
            text,
            ansi,
            ended: sr.ended.is_some(),
            exit_code: sr.ended.flatten(),
        });
        titles.extend(sr.titles.iter().map(|(when, title)| (*when, &sr.terminal, title)));
        for (when, p) in &sr.presence {
            let name_of = |id: u64| p.member(id).map_or_else(|| format!("member {id}"), |m| m.name.clone());
            presence.push(PresenceJson {
                at_seconds: seconds(*when),
                terminal: sr.terminal.clone(),
                driver: p.driver.map(name_of),
                members: p
                    .members
                    .iter()
                    .map(|m| MemberJson { name: m.name.clone(), role: role_word(m.role), watching: m.watching })
                    .collect(),
                cols: p.cols,
                rows: p.rows,
            });
        }
    }
    titles.sort_by_key(|(when, ..)| *when);
    let mut lines = String::new();
    for (when, terminal, title) in titles {
        let title: String = title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        lines.push_str(&format!("{:.3}\t{terminal}\t{title}\n", when.as_secs_f64()));
    }
    let titles = files.file(made, format!("{folder}/titles.txt"), lines.as_bytes());

    presence.sort_by(|a, b| a.at_seconds.total_cmp(&b.at_seconds));
    let mut lines = String::new();
    for p in &presence {
        // Strings and numbers only: serializing it can't fail.
        lines.push_str(&serde_json::to_string(p).unwrap_or_default());
        lines.push('\n');
    }
    let presence = files.file(made, format!("{folder}/presence.jsonl"), lines.as_bytes());

    // An app person's shot, last state and log, when the
    // app left them.
    let mut copied = |from: &Option<std::path::PathBuf>, name: &str| -> Option<String> {
        let from = from.as_ref()?;
        match std::fs::read(from) {
            // Each at most its last 4 MiB, like a home's files.
            Ok(bytes) => files.file(made, format!("{folder}/{name}"), &bytes[bytes.len().saturating_sub(4 << 20)..]),
            Err(e) => {
                files
                    .skipped
                    .push(SkippedJson { path: format!("{folder}/{name}"), why: format!("couldn't be read: {e}") });
                None
            }
        }
    };
    let (shot, state, app_log) = match &p.app {
        Some(app) => (copied(&app.shot, "shot.png"), copied(&app.state, "state.json"), copied(&app.log, "app.log")),
        None => (None, None, None),
    };

    PersonJson {
        name: p.name.clone(),
        machine: p.machine.clone(),
        role: role_word(p.role),
        client: match p.client {
            ClientKind::Protocol => "protocol",
            ClientKind::Cli => "cli",
            ClientKind::App => "app",
        },
        dir: made.then_some(folder),
        screens,
        titles,
        presence,
        shot,
        state,
        app_log,
    }
}

#[derive(Serialize)]
pub(super) struct PersonJson {
    name: String,
    machine: String,
    role: &'static str,
    /// Their client kind: `protocol`, `cli` or `app`.
    client: &'static str,
    dir: Option<String>,
    screens: Vec<ScreenJson>,
    titles: Option<String>,
    presence: Option<String>,
    /// An app person's screenshot at the failure.
    #[serde(skip_serializing_if = "Option::is_none")]
    shot: Option<String>,
    /// An app person's last `state`.
    #[serde(skip_serializing_if = "Option::is_none")]
    state: Option<String>,
    /// What an app person's app printed.
    #[serde(skip_serializing_if = "Option::is_none")]
    app_log: Option<String>,
}

#[derive(Serialize)]
struct ScreenJson {
    terminal: String,
    cols: u16,
    rows: u16,
    text: Option<String>,
    ansi: Option<String>,
    ended: bool,
    exit_code: Option<u32>,
}

#[derive(Serialize)]
struct PresenceJson {
    at_seconds: f64,
    terminal: String,
    driver: Option<String>,
    members: Vec<MemberJson>,
    cols: u16,
    rows: u16,
}

#[derive(Serialize)]
struct MemberJson {
    name: String,
    role: &'static str,
    /// They watch this terminal (it is attached on their client); the
    /// session's other members are listed too.
    watching: bool,
}
