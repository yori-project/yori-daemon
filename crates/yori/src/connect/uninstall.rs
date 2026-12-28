//! Taking Yori away from the server, and this home no longer dialing it.

use super::Reached;
use super::addresses::host_of;
use super::asking::{Asker, show_plan, stoppable};
use super::called::{Called, dialed_at};
use super::events::Finished;
use super::looking::look_at;
use super::remote;
use super::remote::probe::Facts;
use crate::Conn;
use anyhow::{Result, bail};
use yori_net::PublicKey;
use yori_net::name::shown_lines as shown;

/// Take Yori away from the server once the person said yes to the plan,
/// and stop dialing it here.
pub(super) async fn uninstall(run: &Reached<'_>, here: &mut Conn) -> Result<Finished> {
    let dest = run.dest();
    let mut asker = Asker::new(run.asked.yes);
    let facts = stoppable(run.events, look_at(run.session, dest, run.events)).await?;
    refuse_not_ours(&facts, dest)?;
    agree(run, &mut asker, &facts).await?;
    let (forgotten, forgot) = stoppable(run.events, remove(run, here, &facts)).await?;
    let called = Called { here: forgotten, asked: run.asked.name.clone(), host: host_of(dest).to_string() };
    let name = called.shown(facts.name.as_deref());
    println!("removed Yori from {name}: nothing of it is left there{forgot}");
    let fingerprint =
        facts.key.as_deref().and_then(|k| PublicKey::parse(k).ok()).map(|k| k.fingerprint().short().to_string());
    Ok(Finished { result: "removed", name, fingerprint, rtt_ms: None, warning: None })
}

/// Refuse a server with no Yori to remove, or one this didn't install.
fn refuse_not_ours(facts: &Facts, dest: &str) -> Result<()> {
    if let Some(odd) = &facts.odd_binary {
        bail!("nothing was changed on {dest}: ~/{} there is {}, which this won't remove", remote::BINARY, shown(odd));
    }
    if let (None, Some(running)) = (&facts.yori, &facts.elsewhere) {
        bail!(
            "nothing was changed on {dest}: the Yori daemon there was started as `{}`, not from ~/{}, so this \
             didn't install it and won't remove it",
            shown(running),
            remote::BINARY
        );
    }
    if facts.yori.is_none() && !facts.yori_home && !facts.unit {
        bail!("there is no Yori on {dest} to remove");
    }
    Ok(())
}

/// Show the plan and ask: `Err` unless the answer is yes, with nothing
/// changed.
async fn agree(run: &Reached<'_>, asker: &mut Asker, facts: &Facts) -> Result<()> {
    println!();
    println!("This will, on {}, as {}:", run.dest(), shown(&facts.user));
    let ending = match facts.running.as_slice() {
        [] => "no terminal runs there".to_string(),
        all => format!("{} running: {}", all.len(), shown(&all.join(", "))),
    };
    let unit = if facts.unit { ", its user unit or launch agent" } else { "" };
    let items = vec![
        "remove Yori's settings from any coding agents set up there (`yori setup-agents --remove`)".into(),
        format!("end every terminal there ({ending}) and stop its daemon"),
        format!("remove ~/{}{unit}, and ~/.yori (its key, trust store, sessions and logs)", remote::BINARY),
        format!("stop dialing it here: {}", crate::machines::remove::CHATS_DELETED),
    ];
    show_plan(&items, None);
    run.events.plan("uninstall", &items, None);
    asker.go_on(run.session, run.events, run.dest()).await
}

/// Remove Yori's agent settings first, then Yori there, then [`forget`] it here.
async fn remove(run: &Reached<'_>, here: &mut Conn, facts: &Facts) -> Result<(Option<String>, String)> {
    // Best-effort removal of Yori's agent entries before stopping the daemon
    // and removing ~/.yori (older installs may lack `setup-agents --remove`).
    if let Ok(out) = run.session.run("\"$HOME/.local/bin/yori\" setup-agents --remove", &[]).await
        && !out.ok
    {
        let why = out.stderr.trim();
        if !why.is_empty() && !why.contains("unrecognized subcommand") {
            eprintln!(
                "yori: removing agent settings on {} had an issue ({}); continuing uninstall",
                run.dest(),
                shown(why)
            );
        }
    }
    let mut args = vec!["home", "stop"];
    args.extend(facts.made.iter().map(String::as_str));
    let removed = run.session.script(remote::remove::REMOVE, &args).await?;
    if !removed.ok {
        bail!("removing Yori from {} failed: {}", run.dest(), shown(removed.stderr.trim()));
    }
    forget(here, facts, &run.at.host).await
}

/// Stop dialing the server here ([`dialed_at`]): its name here, if it
/// was one machine this home dialed, and what to say of it.
async fn forget(here: &mut Conn, facts: &Facts, host: &str) -> Result<(Option<String>, String)> {
    let known = crate::machines::machines(here).await?;
    match dialed_at(&known, facts.key.as_deref(), host).as_slice() {
        [] => Ok((None, ", and this machine didn't dial it".into())),
        [m] => {
            let who = PublicKey::from_bytes(m.key)?.to_string();
            crate::chat_folder::forget_dialed(here, &who, m.key).await?;
            Ok((Some(m.name.clone()), ", and this machine no longer dials it".into()))
        }
        many => {
            let names: Vec<String> = many.iter().map(|m| shown(&m.name)).collect();
            Ok((
                None,
                format!(
                    "; this machine dials several machines at {}: {} (`yori machines rm` the one it was)",
                    shown(host),
                    names.join(", ")
                ),
            ))
        }
    }
}
