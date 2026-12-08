//! Pairing at the command line (S-031, S-032): `yori pair`
//! on one machine (`--anywhere` for one outside its networks: S-083),
//! `yori pair --nearby` or `yori pair <address>` on another, the
//! code each is asked about, and each person's answer.
//!
//! The code a person is shown is read off their screen, as they read it,
//! and compared with what the other person was shown; it is never put in
//! a step's words (the story says that a code was shown, not which).

mod across_a_relay;

use super::{Person, Program, Terminal};
use crate::Machine;
use crate::cli::{Cli, Purpose};
use crate::client::secs;
use crate::wait::{CHECK_TIMEOUT, Expect, PROCESS_TIMEOUT};
use anyhow::{Result, anyhow, bail};
use std::net::SocketAddr;

/// What a pairing window is called.
const PAIRING: &str = "pairing";

/// The question every pairing window ends with, before the answer.
const ASKED: &str = "Does the other screen show ";

/// The code a pairing window last asked about (`482 · 913`).
fn last_code(printed: &str) -> Option<String> {
    let at = printed.rfind(ASKED)?;
    let rest = &printed[at + ASKED.len()..];
    let code = rest.split('?').next()?.trim().to_string();
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    (digits.len() == 6 && code.len() == "482 · 913".len()).then_some(code)
}

