//! Refusals and listings as a person sees them: why they were refused, and
//! whether a terminal is listed (`yori ls`, `yori holders`).

use crate::client::{self};
use crate::person::{Person, Terminal};
use crate::wait::Expect;
use anyhow::{anyhow, bail};
use std::sync::atomic::Ordering;

impl Person {
    /// Their last step was refused with a message containing `reason`.
    pub fn is_refused(&self, reason: &str) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_is_refused(cli, reason);
        }
        let reason = reason.to_string();
        let what = format!("is refused: {reason:?}");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let mark = self.0.last_step.load(Ordering::Relaxed);
            let c = self.protocol()?;
            let found = c.wait_for(within, |v| v.errors_since(mark).any(|e| e.contains(&reason)).then_some(())).await;
            match found {
                Some(()) => Ok(()),
                None => {
                    let errors: Vec<String> = c.with(|v| v.errors_since(mark).map(|e| format!("{e:?}")).collect());
                    let errors = if errors.is_empty() { "none".to_string() } else { errors.join(", ") };
                    Err(anyhow!(
                        "expected: {self} {what}\nstill not so after {}; errors since their last step: {errors}",
                        client::secs(within)
                    ))
                }
            }
        })
    }

    /// `t` is in the list of terminals they get from its machine.
    pub fn sees_terminal_listed(&self, t: &Terminal) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_listing(cli, t, true);
        }
        self.listing(format!("sees {t} listed on {}", t.machine), t.clone(), true)
    }

    /// `yori holders` on their machine says `text` (at the command line
    /// only; lines its window wrapped are read joined, and a terminal's
    /// address as its name: `terminal forks/1:` is `terminal forks:`);
    /// returns all it said, read so. A holder tells the daemon a terminal hit
    /// its cap a moment after it did, so they run it again until it says so.
    pub fn sees_in_holders(&self, text: &str) -> Expect<'_, String> {
        if let Some(cli) = &self.0.cli {
            return self.cli_sees_in_holders(cli, text);
        }
        let what = format!("sees {text:?} in `yori holders`");
        Expect::new(self.0.steps.clone(), &self.0.name, what, move |_| async move {
            bail!("{self} speaks the protocol: `yori holders` is for a person at the command line")
        })
    }

    /// `t` isn't (or is no longer) in the list of terminals.
    pub fn sees_terminal_not_listed(&self, t: &Terminal) -> Expect<'_> {
        if let Some(cli) = &self.0.cli {
            return self.cli_listing(cli, t, false);
        }
        self.listing(format!("doesn't see {t} listed on {}", t.machine), t.clone(), false)
    }

    /// Ask for the list until it agrees with `listed`, asking again only
    /// after something else has happened in the terminal they're attached to.
    /// A failure says how many times the list was read: once, and once for
    /// each change, never in a loop of its own.
    fn listing(&self, what: String, t: Terminal, listed: bool) -> Expect<'_> {
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.client_for(&t)?;
            self.0.machine.grant(&c, &t.session)?;
            let mut reads = 0;
            let agrees = |list: &[_]| {
                reads += 1;
                client::listed(list, &t.address) == listed
            };
            let (last, agreed) = c.list_until(within, agrees).await?;
            if agreed {
                return Ok(());
            }
            let names = client::names(&last);
            let names = if names.is_empty() { "no terminals".to_string() } else { names.join(", ") };
            bail!(
                "expected: {self} {what}\nstill not so after {}, having read the list {reads} times; the last list was: {names}",
                client::secs(within)
            )
        })
    }
}
