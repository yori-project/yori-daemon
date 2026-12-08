//! Carrying out the plan the person said yes to, on the server: the
//! binary put in place, its daemon started or restarted, and the folders
//! made for it remembered; then the server joined to this home ([`join`]).

use super::super::Reached;
use super::super::events::Step;
use super::super::remote;
use super::super::remote::keeping::Keeping;
use super::super::sending::{From, Sending, random_tag, size};
use super::joining::{Joined, join};
use super::plan::{Binary, Plan};
use super::{Done, Looked};
use crate::Conn;
use anyhow::{Context as _, Result, bail};
use yori_net::name::shown_lines as shown;

/// Every change the plan said, in order, up to recording the server here.
pub(super) async fn carry_out(
    run: &Reached<'_>,
    here: &mut Conn,
    looked: &Looked,
    plan: &Plan,
    done: &Done,
) -> Result<Joined> {
    if plan.binary != Binary::Same {
        put_binary(run, &looked.sending, plan.running).await?;
    }
    match (plan.running, plan.binary) {
        (true, Binary::Fresh | Binary::Replaced) => restart(run, looked).await?,
        (true, Binary::Same) => {}
        (false, _) => start(run, plan.keeping, done).await?,
    }
    let made = plan.folders_made(&looked.facts);
    if !made.is_empty() {
        run.session.script(remote::install::REMEMBER, &made).await?;
    }
    join(run, here, &looked.called, done).await
}

/// Send the build there, and put it in place of `~/.local/bin/yori` once
/// its SHA-256 there matches.
async fn put_binary(run: &Reached<'_>, sending: &Sending, running: bool) -> Result<()> {
    let tag = random_tag()?;
    send_binary(run, sending, &tag).await?;
    let check = if running { "check" } else { "new" };
    let installed = run.session.script(remote::install::INSTALL, &[&tag, &sending.sha, check]).await?;
    if !installed.ok {
        bail!("{}", shown(installed.stderr.trim()));
    }
    let installed = format!("installed ~/{} on {}: its SHA-256 matches", remote::BINARY, run.dest());
    println!("{installed}");
    run.events.did(Step::Copy, Some(&installed));
    Ok(())
}

/// Get the build to the server as `tag`: copied over ssh, or fetched
/// there from its release.
async fn send_binary(run: &Reached<'_>, sending: &Sending, tag: &str) -> Result<()> {
    let dest = run.dest();
    match &sending.from {
        From::Copy(path, bytes) => {
            let read = tokio::fs::read(path).await.with_context(|| format!("reading {}", path.display()))?;
            let copying = format!("copying yori to {dest} ({})", size(*bytes));
            println!("{copying}");
            run.events.begin(Step::Copy, Some(&copying));
            let sent = run.session.run(&remote::install::upload_command(tag), &read).await?;
            if !sent.ok {
                bail!("copying yori to {dest} failed: {}", shown(sent.stderr.trim()));
            }
        }
        From::Fetch { url, .. } => {
            let fetching = format!("fetching yori {} on {dest}", sending.build);
            println!("{fetching}");
            run.events.begin(Step::Copy, Some(&fetching));
            let fetched = run.session.script(remote::install::FETCH, &[tag, url]).await?;
            if !fetched.ok {
                bail!("{}", shown(fetched.stderr.trim()));
            }
        }
    }
    Ok(())
}

/// Move its running daemon onto the new build, keeping every terminal.
async fn restart(run: &Reached<'_>, looked: &Looked) -> Result<()> {
    run.events.begin(Step::Restart, None);
    let restarted = run.session.script(&remote::keeping::restart_script(), &[]).await?;
    if !restarted.ok {
        bail!("`yori restart` there failed: {}", shown(restarted.stderr.trim()));
    }
    let last = restarted.stdout.lines().rfind(|l| !l.trim().is_empty()).unwrap_or_default();
    let said = format!("{}: {}", looked.called.shown(looked.facts.name.as_deref()), shown(last));
    println!("{said}");
    run.events.did(Step::Restart, Some(&said));
    Ok(())
}

/// Start its daemon, kept running as `keeping` says.
async fn start(run: &Reached<'_>, keeping: Keeping, done: &Done) -> Result<()> {
    let dest = run.dest();
    run.events.begin(Step::Start, None);
    done.started.set(true);
    let started = run.session.script(&remote::keeping::start_script(keeping), &[]).await?;
    if !started.ok {
        bail!("starting its daemon on {dest} failed: {}", shown(started.stderr.trim()));
    }
    let said = match keeping {
        Keeping::Unit => format!("started its daemon with the user unit {}", remote::UNIT),
        Keeping::Agent => format!("started its daemon with the launch agent {}", remote::AGENT),
        Keeping::Detached => format!(
            "started its daemon detached: there is no user manager on {dest}, so it won't survive a reboot \
             (run `yori connect {dest}` again after one)"
        ),
    };
    println!("{said}");
    run.events.did(Step::Start, Some(&said));
    Ok(())
}