impl Person {
    fn pairing_cli(&self) -> Result<&Cli> {
        self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} pairs at the yori command line: `w.person(..).cli()`"))
    }

    /// Wait until their pairing window has printed `text` (or ended).
    async fn pairing_says(&self, cli: &Cli, text: &str, within: std::time::Duration) -> Result<String> {
        let found = cli
            .wait_for(within, |v| {
                let w = v.windows.iter().rev().find(|w| w.asks(PAIRING))?;
                // As one line: what wrapped at the window's edge reads on.
                let printed = w.printed();
                let said = printed.replace('\n', "").contains(text);
                (said || !w.running()).then_some((said, printed))
            })
            .await;
        match found {
            Some((true, printed)) => Ok(printed),
            Some((false, printed)) => {
                bail!("{self}'s `yori pair` ended without saying {text:?}; it printed:\n{printed}")
            }
            None => {
                let printed = cli.asked(PAIRING).map(|(p, _)| p).unwrap_or_default();
                bail!("{self}'s `yori pair` didn't say {text:?} within {}; it printed:\n{printed}", secs(within))
            }
        }
    }

    async fn opens_pairing(&self, cli: &Cli, args: &[&str]) -> Result<()> {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        cli.begin_step();
        cli.open(&args, Purpose::Asks(PAIRING.into())).await.map(drop)
    }

    /// `yori pair` at their machine: a pairing window opens there, and
    /// waits for a machine to dial in.
    pub async fn opens_a_pairing_window(&self) -> Result<()> {
        let what = format!("opens a pairing window on {} (`yori pair`)", self.0.machine.name());
        self.step(what, async {
            let cli = self.pairing_cli()?;
            self.opens_pairing(cli, &["pair"]).await?;
            // A new process's first words.
            self.pairing_says(cli, "is waiting to be paired with", PROCESS_TIMEOUT).await.map(drop)
        })
        .await
    }

    /// `yori pair --anywhere` at their machine: a pairing window opens for
    /// a machine outside its networks, and shows the `y1:` address that
    /// machine pairs with, which is what they give its owner. The address, read
    /// off their screen.
    pub async fn opens_a_pairing_window_for_anywhere(&self) -> Result<String> {
        let what = format!("opens a pairing window on {} for anywhere (`yori pair --anywhere`)", self.0.machine.name());
        self.step(what, async {
            let cli = self.pairing_cli()?;
            self.opens_pairing(cli, &["pair", "--anywhere"]).await?;
            let shown = self.pairing_says(cli, "wherever it is, run `yori pair y1:", PROCESS_TIMEOUT).await?;
            // As one line: the address is longer than the window is wide.
            let printed = shown.replace('\n', "");
            let address = printed.split("run `yori pair ").nth(1).and_then(|rest| rest.split('`').next());
            match address {
                Some(address) if address.contains('@') => Ok(address.to_string()),
                _ => bail!("{self}'s `yori pair --anywhere` showed no whole `y1:` address; it printed:\n{shown}"),
            }
        })
        .await
    }

    /// They close their pairing window (Ctrl-C) before anyone pairs: it
    /// ends, and nothing is open on their machine for pairing.
    pub async fn closes_the_pairing_window(&self) -> Result<()> {
        self.step("closes their pairing window (Ctrl-C)".into(), async {
            let cli = self.pairing_cli()?;
            cli.answer(PAIRING, "\x03")?;
            let window = |v: &crate::cli::View| v.windows.iter().rev().find(|w| w.asks(PAIRING))?.exited.clone();
            match cli.wait_for(PROCESS_TIMEOUT, window).await {
                Some(_) => Ok(()),
                None => bail!("{self}'s `yori pair` didn't end within {}", secs(PROCESS_TIMEOUT)),
            }
        })
        .await
    }

    /// `yori pair <address>` at their machine, with the `y1:` address
    /// `name`'s owner gave them: it goes through that machine's relay.
    pub async fn pairs_at_the_y1_address(&self, name: &str, address: &str) -> Result<()> {
        let what = format!("pairs with {name} at the `y1:` address they were given for it (`yori pair y1:…`)");
        self.step(what, async {
            if !address.starts_with("y1:") {
                bail!("{address:?} isn't a `y1:` address");
            }
            self.opens_pairing(self.pairing_cli()?, &["pair", address]).await
        })
        .await
    }

    /// Their `yori pair` ended without pairing, saying `reason` (part of it).
    pub fn is_told_it_couldnt_pair<'a>(&'a self, reason: &'a str) -> Expect<'a> {
        let what = format!("is told it couldn't pair: {reason}");
        Expect::new(self.0.steps.clone(), &self.0.name, what, move |within| async move {
            self.pairing_says(self.pairing_cli()?, reason, within).await.map(drop)
        })
        .of_a_process()
    }

    /// `yori pair --nearby` at their machine: `machine` is listed among the
    /// machines nearby, by its name and its key's fingerprint, and they
    /// pick it by its number.
    pub async fn pairs_with_nearby(&self, machine: &Machine) -> Result<()> {
        let what = format!("looks for machines nearby (`yori pair --nearby`) and picks {}", machine.name());
        self.step(what, async {
            let cli = self.pairing_cli()?;
            self.opens_pairing(cli, &["pair", "--nearby"]).await?;
            self.pairing_says(cli, "Pair with which?", PROCESS_TIMEOUT).await?;
            let printed = cli.asked(PAIRING).map(|(p, _)| p).unwrap_or_default();
            let fingerprint = machine.device_key()?.public().fingerprint().to_string();
            let line = printed
                .lines()
                .find(|l| l.contains(&format!(" {} ", machine.name())) && l.contains(&fingerprint))
                .ok_or_else(|| {
                    anyhow!("{} isn't listed nearby; `yori pair --nearby` printed:\n{printed}", machine.name())
                })?;
            let number = line.split_whitespace().next().unwrap_or_default();
            if number.parse::<usize>().is_err() {
                bail!("{} is listed without a number: {line:?}", machine.name());
            }
            cli.answer(PAIRING, &format!("{number}\r")).map(drop)
        })
        .await
    }

    /// `yori pair <address>` at their machine: they pair with whatever
    /// answers at `address`, an address they were given for `name`.
    pub async fn pairs_at(&self, name: &str, address: SocketAddr) -> Result<()> {
        let what = format!("pairs with {name} at the address they were given for it (`yori pair {address}`)");
        self.step(what, async {
            if !address.ip().is_loopback() {
                bail!("a scenario dials loopback only, not {address}");
            }
            let cli = self.pairing_cli()?;
            self.opens_pairing(cli, &["pair", &address.to_string()]).await
        })
        .await
    }

    /// Their pairing window shows a code and asks whether the other screen
    /// shows the same (and says first what pairing lets in).
    pub async fn is_asked_whether_the_codes_match(&self) -> Result<()> {
        self.step("is shown a code and asked whether the other screen shows the same".into(), async {
            let cli = self.pairing_cli()?;
            let shown = self.pairing_says(cli, "[y/N]", CHECK_TIMEOUT).await?;
            let printed = shown.replace('\n', "");
            if last_code(&printed).is_none() {
                bail!("{self}'s `yori pair` asked without a six-digit code; it printed:\n{shown}");
            }
            if !printed.contains("as its owner") && !printed.contains("as an owner of this machine") {
                bail!("{self} wasn't told what pairing lets in before being asked; it printed:\n{shown}");
            }
            Ok(())
        })
        .await
    }

    /// The code their pairing window last showed (`482 · 913`).
    pub fn code_shown(&self) -> Result<String> {
        let cli = self.pairing_cli()?;
        let (printed, _) = cli.asked(PAIRING).ok_or_else(|| anyhow!("{self} has no pairing window"))?;
        let printed = printed.replace('\n', "");
        last_code(&printed).ok_or_else(|| anyhow!("{self} was shown no code; their `yori pair` printed:\n{printed}"))
    }

    /// They and `other` were shown the same code. Checks at once.
    pub fn was_shown_the_same_code_as(&self, other: &Person) -> Result<()> {
        let result = (|| {
            let (mine, theirs) = (self.code_shown()?, other.code_shown()?);
            if mine != theirs {
                bail!("{self} and {other} were shown different codes");
            }
            Ok(())
        })();
        self.0.steps.record_now(&self.0.name, format!("was shown the same code as {other}"), result)
    }

    /// They and `other` were shown different codes: someone was in the
    /// middle. Checks at once.
    pub fn was_shown_another_code_than(&self, other: &Person) -> Result<()> {
        let result = (|| {
            let (mine, theirs) = (self.code_shown()?, other.code_shown()?);
            if mine == theirs {
                bail!("{self} and {other} were shown the same code");
            }
            Ok(())
        })();
        self.0.steps.record_now(&self.0.name, format!("was shown another code than {other}"), result)
    }

    /// They answer that the other screen shows the same code (`y`).
    pub async fn says_the_codes_match(&self) -> Result<()> {
        self.step("says the other screen shows the same code (y)".into(), async {
            self.pairing_cli()?.answer(PAIRING, "y\r").map(drop)
        })
        .await
    }

    /// They answer that it doesn't (`n`).
    pub async fn says_the_codes_differ(&self) -> Result<()> {
        self.step("says the other screen shows another code (n)".into(), async {
            self.pairing_cli()?.answer(PAIRING, "n\r").map(drop)
        })
        .await
    }

    /// Their pairing window says it paired with the machine called `name`.
    pub fn is_told_it_paired_with(&self, name: &str) -> Expect<'_> {
        let text = format!("paired with {name} (");
        Expect::new(
            self.0.steps.clone(),
            &self.0.name,
            format!("is told it paired with {name}"),
            move |within| async move { self.pairing_says(self.pairing_cli()?, &text, within).await.map(drop) },
        )
    }

    /// Their pairing window says the codes didn't match, and nothing was paired.
    pub fn is_told_nothing_was_paired(&self) -> Expect<'_> {
        let what = "is told the codes didn't match and nothing was paired".to_string();
        Expect::new(self.0.steps.clone(), &self.0.name, what, move |within| async move {
            let told = "the codes didn't match: nothing was paired";
            self.pairing_says(self.pairing_cli()?, told, within).await.map(drop)
        })
    }

    /// At the command line, start a terminal on `machine`, another machine
    /// this one dials (`yori new --on <machine> -- <program>`), which
    /// attaches them to it. It is in a session named after that machine's
    /// home (the folder they're in means nothing there).
    pub async fn starts_on(&self, machine: &Machine, program: Program) -> Result<Terminal> {
        let what = format!(
            "starts a terminal on {} running {} (`yori new --on {}`)",
            machine.name(),
            program.describe(),
            machine.name()
        );
        self.step(what, async {
            let cli = self.pairing_cli()?;
            let session = machine.home().file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            let t = Terminal {
                machine: machine.name().into(),
                session: session.clone(),
                name: format!("{session} on {}", machine.name()),
                address: format!("{session}/1"),
            };
            let mut args = vec!["new".to_string(), "--on".into(), machine.name().into()];
            if let Some(argv) = program.argv(machine.home()) {
                args.push("--".into());
                args.extend(argv);
            }
            cli.begin_step();
            self.open_attached(cli, &t, &args, None).await?;
            Ok(t)
        })
        .await
    }
}

