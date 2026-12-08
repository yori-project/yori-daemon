//! The plan `yori connect` shows and asks about before anything on a server
//! changes: installing, updating or removing yori there.

use super::{CONNECT_WAIT, PLAN};
use crate::Server;
use crate::person::Person;
use anyhow::{Result, bail};

impl Person {
    /// The plan to install on `server`, before anything there changes:
    /// where the binary goes and how big it is, the daemon started, and
    /// that studio will let this machine in as its owner. Then `[y/N]`.
    pub async fn is_shown_the_plan_to_install_on(&self, server: &Server) -> Result<()> {
        let what = format!("is shown what will be installed on {} and where, and asked", server.name());
        self.step(what, async {
            let plan = self.plan().await?;
            for part in [
                "no yori there yet",
                "no root, never sudo",
                "over ssh to ~/.local/bin/yori",
                " MB, SHA-256 ",
                "start its daemon",
                &format!("{} will let this machine", server.name()),
                "in as its owner",
                &format!("record it here as {}", server.name()),
            ] {
                if !plan.contains(part) {
                    bail!("the plan doesn't say {part:?}:\n{plan}");
                }
            }
            Ok(())
        })
        .await
    }

    /// The plan to update `server`: the new build in place of the one
    /// there, and `yori restart`, keeping every terminal.
    pub async fn is_shown_the_plan_to_update(&self, server: &Server) -> Result<()> {
        let what = format!("is shown that {} will be updated, keeping its terminals, and asked", server.name());
        self.step(what, async {
            let plan = self.plan().await?;
            for part in [
                "its daemon running with 1 terminal",
                "put it in place of ~/.local/bin/yori",
                "`yori restart`",
                "keeping every terminal",
            ] {
                if !plan.contains(part) {
                    bail!("the plan doesn't say {part:?}:\n{plan}");
                }
            }
            Ok(())
        })
        .await
    }

    /// Removing it says first which terminals end, and what goes.
    pub async fn is_shown_what_removing_ends(&self, terminals: &[&str]) -> Result<()> {
        let what = format!("is shown that removing it ends {} and removes ~/.yori, and asked", terminals.join(", "));
        self.step(what, async {
            let plan = self.plan().await?;
            let mut parts =
                vec!["end every terminal there".to_string(), "~/.yori".into(), "stop dialing it here".into()];
            parts.extend(terminals.iter().map(|t| t.to_string()));
            for part in parts {
                if !plan.contains(&part) {
                    bail!("the plan doesn't say {part:?}:\n{plan}");
                }
            }
            Ok(())
        })
        .await
    }

    /// What their latest `yori connect` window shows once it asks about its
    /// plan (what it found there, then the plan), read as one line.
    async fn plan(&self) -> Result<String> {
        let printed = self.connect_says(PLAN, None, CONNECT_WAIT).await?.replace('\n', "");
        if !printed.contains("This will, on") {
            bail!("no plan was shown:\n{printed}");
        }
        Ok(printed)
    }

    /// They say yes to it (`y`).
    pub async fn confirms_the_plan(&self) -> Result<()> {
        self.step("says yes (y)".into(), self.types_an_answer("y")).await
    }
}
