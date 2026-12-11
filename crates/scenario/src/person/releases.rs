//! What people are told of new releases: the latest signed
//! release a machine's daemon tells its owners, at a protocol client and
//! at the command line (`yori --version`).

use super::Person;
use crate::machine::Machine;
use crate::wait::{CHECK_TIMEOUT, PROCESS_TIMEOUT};
use anyhow::{Result, anyhow, bail};

impl Person {
    /// Their machine's daemon tells them (`Release`) that the newest
    /// signed release is `version`, or with `None` that it knows of none,
    /// within one of its checks.
    pub async fn is_told_the_latest_release(&self, version: Option<&str>) -> Result<()> {
        let what = match version {
            Some(v) => format!("is told the latest release is {v}"),
            None => "is told no release is known yet".to_string(),
        };
        let want = Some(version.map(str::to_string));
        self.step(what, async {
            let c = self.protocol()?;
            let within = yori_proto::timers::get().release_check + CHECK_TIMEOUT;
            match c.wait_for(within, |v| (v.release == want).then_some(())).await {
                Some(()) => Ok(()),
                None => bail!("{self} was told {:?} instead", c.with(|v| v.release.clone())),
            }
        })
        .await
    }

    /// The latest release their machine's daemon told them last is still
    /// `version`. Checks at once: put it after something the daemon would
    /// have told them of another before.
    pub fn still_knows_the_latest_release_as(&self, version: &str) -> Result<()> {
        let result = self.protocol().and_then(|c| match c.with(|v| v.release.clone()) {
            Some(Some(told)) if told == version => Ok(()),
            other => bail!("{self} was told {other:?} last"),
        });
        self.0.steps.record_now(&self.0.name, format!("still knows the latest release as {version}"), result)
    }

    /// Their machine's daemon has told them nothing of any release, not
    /// even that it knows of none. Checks at once: put it after a
    /// positive check that something later reached them.
    pub fn was_told_of_no_release(&self) -> Result<()> {
        let result = self.protocol().and_then(|c| match c.with(|v| v.release.clone()) {
            None => Ok(()),
            Some(told) => bail!("{self} was told the latest release is {told:?}"),
        });
        self.0.steps.record_now(&self.0.name, "was told nothing of any release".to_string(), result)
    }

    /// `yori --version`, on the machine they're at, says `text` after the
    /// version.
    pub async fn sees_yori_version_say(&self, text: &str) -> Result<()> {
        let what = format!("runs `yori --version` and sees {text:?}");
        self.step(what, async {
            let printed = self.yori_version().await?;
            if !printed.starts_with("yori ") || !printed.replace('\n', "").contains(text) {
                bail!("`yori --version` said otherwise:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    /// `yori --version`, on the machine they're at, says the version and
    /// nothing of a release being out: whatever else it says of itself
    /// (its build, from 0.1.3 on), no line says a release is out.
    pub async fn sees_yori_version_say_no_release_is_out(&self) -> Result<()> {
        let what = "runs `yori --version` and sees no release said to be out".to_string();
        self.step(what, async {
            let printed = self.yori_version().await?;
            if !printed.starts_with("yori ") || printed.lines().any(says_a_release_is_out) {
                bail!("`yori --version` said otherwise:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    /// What `yori --version` prints at their command line.
    /// `yori --version` read only for its first line on `machine`, as the
    /// install script reads it (`| head -n 1`): the line about a release
    /// after it goes unread, and `yori` still ends well (it once panicked
    /// writing to the closed pipe, and the install stopped).
    pub async fn sees_yori_version_end_well_read_in_part(&self, machine: &Machine) -> Result<()> {
        let bin = crate::paths::yori_binary().await?;
        let home = machine.home().display().to_string();
        let line = format!(
            "{{ {{ YORI_HOME='{home}' '{}' --version; echo \"status=$?\" >&3; }} | head -n 1 >/dev/null; }} 3>&1",
            bin.display()
        );
        let run = self.runs(machine, &["/bin/sh", "-c", &line]).await?;
        self.was_shown(&run, "status=0").await?;
        Ok(())
    }

    async fn yori_version(&self) -> Result<String> {
        let cli = self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} isn't at the yori command line"))?;
        cli.begin_step();
        cli.run(&["--version".to_string()], PROCESS_TIMEOUT).await
    }
}

/// `line` of `yori --version` says a newer release is out (`Yori 0.4.18 is
/// out (this machine runs 0.4.17): yori update`).
fn says_a_release_is_out(line: &str) -> bool {
    line.starts_with("Yori ") && line.contains(" is out (this machine runs ")
}
