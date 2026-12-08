//! What a person was shown of a terminal, written out for failure messages.

use crate::client::{self, View};
use crate::person::{Terminal, role_word};

/// What a person was shown of `t`, for failure messages.
pub(super) fn describe(who: &str, t: &Terminal, v: &View) -> String {
    let mut out = format!("what {who} saw of {t}:\n");
    let Some(tv) = v.terminal(&t.address) else {
        out.push_str("  nothing: they never attached to it\n");
        return out;
    };
    let rows = tv.screen.rows();
    let used = rows.iter().rposition(|r| !r.is_empty()).map_or(0, |i| i + 1);
    let (cols, lines) = tv.screen.size();
    out.push_str(&format!("  screen ({cols}x{lines}):\n"));
    for row in &rows[..used] {
        out.push_str(&format!("    | {row}\n"));
    }
    if used == 0 {
        out.push_str("    (blank)\n");
    }
    let name_of = |id: u64| -> String {
        let named = tv.presence.as_ref().and_then(|p| client::member_names(p).remove(&id));
        match named {
            Some(n) if id == v.me => format!("{n} (them)"),
            Some(n) => n,
            None => format!("member {id}"),
        }
    };
    match &tv.presence {
        None => out.push_str("  driver: not known yet (no presence received)\n"),
        Some(p) => {
            let driver = p.driver.map_or_else(|| "nobody".to_string(), name_of);
            out.push_str(&format!("  driver: {driver}\n"));
            let members = |watching: bool| -> Vec<String> {
                let these = p.members.iter().filter(|m| m.watching == watching);
                these.map(|m| format!("{} ({})", m.name, role_word(m.role))).collect()
            };
            out.push_str(&format!("  members: {}\n", members(true).join(", ")));
            let elsewhere = members(false);
            if !elsewhere.is_empty() {
                out.push_str(&format!("  in the session, not watching it: {}\n", elsewhere.join(", ")));
            }
        }
    }
    if !tv.asked_by.is_empty() {
        let askers: Vec<String> = tv.asked_by.iter().map(|id| name_of(*id)).collect();
        out.push_str(&format!("  asked to hand over by: {}\n", askers.join(", ")));
    }
    let errors: Vec<String> = v.errors_since(0).map(|e| format!("{e:?}")).collect();
    if !errors.is_empty() {
        out.push_str(&format!("  errors: {}\n", errors.join(", ")));
    }
    match tv.ended {
        Some(Some(code)) => out.push_str(&format!("  the program ended (exit code {code})\n")),
        Some(None) => out.push_str("  the program ended\n"),
        None => {}
    }
    if !v.is_attached(&t.address) {
        let others: Vec<String> = v.channels.values().filter(|a| **a != t.address).cloned().collect();
        match others.as_slice() {
            [] => out.push_str("  not attached now\n"),
            _ => out.push_str(&format!("  not attached now; attached to {}\n", others.join(", "))),
        }
    }
    if tv.redraws > 0 {
        out.push_str(&format!("  redrawn {} time(s) after falling behind\n", tv.redraws));
    }
    if let Some(why) = &v.closed {
        out.push_str(&format!("  connection closed: {why}\n"));
    }
    out
}
