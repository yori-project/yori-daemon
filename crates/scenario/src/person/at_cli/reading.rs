//! What a person at the command line reads: their screen, who drives and who
//! is here in the window title, refusals, and what `yori ls` and `yori
//! holders` print, each waited for as their windows change.

use crate::cli::{self, Cli, Driver, Status};
use crate::client::secs;
use crate::person::shown::{clipboard_read, shown};
use crate::person::{Person, Terminal};
use crate::wait::Expect;
use anyhow::{Result, anyhow, bail};

/// The longest a person looks at their windows before running `yori
/// holders` again (`sees_in_holders`).
const HOLDERS_AGAIN: std::time::Duration = std::time::Duration::from_millis(100);

// Expectations.
impl Person {
    pub(in crate::person) fn cli_sees<'a>(&'a self, cli: &'a Cli, t: &Terminal, text: &str) -> Expect<'a> {
        let text = text.to_string();
        self.cli_expect(cli, format!("sees {text:?} in {t}"), t, move |v, t| {
            v.window(t).is_some_and(|w| w.screen.text().contains(&text))
        })
    }

    pub(in crate::person) fn cli_sees_title<'a>(&'a self, cli: &'a Cli, t: &Terminal, text: &str) -> Expect<'a> {
        let text = text.to_string();
        self.cli_expect(cli, format!("sees the title {text:?} on {t}"), t, move |v, t| {
            v.window(t).and_then(|w| w.title()).is_some_and(|title| title.contains(&text))
        })
    }

    pub(in crate::person) fn cli_terminal_has_answered<'a>(&'a self, cli: &'a Cli, t: &Terminal) -> Expect<'a> {
        self.cli_expect(cli, format!("sees their terminal answer yori on {t}"), t, |v, t| {
            v.window(t).is_some_and(|w| w.answered())
        })
    }

    pub(in crate::person) fn cli_drives<'a>(&'a self, cli: &'a Cli, t: &Terminal) -> Expect<'a> {
        self.cli_status(cli, format!("drives {t}"), t, |s| s.driver == Some(Driver::Me))
    }

    pub(in crate::person) fn cli_is_watching<'a>(&'a self, cli: &'a Cli, t: &Terminal) -> Expect<'a> {
        self.cli_status(cli, format!("is watching {t}"), t, |s| s.driver.as_ref().is_some_and(|d| *d != Driver::Me))
    }

    pub(in crate::person) fn cli_is_asked_by<'a>(&'a self, cli: &'a Cli, by: &Person, t: &Terminal) -> Expect<'a> {
        let by = by.name().to_string();
        self.cli_status(cli, format!("is asked by {by} to hand over {t}"), t, move |s| {
            s.asked_by.as_deref() == Some(&by)
        })
    }

    pub(in crate::person) fn cli_sees_driver<'a>(&'a self, cli: &'a Cli, t: &Terminal, driver: &Person) -> Expect<'a> {
        let want = if driver.name() == self.name() { Driver::Me } else { Driver::Named(driver.name().into()) };
        self.cli_status(cli, format!("sees {driver} driving {t}"), t, move |s| s.driver.as_ref() == Some(&want))
    }

    pub(in crate::person) fn cli_sees_nobody_driving<'a>(&'a self, cli: &'a Cli, t: &Terminal) -> Expect<'a> {
        self.cli_status(cli, format!("sees nobody driving {t}"), t, |s| s.driver == Some(Driver::Nobody))
    }

