//! A slow reader and the redraws it gets: stopping and resuming reading, and
//! checks that a redraw replaced what it missed and nothing was shown torn.

use crate::client::Stretch;
use crate::person::describe::describe;
use crate::person::shown::shown;
use crate::person::{Person, Terminal};
use crate::wait::Expect;
use anyhow::{Result, bail};

// A slow link (S-020): a person whose client can't keep up with a terminal.
impl Person {
    /// Their client stops reading `t`, as one on a slow link would: what
    /// arrives for it waits unread, and none of its credit goes back, so
    /// the daemon soon stops sending its output. Their other terminals, and
    /// everyone else's, carry on.
    pub async fn stops_reading(&self, t: &Terminal) -> Result<()> {
        self.step(format!("stops reading {t} (a slow link)"), async { self.attached_to(t)?.stops_reading(&t.address) })
            .await
    }

    /// Their client catches up on `t`: it reads what waited, in order,
    /// granting the credit back, and reads on.
    pub async fn resumes_reading(&self, t: &Terminal) -> Result<()> {
        self.step(format!("catches up on {t}"), async { self.attached_to(t)?.resumes_reading(&t.address) }).await
    }

    /// The daemon redrew `t` for them after they fell behind: the screen
    /// as it is now, not what they missed.
    pub fn is_redrawn(&self, t: &Terminal) -> Expect<'_> {
        self.expect(format!("is redrawn {t} after falling behind"), t.clone(), |_, tv| {
            tv.is_some_and(|tv| tv.redraws > 0)
        })
    }

    /// Since they attached `t`, it was never redrawn for them: everything
    /// after the attach's own screen came as live output (a link that
    /// healed in time, S-037). Checks at once: put it after a positive check.
    pub fn was_never_redrawn(&self, t: &Terminal) -> Result<()> {
        let result = self.client_for(t).and_then(|c| {
            c.with(|v| match v.terminal(&t.address) {
                None => bail!("{self} never attached to {t}"),
                Some(tv) if tv.stretches.len() > 1 || tv.redraws > 0 => bail!(
                    "{self} was redrawn {t} {} time(s) after attaching it\n{}",
                    tv.stretches.len().saturating_sub(1).max(tv.redraws),
                    describe(&self.0.name, t, v)
                ),
                Some(_) => Ok(()),
            })
        });
        self.0.steps.record_now(&self.0.name, format!("was never redrawn {t} after attaching it"), result)
    }

    /// They were never shown torn output of `t`, whose program prints
    /// numbers one per line (`seq`): from each redraw on, every number they
    /// were shown follows the one before it. Output they missed while behind
    /// would leave a gap. Checks at once: put it after a positive check.
    pub fn was_never_shown_torn_output(&self, t: &Terminal) -> Result<()> {
        let result = self.client_for(t).and_then(|c| {
            c.with(|v| match v.terminal(&t.address) {
                None => bail!("{self} never attached to {t}"),
                Some(tv) => match gap_in(&tv.stretches) {
                    Some(gap) => bail!("{self} was shown torn output of {t}: {gap}\n{}", describe(&self.0.name, t, v)),
                    None => Ok(()),
                },
            })
        });
        self.0.steps.record_now(&self.0.name, format!("was never shown torn output of {t}"), result)
    }
}

/// The first place where a stretch of what a person was shown (a redraw,
/// then the output after it) skips a number: of the lines that are only a
/// number and finished, each must follow the one before it. The redraw is
/// read as its screen shows it, up to the cursor, so a line it cut is
/// joined to the rest of it in the output.
fn gap_in(stretches: &[Stretch]) -> Option<String> {
    for (i, s) in stretches.iter().enumerate() {
        let Ok(mut screen) = yori_vt::Screen::new(s.size.0, s.size.1) else { continue };
        screen.feed(&s.redraw);
        let rows = screen.rows();
        let (col, row) = screen.cursor();
        let row = usize::from(row).min(rows.len());
        // The cursor's row up to the cursor: what the output goes on from.
        // At its start, the row was written and the cursor returned (a
        // `\r` whose `\n` hadn't come yet): all of it.
        let at = if col == 0 { usize::MAX } else { usize::from(col) };
        let cut: String = rows.get(row).map(|r| r.chars().take(at).collect()).unwrap_or_default();
        let mut text = rows[..row].join("\n");
        text.push('\n');
        text.push_str(&cut);
        text.push_str(&shown(&s.live));
        // Only finished lines: the last may have been cut short where the
        // stretch ended (output stops mid-line when a channel falls behind,
        // and the next redraw replaces it).
        let finished = text.rsplit_once('\n').map_or("", |(lines, _)| lines);
        let mut last: Option<u64> = None;
        for line in finished.split('\n').map(|l| l.trim_matches(|c: char| c == '\r' || c == ' ')) {
            let Some(n) = line.chars().all(|c| c.is_ascii_digit()).then(|| line.parse::<u64>().ok()).flatten() else {
                continue;
            };
            if let Some(before) = last
                && n != before + 1
            {
                return Some(format!("after redraw {i}, {n} came right after {before}"));
            }
            last = Some(n);
        }
    }
    None
}

#[cfg(test)]
mod tests;
