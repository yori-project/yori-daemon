//! What a CLI person saw, put into words: the screens kept for the report and
//! the descriptions failure messages give.

use super::window::{Purpose, Window};
use super::{Cli, indent};
use crate::client::secs;
use crate::transcript::ScreenRecord;
use std::time::Duration;

impl Cli {
    /// Each terminal they had a window on, as the latest such window
    /// shows it, with the titles of all of them.
    pub fn records(&self) -> Vec<ScreenRecord> {
        self.with(|v| {
            let mut terminals: Vec<&str> = Vec::new();
            for w in &v.windows {
                if let Purpose::Shows(t) = &w.purpose
                    && !terminals.contains(&t.as_str())
                {
                    terminals.push(t);
                }
            }
            // And each window that asked them things, as it was last.
            let asked = v.windows.iter().filter_map(|w| match &w.purpose {
                Purpose::Asks(label) => Some(ScreenRecord {
                    terminal: format!("`{}` ({label})", w.command),
                    size: w.screen.size(),
                    text: w.screen.text(),
                    styled: w.screen.styled(),
                    titles: w.titles.clone(),
                    presence: Vec::new(),
                    ended: None,
                }),
                _ => None,
            });
            let asked: Vec<ScreenRecord> = asked.collect();
            terminals
                .into_iter()
                .filter_map(|t| {
                    let last = v.window(t)?;
                    Some(ScreenRecord {
                        terminal: t.into(),
                        size: last.screen.size(),
                        text: last.screen.text(),
                        styled: last.screen.styled(),
                        titles: v.windows_of(t).flat_map(|w| w.titles.iter().cloned()).collect(),
                        presence: Vec::new(),
                        ended: last.ended(),
                    })
                })
                .chain(asked)
                .collect()
        })
    }

    /// What the latest window called `label` printed, as it wrote its lines
    /// ([`super::window::Window::written`]), and whether it still
    /// runs, if there is one.
    pub fn asked(&self, label: &str) -> Option<(String, bool)> {
        self.with(|v| {
            v.windows.iter().rev().find(|w| w.asks(label)).and_then(|w| Some((w.written().ok()?, w.running())))
        })
    }

    /// What they saw of `terminal`, for failure messages.
    pub fn describe(&self, terminal: &str) -> String {
        self.with(|v| {
            let mut out = format!("what {} saw of {terminal} at the yori command line:\n", self.person);
            let Some(w) = v.window(terminal) else {
                out.push_str("  nothing: no window of theirs ever showed it\n");
                return out;
            };
            let state = w.exited.as_ref().map_or_else(|| "running".to_string(), |how| format!("exited, {how}"));
            out.push_str(&format!("  window `{}` ({state})\n", w.command));
            out.push_str(&format!("  title: {:?}\n", w.title().unwrap_or_default()));
            describe_screen(&mut out, w);
            let titles: Vec<&(Duration, String)> = v.windows_of(terminal).flat_map(|w| &w.titles).collect();
            if titles.len() > 1 {
                out.push_str("  titles, latest last:\n");
                for (at, t) in titles.iter().rev().take(8).rev() {
                    out.push_str(&format!("    {} {t:?}\n", secs(*at)));
                }
            }
            out
        })
    }

    /// What every window opened since `since` printed, for failure messages.
    pub fn describe_since(&self, since: Duration) -> String {
        self.with(|v| {
            let mut out = String::new();
            for w in v.windows.iter().filter(|w| w.opened >= since) {
                let state = w.exited.as_deref().unwrap_or("running");
                out.push_str(&format!("  `{}` ({state}) printed:\n{}\n", w.command, indent(&w.printed())));
            }
            out
        })
    }
}

fn describe_screen(out: &mut String, w: &Window) {
    let rows = w.screen.rows();
    let used = rows.iter().rposition(|r| !r.is_empty()).map_or(0, |i| i + 1);
    let (cols, lines) = w.screen.size();
    out.push_str(&format!("  screen ({cols}x{lines}):\n"));
    for row in &rows[..used] {
        out.push_str(&format!("    | {row}\n"));
    }
    if used == 0 {
        out.push_str("    (blank)\n");
    }
}