    /// The title names everyone else ("with kai, bob").
    pub(in crate::person) fn cli_sees_members<'a>(
        &'a self,
        cli: &'a Cli,
        t: &Terminal,
        members: &[&Person],
    ) -> Expect<'a> {
        let mut want: Vec<String> = members.iter().map(|p| p.name().to_string()).collect();
        want.sort();
        let me = self.name().to_string();
        self.cli_status(cli, format!("sees {} in {t}", want.join(", ")), t, move |s| {
            let mut got = s.with.clone();
            got.push(me.clone());
            got.sort();
            got == want
        })
    }

    /// The CLI said `[terminal ended]` and exited.
    pub(in crate::person) fn cli_sees_ended<'a>(&'a self, cli: &'a Cli, t: &Terminal) -> Expect<'a> {
        self.cli_expect(cli, format!("sees {t} end"), t, |v, t| {
            v.window(t).is_some_and(|w| !w.running() && w.ended().is_some())
        })
    }

    /// A note in their title since their last step, or what a command
    /// they ran since then printed as it gave up.
    pub(in crate::person) fn cli_is_refused<'a>(&'a self, cli: &'a Cli, reason: &str) -> Expect<'a> {
        let reason = reason.to_string();
        let what = format!("is refused: {reason:?}");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let since = cli.last_step();
            let refused = |v: &cli::View| {
                v.windows.iter().any(|w| {
                    w.titles.iter().any(|(at, title)| *at >= since && title.contains(&reason))
                        || (w.opened >= since && !w.running() && w.printed().contains(&reason))
                })
            };
            if cli.wait_for(within, |v| refused(v).then_some(())).await.is_some() {
                return Ok(());
            }
            let titles: Vec<String> = cli.with(|v| {
                let titles = v.windows.iter().flat_map(|w| &w.titles);
                titles.filter(|(at, _)| *at >= since).map(|(_, t)| format!("{t:?}")).collect()
            });
            let titles = if titles.is_empty() { "none".to_string() } else { titles.join(", ") };
            Err(anyhow!(
                "expected: {self} {what}\nstill not so after {}; titles since their last step: {titles}\n{}",
                secs(within),
                cli.describe_since(since)
            ))
        })
    }

    /// `yori ls`, run again only after one of their windows on a terminal
    /// shows something new (never in a loop of its own). Each run is a new
    /// process: up to [`PROCESS_TIMEOUT`] by default.
    pub(in crate::person) fn cli_listing<'a>(&'a self, cli: &'a Cli, t: &Terminal, listed: bool) -> Expect<'a> {
        let what = match listed {
            true => format!("sees {t} listed on {} (`yori ls`)", t.machine),
            false => format!("doesn't see {t} listed on {} (`yori ls`)", t.machine),
        };
        let t = t.clone();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            self.on_machine_of(&t)?;
            let deadline = tokio::time::Instant::now() + within;
            let mut last: Option<Vec<String>> = None;
            loop {
                let seen = cli.with(|v| v.changes);
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                match cli.run(&["ls".to_string()], left).await {
                    Ok(printed) => {
                        let names = ls_names(&printed);
                        if names.contains(&t.name) == listed {
                            return Ok(());
                        }
                        last = Some(names);
                    }
                    // Out of time while `yori ls` ran: say what it last listed.
                    Err(_) if tokio::time::Instant::now() >= deadline => break,
                    Err(e) => return Err(e),
                }
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if cli.wait_for(left, |v| (v.changes != seen).then_some(())).await.is_none() {
                    break;
                }
            }
            let listing = match last {
                None => "`yori ls` hadn't finished".to_string(),
                Some(names) if names.is_empty() => "`yori ls` listed no terminals".to_string(),
                Some(names) => format!("`yori ls` listed: {}", names.join(", ")),
            };
            bail!("expected: {self} {what}\nstill not so after {}; {listing}", secs(within))
        })
        .of_a_process()
    }

    /// `yori holders`, run again until it says `text`: what it says about
    /// a terminal's cap comes from its holder a moment after the fact, and
    /// nothing on their screens changes meanwhile. Between runs they look
    /// at their windows for up to [`HOLDERS_AGAIN`] (a person reading the
    /// last answer), so it is never run in a tight loop. Each run is a new
    /// process: up to [`PROCESS_TIMEOUT`] by default.
    pub(in crate::person) fn cli_sees_in_holders<'a>(&'a self, cli: &'a Cli, text: &str) -> Expect<'a, String> {
        let what = format!("sees {text:?} in `yori holders`");
        let text = text.to_string();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let deadline = tokio::time::Instant::now() + within;
            let mut last = None;
            loop {
                let seen = cli.with(|v| v.changes);
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                match cli.run(&["holders".to_string()], left).await {
                    Ok(printed) => {
                        let read = read_holders(&printed);
                        if read.contains(&text) {
                            return Ok(read);
                        }
                        last = Some(printed);
                    }
                    Err(_) if tokio::time::Instant::now() >= deadline => break,
                    Err(e) => return Err(e),
                }
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                cli.wait_for(HOLDERS_AGAIN, |v| (v.changes != seen).then_some(())).await;
            }
            let said = last.map_or_else(|| "`yori holders` hadn't finished".to_string(), |p| format!("it said:\n{p}"));
            bail!("expected: {self} {what}\nstill not so after {}; {said}", secs(within))
        })
        .of_a_process()
    }

    pub(in crate::person) fn cli_never_saw(&self, cli: &Cli, t: &Terminal, text: &str) -> Result<()> {
        let result = self.on_machine_of(t).and_then(|()| {
            let (any, saw) = cli.with(|v| {
                let mut windows = v.windows_of(&t.name).peekable();
                let any = windows.peek().is_some();
                (any, windows.any(|w| shown(&w.log).contains(text) || w.screen.text().contains(text)))
            });
            if !any {
                bail!("{self} never had a window on {t}, so never seeing {text:?} proves nothing");
            }
            if saw {
                bail!("{self} saw {text:?} in {t}\n{}", cli.describe(&t.name));
            }
            Ok(())
        });
        self.0.steps.record_now(&self.0.name, format!("never saw {text:?} in {t}"), result)
    }

    /// No title on any of their windows on `t` ever showed someone asking.
    pub(in crate::person) fn cli_was_never_asked(&self, cli: &Cli, t: &Terminal) -> Result<()> {
        let result = self.on_machine_of(t).and_then(|()| {
            let asked = cli.with(|v| {
                v.windows_of(&t.name)
                    .flat_map(|w| &w.titles)
                    .find_map(|(_, title)| Status::parse(title).and_then(|s| s.asked_by).map(|by| (by, title.clone())))
            });
            match asked {
                Some((by, title)) => bail!("{self} was asked by {by} to hand over {t}: their title was {title:?}"),
                None => Ok(()),
            }
        });
        self.0.steps.record_now(&self.0.name, format!("was never asked to hand over {t}"), result)
    }

    /// None of their windows on `t` was ever given a clipboard read.
    pub(in crate::person) fn cli_was_never_sent_a_clipboard_read(&self, cli: &Cli, t: &Terminal) -> Result<()> {
        let result = self.on_machine_of(t).and_then(|()| {
            let (any, read) = cli.with(|v| {
                let mut windows = v.windows_of(&t.name).peekable();
                (windows.peek().is_some(), windows.find_map(|w| clipboard_read(&w.log)))
            });
            match (any, read) {
                (false, _) => bail!("{self} never had a window on {t}"),
                (true, Some(read)) => bail!("{self}'s terminal was given a clipboard read from {t}: {read:?}"),
                (true, None) => Ok(()),
            }
        });
        self.0.steps.record_now(&self.0.name, format!("was never sent a clipboard read from {t}"), result)
    }

    pub(in crate::person) fn cli_screen(&self, cli: &Cli, t: &Terminal) -> Option<String> {
        self.on_machine_of(t).ok()?;
        cli.with(|v| v.window(&t.name).map(|w| w.screen.text()))
    }

    /// Wait until `cond` holds for what their windows showed of `t`.
    fn cli_expect<'a, F>(&'a self, cli: &'a Cli, what: String, t: &Terminal, mut cond: F) -> Expect<'a>
    where
        F: FnMut(&cli::View, &str) -> bool + Send + 'static,
    {
        let t = t.clone();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            self.on_machine_of(&t)?;
            match cli.wait_for(within, |v| cond(v, &t.name).then_some(())).await {
                Some(()) => Ok(()),
                None => Err(anyhow!(
                    "expected: {self} {what}\nstill not so after {}\n{}",
                    secs(within),
                    cli.describe(&t.name)
                )),
            }
        })
    }

    /// Wait until `cond` holds for the status line in the title of their
    /// window attached to `t` (and the CLI knows who is here).
    fn cli_status<'a, F>(&'a self, cli: &'a Cli, what: String, t: &Terminal, mut cond: F) -> Expect<'a>
    where
        F: FnMut(&Status) -> bool + Send + 'static,
    {
        self.cli_expect(cli, what, t, move |v, t| {
            v.running(t).and_then(|w| w.status()).is_some_and(|s| s.driver.is_some() && cond(&s))
        })
    }
}

