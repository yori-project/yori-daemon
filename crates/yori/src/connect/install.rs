//! Installing or updating Yori on the server: the plan, asked about, then
//! carried out (a fresh install taken back if it fails), lingering, and
//! the dial over QUIC last.

mod agents;
mod browser_tools;
mod carry_out;
mod dial;
mod joining;
mod plan;
mod take_back;

use super::Reached;
use super::addresses::host_of;
use super::asking::{Asker, ctrl_c_now, show_plan, stoppable};
use super::called::{Called, dialed_at};
use super::events::{Finished, Undone};
use super::looking::look_at;
use super::remote;
use super::remote::keeping::Keeping;
use super::remote::probe::Facts;
use super::sending::{self, Sending};
use crate::Conn;
use anyhow::{Result, bail};
use carry_out::carry_out;
use dial::dialed;
use joining::Joined;
use plan::{Binary, Plan};
use std::cell::Cell;
use take_back::take_back;
use yori_net::name::shown_lines as shown;

/// What this run has done so far, for taking it back.
#[derive(Default)]
struct Done {
    /// It ran the step that starts the daemon.
    started: Cell<bool>,
    /// The server trusts this machine because of it.
    trusted: Cell<bool>,
}

/// What looking at the server found, before anything is changed.
struct Looked {
    facts: Facts,
    /// The build it is to get.
    sending: Sending,
    called: Called,
}

/// Install Yori on the server, or update it, once the person said yes to
/// the plan; then lingering, and last the dial over QUIC.
pub(super) async fn install(run: &Reached<'_>, here: &mut Conn) -> Result<Finished> {
    let mut asker = Asker::new(run.asked.yes);
    let looked = stoppable(run.events, look(run, here)).await?;
    let plan = Plan::new(&looked.facts, &looked.sending);
    agree(run, &mut asker, &looked, &plan).await?;
    let joined = carried_out(run, here, &looked, &plan).await?;
    if plan.keeping == Keeping::Unit && looked.facts.linger == Some(false) {
        linger(run, &mut asker, &looked.facts.user).await?;
    }
    dialed(run, joined, &plan).await
}

/// Look at the server and choose its build, changing nothing: a server
/// Yori can't be put on as it is is refused here.
async fn look(run: &Reached<'_>, here: &mut Conn) -> Result<Looked> {
    let dest = run.dest();
    let facts = look_at(run.session, dest, run.events).await?;
    refuse_unfit(&facts, dest)?;
    let sending = sending::for_server(&facts, dest).await?;
    // Run again, it is the machine this home dials there already, by
    // the name it has here (which recording it again keeps).
    let known = crate::machines::machines(here).await?;
    let called = Called {
        here: match dialed_at(&known, facts.key.as_deref(), &run.at.host).as_slice() {
            [m] => Some(m.name.clone()),
            _ => None,
        },
        asked: run.asked.name.clone(),
        host: host_of(dest).to_string(),
    };
    Ok(Looked { facts, sending, called })
}

/// Refuse a server where installing would replace what isn't a file,
/// stop terminals of a Yori started some other way, or can't check the
/// copy it gets.
fn refuse_unfit(facts: &Facts, dest: &str) -> Result<()> {
    if let Some(odd) = &facts.odd_binary {
        bail!("nothing was changed on {dest}: ~/{} there is {}, which this won't replace", remote::BINARY, shown(odd));
    }
    if let (None, Some(running)) = (&facts.yori, &facts.elsewhere) {
        bail!(
            "nothing was changed on {dest}: a Yori daemon already runs there for ~/.yori, started as `{}`, not from \
             ~/{}. Installing would stop its terminals; stop it there first (its terminals end), or keep using it",
            shown(running),
            remote::BINARY
        );
    }
    if !facts.can_hash {
        bail!("nothing was changed on {dest}: it has no sha256sum or shasum to check the copy with");
    }
    Ok(())
}

/// Show the plan and ask: `Err` unless the answer is yes, with nothing
/// changed.
async fn agree(run: &Reached<'_>, asker: &mut Asker, looked: &Looked, plan: &Plan) -> Result<()> {
    let dest = run.dest();
    let items = plan.items(run, looked);
    let note = plan.note(&looked.facts);
    println!();
    println!("This will, on {dest}, as {} (in its home only; no root, never sudo):", shown(&looked.facts.user));
    show_plan(&items, note.as_deref());
    run.events.plan(plan.kind(), &items, note.as_deref());
    asker.go_on(run.session, run.events, dest).await
}

/// Carry the plan out. Ctrl-C from here on stops it, and a fresh install
/// is taken back as if it had failed (the shared connection runs in the
/// background, so it is still there to do that); an update that fails
/// leaves the build it had running.
async fn carried_out(run: &Reached<'_>, here: &mut Conn, looked: &Looked, plan: &Plan) -> Result<Joined> {
    let done = Done::default();
    let stop = ctrl_c_now();
    let result = tokio::select! {
        r = carry_out(run, here, looked, plan, &done) => r,
        _ = stop => Err(anyhow::anyhow!("stopped (Ctrl-C)")),
    };
    match result {
        Ok(joined) => Ok(joined),
        Err(e) if plan.binary == Binary::Fresh => Err(take_back(run, &looked.facts, &done, e).await),
        Err(e) => Err(e.context(Undone(format!("{} keeps running the build it had", run.dest())))),
    }
}

/// Lingering is off: say what that means, and turn it on only on a yes.
async fn linger(run: &Reached<'_>, asker: &mut Asker, user: &str) -> Result<()> {
    let dest = run.dest();
    let user = shown(user);
    println!(
        "Lingering is off for {user} on {dest}: its terminals end when you log out of it, and its daemon starts \
         only when you log in. `loginctl enable-linger {user}` keeps them running (it needs no root on most systems)."
    );
    let yes = asker
        .ask(Some(run.session), run.events, "linger", &format!("Run `loginctl enable-linger {user}` there?"))
        .await
        .map_err(|e| e.context(format!("Yori is installed on {dest}; lingering stays off")))?;
    if !yes {
        println!("lingering stays off; to turn it on later, run `loginctl enable-linger {user}` there");
        return Ok(());
    }
    let ran = stoppable(run.events, run.session.script(remote::keeping::LINGER, &[]))
        .await
        .map_err(|e| e.context(format!("Yori is installed on {dest}")))?;
    match ran.ok {
        true => println!("lingering is on for {user}: its terminals keep running after you log out"),
        false => println!(
            "{dest} refused to turn lingering on ({}): ask its admin to run `loginctl enable-linger {user}` as root",
            shown(ran.stderr.trim())
        ),
    }
    Ok(())
}
