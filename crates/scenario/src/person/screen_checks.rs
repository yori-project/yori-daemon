//! What a person sees on a terminal's screen: its text and numbers, its title,
//! its size, its end, and what they never saw or were never asked.

use crate::cli::Cli;
use crate::client::{self, TermView, View};
use crate::person::describe::describe;
use crate::person::shown::{clipboard_read, shown};
use crate::person::{Person, Terminal};
use crate::wait::Expect;
use anyhow::{Result, anyhow, bail};

impl Person {
    /// `text` is on their screen of `t`.
    pub fn sees(&self, t: &Terminal, text: &str) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_sees(cli, t, text);
        }
        if let Some(added) = &self.0.added {
            return added.sees(self, t, text);
        }
        let (t, text) = (t.clone(), text.to_string());
        self.expect(format!("sees {text:?} in {t}"), t.clone(), move |_, tv| {
            tv.is_some_and(|tv| tv.screen.text().contains(&text))
        })
    }

    /// A line of their screen of `t` that is only a number, above `n`:
    /// a counter (one number a line) has gone on past `n`. Read from the
    /// screen, so numbers that scrolled past between looks don't matter.
    /// Over the protocol only.
    pub fn sees_a_number_above(&self, t: &Terminal, n: u64) -> Expect<'_> {
        self.expect(format!("sees a number above {n} in {t}"), t.clone(), move |_, tv| {
            tv.and_then(|tv| highest_number(&tv.screen.text())).is_some_and(|m| m > n)
        })
    }

    /// The highest number their screen of `t` shows now, of its lines that
    /// are only a number (0 with none): where a counter has got to, as they
    /// see it. Over the protocol only. Reads at once.
    pub fn last_number(&self, t: &Terminal) -> Result<u64> {
        let result = self.client_for(t).and_then(|c| {
            c.with(|v| match v.terminal(&t.address) {
                None => bail!("{self} never attached to {t}"),
                Some(tv) => Ok(highest_number(&tv.screen.text()).unwrap_or(0)),
            })
        });
        let what = match &result {
            Ok(n) => format!("sees {t} counted to {n}"),
            Err(_) => format!("sees how far {t} has counted"),
        };
        self.0.steps.record_now(&self.0.name, what, result)
    }

    /// Their window title on `t` contains `text`: at the command line, the
    /// title yori shows; for a protocol person, the one the program set.
    pub fn sees_title(&self, t: &Terminal, text: &str) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_sees_title(cli, t, text);
        }
        let text = text.to_string();
        self.expect(format!("sees the title {text:?} on {t}"), t.clone(), move |_, tv| {
            tv.and_then(|tv| tv.screen.title()).is_some_and(|title| title.contains(&text))
        })
    }

    /// Their answering terminal (`PersonBuilder::answering`) has sent
    /// every answer their window on `t` was asked for, the last one too.
    pub fn terminal_has_answered(&self, t: &Terminal) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_terminal_has_answered(cli, t);
        }
        let what = format!("{self}'s terminal has answered on {t}");
        Expect::new(self.0.steps.clone(), &self.0.name, what, move |_| async move {
            Err(anyhow::anyhow!("{self} has no terminal that answers: they join over the protocol"))
        })
    }

    /// They see that `t` is `cols` × `rows` now (its driver's size), as
    /// its latest `Presence` says. A protocol person only.
    pub fn sees_size(&self, t: &Terminal, cols: u16, rows: u16) -> Expect<'_> {
        let what = format!("sees {t} at {cols}x{rows}");
        if self.0.cli.is_some() {
            return Expect::new(self.0.steps.clone(), &self.0.name, what, move |_| async move {
                bail!("{self} is at the command line: sees_size is for a protocol person")
            });
        }
        self.expect(what, t.clone(), move |_, tv| {
            tv.and_then(|tv| tv.presence.as_ref()).is_some_and(|p| (p.cols, p.rows) == (cols, rows))
        })
    }

    /// They see that `t`'s program ended.
    pub fn sees_ended(&self, t: &Terminal) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_sees_ended(cli, t);
        }
        self.expect(format!("sees {t} end"), t.clone(), |_, tv| tv.is_some_and(|tv| tv.ended.is_some()))
    }

    /// `text` never reached their screen of `t`, at any point. Checks at
    /// once: put it after a positive check that something later arrived.
    pub fn never_saw(&self, t: &Terminal, text: &str) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_never_saw(cli, t, text);
        }
        let result = self.client_for(t).and_then(|c| {
            c.with(|v| match v.terminal(&t.address) {
                None => bail!("{self} never attached to {t}, so never seeing {text:?} proves nothing"),
                Some(tv) if shown(&tv.log).contains(text) || tv.screen.text().contains(text) => {
                    bail!("{self} saw {text:?} in {t}\n{}", describe(&self.0.name, t, v))
                }
                Some(_) => Ok(()),
            })
        });
        self.0.steps.record_now(&self.0.name, format!("never saw {text:?} in {t}"), result)
    }

    /// Nobody asked them for control of `t`. Checks at once.
    pub fn was_never_asked(&self, t: &Terminal) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_was_never_asked(cli, t);
        }
        let result = self.client_for(t).and_then(|c| {
            c.with(|v| match v.terminal(&t.address) {
                None => bail!("{self} never attached to {t}"),
                Some(tv) if !tv.asked_by.is_empty() => {
                    bail!("{self} was asked to hand over {t}\n{}", describe(&self.0.name, t, v))
                }
                Some(_) => Ok(()),
            })
        });
        self.0.steps.record_now(&self.0.name, format!("was never asked to hand over {t}"), result)
    }

    /// No clipboard read (an OSC 52 query) from `t`'s program ever reached
    /// them, in a redraw or live: clipboard reads are never allowed
    /// (product.md), and the daemon takes them out. Checks at
    /// once: put it after a positive check that later output arrived.
    pub fn was_never_sent_a_clipboard_read(&self, t: &Terminal) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_was_never_sent_a_clipboard_read(cli, t);
        }
        let result = self.client_for(t).and_then(|c| {
            c.with(|v| match v.terminal(&t.address) {
                None => bail!("{self} never attached to {t}"),
                Some(tv) => match clipboard_read(&tv.log) {
                    Some(read) => bail!("{self} was sent a clipboard read in {t}: {read:?}"),
                    None => Ok(()),
                },
            })
        });
        self.0.steps.record_now(&self.0.name, format!("was never sent a clipboard read from {t}"), result)
    }

    /// A CLI person's `yori` processes still running, one per open window
    /// (none for a protocol person). For the harness's own tests.
    #[doc(hidden)]
    pub fn window_pids(&self) -> Vec<u32> {
        self.0.cli.as_ref().map(Cli::running_pids).unwrap_or_default()
    }

    /// Their screen of `t` as text, if they ever attached to it.
    pub fn screen(&self, t: &Terminal) -> Option<String> {
        if let Some(cli) = &self.0.cli {
            return self.cli_screen(cli, t);
        }
        self.client_for(t).ok()?.with(|v| v.terminal(&t.address).map(|tv| tv.screen.text()))
    }

    /// An expectation on what they were shown of `t`.
    pub(super) fn expect<F>(&self, what: String, t: Terminal, mut cond: F) -> Expect<'_>
    where
        F: FnMut(&View, Option<&TermView>) -> bool + Send + 'static,
    {
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.client_for(&t)?;
            match c.wait_for(within, |v| cond(v, v.terminal(&t.address)).then_some(())).await {
                Some(()) => Ok(()),
                None => {
                    let state = c.with(|v| describe(&self.0.name, &t, v));
                    Err(anyhow!("expected: {self} {what}\nstill not so after {}\n{state}", client::secs(within)))
                }
            }
        })
    }
}

/// The highest of `text`'s lines that are only a number, if any.
fn highest_number(text: &str) -> Option<u64> {
    text.lines()
        .map(|l| l.trim_matches(|c: char| c == '\r' || c == ' '))
        .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_digit()))
        .filter_map(|l| l.parse::<u64>().ok())
        .max()
}
