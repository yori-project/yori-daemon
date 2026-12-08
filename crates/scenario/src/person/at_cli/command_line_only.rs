//! Steps only the command line has: a window that ends by itself, `yori
//! machines` and renaming there, and `yori history`.

use crate::Machine;
use crate::cli::{self};
use crate::client::secs;
use crate::person::{Person, Terminal};
use crate::wait::{Expect, PROCESS_TIMEOUT};
use anyhow::{Result, anyhow, bail};

// A CLI person's own steps, for what only the command line shows.
impl Person {
    /// Their window on `t` (on another machine) ends by itself, its last
    /// words saying `text`: it doesn't go on dialing that machine. A process
    /// exiting: up to [`PROCESS_TIMEOUT`] by default.
    pub fn sees_the_window_end_saying(&self, t: &Terminal, text: &str) -> Expect<'_> {
        let (t, text) = (t.clone(), text.to_string());
        let what = format!("sees their window on {t} end, saying {text:?}");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let cli = self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} isn't at the yori command line"))?;
            let ended = |v: &cli::View| v.window(&t.name).is_some_and(|w| !w.running() && w.printed().contains(&text));
            match cli.wait_for(within, |v| ended(v).then_some(())).await {
                Some(()) => Ok(()),
                None => Err(anyhow!(
                    "expected: {self} {what}\nstill not so after {}\n{}",
                    secs(within),
                    cli.describe(&t.name)
                )),
            }
        })
        .of_a_process()
    }

    /// `yori machines`, on the machine they're at, lists `machine` saying
    /// `text` of it (its line: name, fingerprint, addresses, what it gives,
    /// its state).
    pub async fn sees_machines_list(&self, machine: &Machine, text: &str) -> Result<()> {
        let what = format!("runs `yori machines` and sees {} listed as {text:?}", machine.name());
        self.step(what, async {
            let cli = self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} isn't at the yori command line"))?;
            cli.begin_step();
            // Within the check's 3 s per machine, and starting the command.
            let printed = cli.run(&["machines".to_string()], PROCESS_TIMEOUT).await?;
            // Its 80-column window wraps each machine's line: read as one.
            let flat = printed.replace('\n', "");
            if !printed.lines().any(|l| l.starts_with(&format!("{} ", machine.name()))) {
                bail!("`yori machines` didn't list {}:\n{printed}", machine.name());
            }
            if !flat.contains(text) {
                bail!("`yori machines` listed {} otherwise:\n{printed}", machine.name());
            }
            Ok(())
        })
        .await
    }

    /// They run `yori machines name <who> <name>` on the machine they're
    /// at, and it says it's done (a rename made elsewhere).
    pub async fn renames_at_the_command_line(&self, who: &str, name: &str) -> Result<()> {
        let what = format!("runs `yori machines name {who} {name}`");
        self.step(what, async {
            let cli = self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} isn't at the yori command line"))?;
            cli.begin_step();
            let args = ["machines".to_string(), "name".into(), who.into(), name.into()];
            let printed = cli.run(&args, PROCESS_TIMEOUT).await?;
            if printed.contains("yori:") {
                bail!("`yori machines name {who} {name}` was refused:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    /// `yori machines --json`, on the machine they're at, lists `machine`
    /// (by its fingerprint, whatever it is called here) as `check` wants,
    /// `what` saying how; with `None`, it doesn't list it at all.
    pub async fn sees_in_the_machines_list(
        &self,
        machine: &Machine,
        what: &str,
        check: impl Fn(Option<&serde_json::Value>) -> bool,
    ) -> Result<()> {
        let what = format!("runs `yori machines --json` and sees {} {what}", machine.name());
        let fingerprint = machine.device_key()?.public().fingerprint().hex();
        self.step(what, async {
            let cli = self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} isn't at the yori command line"))?;
            cli.begin_step();
            let printed = cli.run(&["machines".to_string(), "--json".into()], PROCESS_TIMEOUT).await?;
            // Its 80-column window wraps the line: read as one.
            let flat = printed.replace(['\n', '\r'], "");
            let start = flat.find('[').ok_or_else(|| anyhow!("`yori machines --json` printed no list:\n{printed}"))?;
            let list: serde_json::Value = serde_json::from_str(flat[start..].trim())
                .map_err(|e| anyhow!("`yori machines --json` printed {printed:?}: {e}"))?;
            let entry = list.as_array().and_then(|l| l.iter().find(|m| m["fingerprint"] == fingerprint));
            if !check(entry) {
                bail!("`yori machines --json` listed {}", list);
            }
            Ok(())
        })
        .await
    }
}

impl Person {
    /// They run `yori history <session> --on <machine> --json` (the export)
    /// where they are: every entry, oldest first, one object each.
    pub async fn reads_the_history(&self, machine: &Machine, t: &Terminal) -> Result<Vec<serde_json::Value>> {
        let what = format!("runs `yori history {} --on {} --json`", t.session, machine.name());
        self.step(what, async {
            let printed = self.history_of(machine, t, true).await?;
            // Its 80-column window wraps the lines: read as one stream of
            // objects (nothing in them is a line break).
            let flat = printed.replace(['\n', '\r'], "");
            let start = flat.find('{').unwrap_or(flat.len());
            serde_json::Deserializer::from_str(&flat[start..])
                .into_iter::<serde_json::Value>()
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| anyhow!("`yori history --json` printed {printed:?}: {e}"))
        })
        .await
    }

    /// They run `yori history <session> --on <machine>`, and are refused,
    /// saying `text` (as for a session they may not see).
    pub async fn is_refused_the_history(&self, machine: &Machine, t: &Terminal, text: &str) -> Result<()> {
        let what = format!("runs `yori history {} --on {}` and is refused: {text:?}", t.session, machine.name());
        self.step(what, async {
            let printed = self.history_of(machine, t, false).await?;
            let flat = printed.replace(['\n', '\r'], "");
            if !flat.contains(text) {
                bail!("`yori history` wasn't refused so:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    async fn history_of(&self, machine: &Machine, t: &Terminal, json: bool) -> Result<String> {
        let cli = self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} isn't at the yori command line"))?;
        cli.begin_step();
        let mut args = vec!["history".to_string(), t.session.clone(), "--on".into(), machine.name().to_string()];
        if json {
            args.push("--json".into());
        }
        // It dials the machine first: as long as a check of it may take.
        cli.run(&args, HISTORY_TIMEOUT).await
    }
}

/// How long `yori history --on` has: it dials the machine, then reads.
const HISTORY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