/// What `yori holders` printed, as `sees_in_holders` reads it: its lines
/// as it wrote them (`Cli::run` reads a line the window wrapped as one),
/// and each terminal by its name, without the `/<n>` of its address (`terminal
/// forks/1:` reads as `terminal forks:`), so a check names a terminal as
/// the story does (by its session's name).
fn read_holders(printed: &str) -> String {
    let mut out = String::with_capacity(printed.len());
    let mut rest = printed;
    while let Some(at) = rest.find("terminal ") {
        let (before, after) = rest.split_at(at + "terminal ".len());
        out.push_str(before);
        let name_end = after.find(|c: char| c == ':' || c == '/' || c.is_whitespace()).unwrap_or(after.len());
        out.push_str(&after[..name_end]);
        rest = &after[name_end..];
        if let Some(number) = rest.strip_prefix('/') {
            let digits = number.chars().take_while(char::is_ascii_digit).count();
            if digits > 0 && number[digits..].starts_with(':') {
                rest = &number[digits..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// What `yori ls` printed, by name: the first column of each line, each
/// session (`work`) and, under it, each of its terminals (`work/1`). A
/// person's terminal is the one of the session they started with its name.
fn ls_names(printed: &str) -> Vec<String> {
    printed
        .lines()
        .filter(|l| !l.starts_with("no sessions"))
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests;
