//! Across a relay, at the command line (S-083): turning
//! the relay on for a machine paired from the LAN (`yori machines
//! relay`), and inviting someone outside the machine's networks (`yori
//! invite --anywhere`), who joins with the line they are given (`yori
//! join <code> --at y1:…`), and a window that reaches its machine again
//! once the relay is back. (Pairing by a `y1:` address is with the rest
//! of pairing, the module above.)

use crate::Machine;
use crate::cli::{Cli, Purpose};
use crate::person::invites::digits_after;
use crate::person::{Person, Terminal};
use crate::wait::{CHECK_TIMEOUT, PROCESS_TIMEOUT};
use anyhow::{Result, anyhow, bail};

/// How long a window may take to reach its machine again once the path
/// to it is back: its connection is given up after the idle timeout
/// (12 s on a run's timers), then dialed again.
const RECONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(40);

/// What `yori invite` prints before the line the joiner runs.
const THEY_RUN: &str = "They run: ";

/// An invite for someone outside the inviting machine's networks, as its
/// maker's `yori invite --anywhere` window shows it.
pub struct AnywhereInvite {
    /// The line the joiner runs: `yori join <code> --at y1:…`.
    line: String,
    /// The inviter's window, which asks about each join.
    window: usize,
    session: String,
}

impl Person {
    fn relay_cli(&self) -> Result<&Cli> {
        self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} does this at the yori command line: `w.person(..).cli()`"))
    }

    /// `yori machines relay <machine> on` (or `off`) at their machine:
    /// `machine` is asked to let this home in through its relay, and this
    /// home dials it through the relay from then on (or no longer).
    pub async fn turns_the_relay(&self, machine: &Machine, on: bool) -> Result<()> {
        let state = if on { "on" } else { "off" };
        let what = format!(
            "turns the relay {state} for {} (`yori machines relay {} {state}`)",
            machine.name(),
            machine.name()
        );
        self.step(what, async {
            let cli = self.relay_cli()?;
            cli.begin_step();
            let args = ["machines", "relay", machine.name(), state].map(str::to_string);
            let printed = cli.run(&args, PROCESS_TIMEOUT).await?;
            let said = if on { "is dialed through its relay" } else { "is dialed only at its addresses" };
            if !printed.replace('\n', "").contains(said) {
                bail!("{self}'s `yori machines relay` said:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    /// `yori machines relay <machine> off` at their machine, refused by
    /// `machine` saying `why` (part of it): nothing changes at either end.
    pub async fn is_refused_turning_the_relay_off(&self, machine: &Machine, why: &str) -> Result<()> {
        let what = format!("tries to turn the relay off for {} and is told: {why}", machine.name());
        self.step(what, async {
            let cli = self.relay_cli()?;
            cli.begin_step();
            let args = ["machines", "relay", machine.name(), "off"].map(str::to_string);
            let printed = cli.run(&args, PROCESS_TIMEOUT).await?;
            if !printed.replace('\n', "").contains(why) {
                bail!("{self}'s `yori machines relay … off` said:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    /// `yori invite <session> --anywhere` at their machine: an invite to
    /// `t`'s session, as a viewer, for someone outside its networks. The
    /// line they are to run names the machine's `y1:` address.
    pub async fn invites_from_anywhere(&self, t: &Terminal) -> Result<AnywhereInvite> {
        let what = format!("invites someone anywhere to {} (`yori invite {} --anywhere`)", t.session, t.session);
        self.step(what, async {
            let cli = self.relay_cli()?;
            cli.begin_step();
            let args = ["invite", t.session.as_str(), "--anywhere"].map(str::to_string);
            let window = cli.open(&args, Purpose::Command).await?;
            // A new process's first words; the line is wider than the window.
            let line = cli.wait_for(PROCESS_TIMEOUT, |v| join_line(&v.windows[window].printed())).await;
            let Some(line) = line else {
                bail!(
                    "{self}'s `yori invite --anywhere` showed no line to run\n{}",
                    cli.with(|v| v.windows[window].printed())
                )
            };
            Ok(AnywhereInvite { line, window, session: t.session.clone() })
        })
        .await
    }

    /// Their `yori invite --anywhere` window asks about `joiner`, whose
    /// screen shows `shown`: yes, when theirs shows the same six digits.
    async fn lets_in_from_anywhere(&self, invite: &AnywhereInvite, joiner: &str, shown: &str) -> Result<()> {
        let cli = self.relay_cli()?;
        let about = format!("{joiner} (");
        let asked = cli
            .wait_for(CHECK_TIMEOUT, |v| {
                let printed = v.windows[invite.window].printed();
                printed.contains(&about).then(|| digits_after(&printed, "does their screen show ")).flatten()
            })
            .await;
        match asked {
            Some(digits) if digits == shown => cli.press_window(invite.window, "y\r"),
            Some(_) => bail!("{self}'s screen and {joiner}'s showed different codes"),
            None => bail!("{self}'s `yori invite` didn't ask about {joiner}"),
        }
    }

    /// At their own machine, run the line `invite` gave (`yori join <code>
    /// --at y1:…`), which reaches `inviter`'s machine through its relay;
    /// both compare the six digits and say yes, and they are told they
    /// joined.
    pub async fn joins_from_anywhere(&self, invite: &AnywhereInvite, inviter: &Person) -> Result<()> {
        let what = format!("joins {} with the line {inviter} gave them (`yori join … --at y1:…`)", invite.session);
        self.step(what, async {
            let mine = self.relay_cli()?;
            let mut args: Vec<String> = invite.line.split_whitespace().skip(1).map(str::to_string).collect();
            args.extend(["--name".to_string(), self.0.name.clone()]);
            mine.begin_step();
            let window = mine.open(&args, Purpose::Command).await?;
            let asks = "does the screen of whoever invited you show ";
            let shown = mine.wait_for(PROCESS_TIMEOUT, |v| digits_after(&v.windows[window].printed(), asks)).await;
            let Some(shown) = shown else {
                bail!("{self}'s `yori join` showed no code to compare\n{}", mine.with(|v| v.windows[window].printed()))
            };
            mine.press_window(window, "y\r")?;
            inviter.lets_in_from_anywhere(invite, &self.0.name, &shown).await?;
            let joined = format!("joined {} on ", invite.session);
            let told = mine
                .wait_for(PROCESS_TIMEOUT, |v| {
                    v.windows[window].printed().replace('\n', "").contains(&joined).then_some(())
                })
                .await;
            if told.is_none() {
                bail!("{self} wasn't told they joined\n{}", mine.with(|v| v.windows[window].printed()));
            }
            Ok(())
        })
        .await
    }
}

impl Person {
    /// Their window on `t` said it wasn't connected to its machine, and
    /// then showed the terminal again: it reached the machine again by
    /// itself, on a new connection.
    pub async fn sees_their_window_reconnect(&self, t: &Terminal) -> Result<()> {
        let what = format!("sees their window say it isn't connected to {}, then show {t} again", t.machine);
        self.step(what, async {
            let cli = self.relay_cli()?;
            let again = cli
                .wait_for(RECONNECT_TIMEOUT, |v| {
                    let window = v.running(&t.name)?;
                    let lost = window.titles.iter().rposition(|(_, title)| title.contains("reconnecting"))?;
                    // Shown again: a title since that says nothing of it.
                    window.titles[lost..]
                        .iter()
                        .any(|(_, title)| !title.is_empty() && !title.contains("reconnecting"))
                        .then_some(())
                })
                .await;
            match again {
                Some(()) => Ok(()),
                None => bail!(
                    "{self}'s window didn't reconnect within {} s\n{}",
                    RECONNECT_TIMEOUT.as_secs(),
                    cli.describe(&t.name)
                ),
            }
        })
        .await
    }
}

impl Person {
    /// Their window on `t` says it isn't connected to its machine: the
    /// connection it was on ended, and it is trying to reach it again.
    pub async fn sees_their_window_say_it_isnt_connected(&self, t: &Terminal) -> Result<()> {
        let what = format!("sees their window say it isn't connected to {}", t.machine);
        self.step(what, async {
            let cli = self.relay_cli()?;
            let said = |window: &crate::cli::Window| {
                window.titles.last().is_some_and(|(_, title)| title.contains("reconnecting")).then_some(())
            };
            match cli.wait_for(RECONNECT_TIMEOUT, |v| v.running(&t.name).and_then(said)).await {
                Some(()) => Ok(()),
                None => bail!(
                    "{self}'s window didn't say it was reconnecting within {} s\n{}",
                    RECONNECT_TIMEOUT.as_secs(),
                    cli.describe(&t.name)
                ),
            }
        })
        .await
    }

    /// `text` is on their screen of `t` once, and only once: what they
    /// typed arrived once. Checks at once: put it after a check that
    /// something they typed later arrived.
    pub async fn sees_just_once(&self, t: &Terminal, text: &str) -> Result<()> {
        let what = format!("sees {text:?} just once in {t}");
        self.step(what, async {
            let screen = self.screen(t).unwrap_or_default();
            match screen.matches(text).count() {
                1 => Ok(()),
                n => bail!("{self} sees {text:?} {n} times in {t}:\n{screen}"),
            }
        })
        .await
    }

    /// Their window on `t` has never said it wasn't connected to its
    /// machine: it is on the connection it attached on.
    pub async fn sees_their_window_never_reconnect(&self, t: &Terminal) -> Result<()> {
        let what = format!("sees their window on {t} never say it isn't connected to {}", t.machine);
        self.step(what, async {
            let cli = self.relay_cli()?;
            let said =
                |window: &crate::cli::Window| window.titles.iter().any(|(_, title)| title.contains("reconnecting"));
            match cli.with(|v| v.running(&t.name).map(said)) {
                Some(false) => Ok(()),
                Some(true) => bail!("{self}'s window said it was reconnecting\n{}", cli.describe(&t.name)),
                None => bail!("{self} has no window on {t} open\n{}", cli.describe(&t.name)),
            }
        })
        .await
    }
}

/// The `yori join … --at y1:…` line a `yori invite --anywhere` window
/// printed, whole (the window wraps it).
fn join_line(printed: &str) -> Option<String> {
    let rest = printed.split(THEY_RUN).nth(1)?;
    // Its end: what is printed next is in brackets.
    let line = rest.split('(').next()?.replace('\n', "");
    let line = line.trim();
    (line.starts_with("yori join ") && line.contains("--at y1:") && line.contains('#')).then(|| line.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_to_run_is_read_whole_however_the_window_wrapped_it() {
        let printed = "    otter-lamp-49-river\n\nThey run: yori join otter-lamp-49-river --at y1:abc@127.0.0.1:44\n\
                       33#sha256:0f0f\n(from anywhere: it reaches this machine through its relay).";
        assert_eq!(
            join_line(printed).as_deref(),
            Some("yori join otter-lamp-49-river --at y1:abc@127.0.0.1:4433#sha256:0f0f")
        );
        assert_eq!(
            join_line("They run: yori join otter-lamp-49-river --at studio\n(or another"),
            None,
            "not a y1: address"
        );
        assert_eq!(join_line("nothing yet"), None);
    }
}
