//! Taking back what a fresh install that failed part way did, and only
//! that, saying what was left.

use super::super::Reached;
use super::super::events::Undone;
use super::super::remote;
use super::super::remote::probe::Facts;
use super::super::ssh;
use super::Done;
use yori_net::PublicKey;
use yori_net::name::shown_lines as shown;

/// Take back what this run did to a fresh install, and say what's left.
pub(super) async fn take_back(run: &Reached<'_>, facts: &Facts, done: &Done, e: anyhow::Error) -> anyhow::Error {
    let dest = run.dest();
    let mut left = Vec::new();
    // A `~/.yori` that was there stays: this machine leaves its trust store.
    if done.trusted.get() && facts.yori_home && !untrusted(run).await {
        left.push("this machine trusted there as an owner (`yori trust rm` there)".to_string());
    }
    let (args, kept_all) = removal(facts, done);
    if kept_all {
        left.push("whatever its daemon wrote in ~/.yori, which was there before".into());
    }
    match run.session.script(remote::remove::REMOVE, &args).await {
        Ok(r) if r.ok => {}
        Ok(r) => left.push(format!("what taking it back couldn't remove ({})", shown(r.stderr.trim()))),
        Err(why) => left.push(format!("everything it installed, as it couldn't reach {dest} ({why:#})")),
    }
    match left.as_slice() {
        [] => e.context(Undone(format!("nothing of Yori was left on {dest}"))),
        left => e.context(Undone(format!(
            "Yori was taken back off {dest}, but this was left: {}; `yori connect {dest} --uninstall` removes it",
            left.join("; ")
        ))),
    }
}

/// Take this machine out of the server's trust store: whether that went
/// through.
async fn untrusted(run: &Reached<'_>) -> bool {
    let key = PublicKey::from_bytes(run.me.key).map(|k| k.to_string()).unwrap_or_default();
    run.session.script(remote::UNTRUST, &[&key]).await.is_ok_and(|r| r.ok)
}

/// What [`remote::remove::REMOVE`] is told to take away, and whether it
/// keeps all of a `~/.yori` that was there before, as one of its entries
/// can't be named on a command line.
fn removal<'a>(facts: &'a Facts, done: &Done) -> (Vec<&'a str>, bool) {
    let mut args =
        vec![if facts.yori_home { "keep" } else { "home" }, if done.started.get() { "stop" } else { "leave" }];
    args.extend(facts.missing.iter().map(String::as_str));
    // What was in a `~/.yori` that was there before stays; the rest goes.
    if facts.yori_entries.iter().all(|e| ssh::is_safe_word(e)) {
        args.push("--keep");
        args.extend(facts.yori_entries.iter().map(String::as_str));
        return (args, false);
    }
    args.push("--keep-all");
    (args, true)
}