impl Person {
    /// At the command line, have this home dial `machine` from now on
    /// (`yori machines add`), at the address the run's `link` gives it: a
    /// machine that already trusts this one, as pairing would leave them.
    pub async fn dials(&self, machine: &Machine, link: &crate::Link) -> Result<()> {
        let what = format!("has {} dial {} from now on (`yori machines add`)", self.0.at.name(), machine.name());
        self.step(what, async {
            let cli = self.pairing_cli()?;
            if machine.learns_its_endpoint().await?.is_none() {
                bail!("{} doesn't listen for other machines (its `yori net` says so)", machine.name());
            }
            let at = link.address_of(machine)?;
            let key = machine.device_key()?.public().to_string();
            let args =
                ["machines".to_string(), "add".into(), machine.name().into(), at.to_string(), "--key".into(), key];
            cli.begin_step();
            let window = cli.open(&args, Purpose::Command).await?;
            // A command run to its end.
            let printed = cli
                .wait_for(PROCESS_TIMEOUT, |v| {
                    let w = &v.windows[window];
                    (!w.running()).then(|| w.printed())
                })
                .await;
            match printed {
                Some(p) if p.contains("this home dials") => Ok(()),
                Some(p) => bail!("{self}'s `yori machines add` said:\n{p}"),
                None => bail!("{self}'s `yori machines add` didn't end within {}", secs(PROCESS_TIMEOUT)),
            }
        })
        .await
    }

    /// At the command line, attach `t` on `machine`, another machine this
    /// one dials (`yori attach --on <machine> <session>`): a connection of
    /// its own, with this home's key.
    pub async fn peeks_at(&self, machine: &Machine, t: &Terminal) -> Result<()> {
        let what = format!("attaches to {t} (`yori attach --on {} {}`)", machine.name(), t.session);
        self.step(what, async {
            let cli = self.pairing_cli()?;
            if cli.with(|v| v.running(&t.name).is_some()) {
                bail!("{self} already has a window attached to {t}");
            }
            let args = ["attach".to_string(), "--on".into(), machine.name().into(), t.session.clone()];
            cli.begin_step();
            self.open_attached(cli, t, &args, None).await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_asked_about_is_read_as_shown() {
        let printed = "studio (4f2c…a91e) will let this machine in as its owner: it can run anything there as \
                       matt.\nDoes the other screen show 482 · 913? [y/N] y\nwaiting";
        assert_eq!(last_code(printed).as_deref(), Some("482 · 913"));
        assert_eq!(last_code("Does the other screen show 48 · 913? [y/N]"), None);
        assert_eq!(last_code("nothing asked"), None);
    }
}
