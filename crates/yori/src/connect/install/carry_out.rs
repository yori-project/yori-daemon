//! Carrying out the plan the person said yes to, on the server: the
//! binary put in place, its daemon started or restarted, and the folders
//! made for it remembered; then the server joined to this home ([`join`]).

use super::super::Reached;
use super::super::events::{Events, Step};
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
    super::browser_tools::prepare(run, &looked.facts).await;
    start_or_restart(run, looked, plan, done).await?;
    let made = plan.folders_made(&looked.facts);
    if !made.is_empty() {
        run.session.script(remote::install::REMEMBER, &made).await?;
    }
    let joined = join(run, here, &looked.called, done).await?;
    if !run.asked.no_agents {
        super::agents::set_up(run).await;
    }
    Ok(joined)
}

async fn start_or_restart(run: &Reached<'_>, looked: &Looked, plan: &Plan, done: &Done) -> Result<()> {
    match (plan.running, plan.binary) {
        (true, Binary::Fresh | Binary::Replaced) => restart(run, looked).await,
        (true, Binary::Same) => Ok(()),
        (false, _) => start(run, plan.keeping, done).await,
    }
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
    let called = looked.called.shown(looked.facts.name.as_deref());
    let said: Vec<String> =
        summary_on(&restarted.stdout).iter().map(|line| format!("{called}: {}", shown(line))).collect();
    say_restarted(run.events, &said);
    Ok(())
}

/// Print `said`, what a restart there said as it is said here, and tell
/// it in the events as the restart's text: every line, joined by
/// newlines, so the files the new daemon left as it is or set aside reach
/// the app's card with its summary.
fn say_restarted(events: &Events, said: &[String]) {
    for line in said {
        println!("{line}");
    }
    events.did(Step::Restart, Some(&said.join("\n")));
}

/// What of a restart's output `stdout` is said here: its summary and each
/// line after it (the files the new daemon left as it is or set aside),
/// or, from a `yori` that says no summary, its last line.
fn summary_on(stdout: &str) -> Vec<&str> {
    let lines: Vec<&str> = stdout.lines().filter(|l| !l.trim().is_empty()).collect();
    let last = lines.len().saturating_sub(1);
    let from = lines.iter().rposition(|l| l.starts_with(crate::restart::RESTARTED_ONTO)).unwrap_or(last);
    match lines.get(from..) {
        Some(said) if !said.is_empty() => said.to_vec(),
        _ => vec![""],
    }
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

#[cfg(test)]
mod tests {
    use super::{Events, say_restarted, summary_on};

    #[test]
    fn a_restart_is_said_from_its_summary_on() {
        let stdout =
            "handing 1 terminal over to 0.1.2\nrestarted onto 0.1.2; 1 terminal kept\ntrust file left as it is: why\n";
        assert_eq!(summary_on(stdout), ["restarted onto 0.1.2; 1 terminal kept", "trust file left as it is: why"]);
        assert_eq!(
            summary_on("no daemon running; the next yori command starts 0.1.2\n\n"),
            ["no daemon running; the next yori command starts 0.1.2"]
        );
        assert_eq!(summary_on(""), [""]);
    }

    #[test]
    fn a_restart_tells_the_events_every_line_it_said() {
        let dir = crate::connect::events::tests::scratch();
        let path = dir.join("events");
        let events = Events::open(Some(&path)).expect("the events file");
        let said = [
            "studio: restarted onto 0.1.2; 1 terminal kept".to_string(),
            "studio: trust file left as it is: why".into(),
        ];
        say_restarted(&events, &said);
        drop(events);
        let written: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            written["text"],
            "studio: restarted onto 0.1.2; 1 terminal kept\nstudio: trust file left as it is: why"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
