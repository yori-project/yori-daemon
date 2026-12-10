//! Release 0.1.1, whose protocols are legacy (the protocol major before
//! major 1), and this build work together: machines of each pair with and
//! join the other, each one's command line uses the other's daemon, and
//! `yori connect` takes a server of 0.1.1 to this build. Going back is
//! refused plainly while this build's daemon runs: 0.1.1 can't read its
//! files. Release 0.1.1 is fetched and checked as every released run's
//! release is (`Released`), pinned rather than the latest.

use super::legacy_update::LEGACY_RELEASE;

/// What this build's daemon says refusing a successor of 0.1.1: the
/// release it runs, whose files 0.1.1 can't read, and the one to install
/// instead.
pub(super) fn going_back_refused() -> String {
    let running = yori_daemon::version::release_of(yori_daemon::version::current());
    format!("this machine runs {running}, whose files 0.1.1 can't read; install 0.1.2 or later")
}
use crate::Released;
use crate::prelude::*;
use anyhow::ensure;
use yori_scenario::yori_binary;

/// S-140: release 0.1.1 and this build work together, in pairing, joining, each one's command line with the other's daemon and yori connect to a 0.1.1 server; going back to 0.1.1 is refused plainly while this build's daemon runs.
// Pairing both ways: each machine's daemon runs the exchange.
#[scenario(id = "S-140", tags = ["network", "released", "cli"])]
async fn machines_of_0_1_1_and_this_build_pair_both_ways(w: &mut World) -> Result<()> {
    let released = Released::fetched(LEGACY_RELEASE).await?;
    let studio = w.machine("studio").running(released.yori()).await?;
    let laptop = w.machine("laptop").await?;
    // Bob at 0.1.1's command line, Alice at this build's.
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    bob.sees_yori_version_say(&released.version_line()).await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    pairs(&bob, &studio, &alice, &laptop).await?;
    drives_a_terminal_on(&alice, &studio).await?;
    pairs(&alice, &laptop, &bob, &studio).await?;
    drives_a_terminal_on(&bob, &laptop).await
}

/// S-140: release 0.1.1 and this build work together, in pairing, joining, each one's command line with the other's daemon and yori connect to a 0.1.1 server; going back to 0.1.1 is refused plainly while this build's daemon runs.
// Joining both ways: each joiner's `yori join` runs the exchange.
#[scenario(id = "S-140", tags = ["network", "released", "cli"])]
async fn machines_of_0_1_1_and_this_build_join_each_others_sessions(w: &mut World) -> Result<()> {
    let released = Released::fetched(LEGACY_RELEASE).await?;
    let studio = w.machine("studio").running(released.yori()).await?;
    let laptop = w.machine("laptop").await?;
    // Alice at 0.1.1's command line, Bob at this build's.
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    alice.sees_yori_version_say(&released.version_line()).await?;
    let bob = w.person("bob").cli().owner_on(&laptop).await?;
    // Kai, at the laptop, joins Alice's session on 0.1.1 with this build's
    // `yori join`; Dee, at studio, joins Bob's with 0.1.1's.
    joins_a_session_of(w, &alice, &studio, ("kai", &laptop)).await?;
    joins_a_session_of(w, &bob, &laptop, ("dee", &studio)).await
}

/// S-140: release 0.1.1 and this build work together, in pairing, joining, each one's command line with the other's daemon and yori connect to a 0.1.1 server; going back to 0.1.1 is refused plainly while this build's daemon runs.
// On one machine: this build's `yori` with 0.1.1's daemon and 0.1.1's
// with this build's, then 0.1.1's `yori restart` refused, `--force` too.
#[scenario(id = "S-140", tags = ["released", "cli", "restart"])]
async fn each_releases_command_line_uses_the_others_daemon(w: &mut World) -> Result<()> {
    let released = Released::fetched(LEGACY_RELEASE).await?;
    let studio = w.machine("studio").running(released.yori()).await?;
    let laptop = w.machine("laptop").await?;
    let kai = w.person("kai").cli_running(&yori_binary().await?).owner_on(&studio).await?;
    drives_a_new_terminal(&kai, &studio, "kais").await?;
    let dee = w.person("dee").cli_running(released.yori()).owner_on(&laptop).await?;
    dee.sees_yori_version_say(&released.version_line()).await?;
    let t = drives_a_new_terminal(&dee, &laptop, "dees").await?;
    is_refused_going_back(&laptop, &released).await?;
    // Its terminal runs on under this build's daemon.
    dee.types(&t, "echo still-$((6*7))\r").await?;
    dee.sees(&t, "still-42").await
}

/// `released`'s `yori restart` at `machine`, which runs this build, is
/// refused, and with `--force` too, each in the refusal's words.
async fn is_refused_going_back(machine: &Machine, released: &Released) -> Result<()> {
    for args in [&[][..], &["--force"]] {
        let said = machine.refuses_restarting_onto(released.yori(), args).await?;
        says_going_back_is_refused(&said.printed())?;
    }
    Ok(())
}

/// `host`, at `at`'s command line, opens a pairing window; `guest`, at
/// `from`'s, finds `at` nearby and pairs with it: both compare the code and
/// say it matches, and `at` lets `from` in.
async fn pairs(host: &Person, at: &Machine, guest: &Person, from: &Machine) -> Result<()> {
    host.opens_a_pairing_window().await?;
    guest.pairs_with_nearby(at).await?;
    guest.is_asked_whether_the_codes_match().await?;
    host.is_asked_whether_the_codes_match().await?;
    guest.was_shown_the_same_code_as(host)?;
    host.says_the_codes_match().await?;
    guest.says_the_codes_match().await?;
    host.is_told_it_paired_with(from.name()).await?;
    guest.is_told_it_paired_with(at.name()).await?;
    at.lets_in_exactly(&[from]).await
}

/// `guest` starts a terminal on `machine` from their own machine, which
/// attaches them, and drives it.
async fn drives_a_terminal_on(guest: &Person, machine: &Machine) -> Result<()> {
    let t = guest.starts_on(machine, Program::Shell).await?;
    guest.drives(&t).await?;
    let said = format!("from-{guest}-");
    guest.types(&t, &format!("echo {said}$((6*7))\r")).await?;
    guest.sees(&t, &format!("{said}42")).await
}

/// `person`, at `machine`'s command line, starts terminal `name` there
/// (`yori new`, which attaches them), types into it, detaches and attaches
/// again: what they typed is still there.
async fn drives_a_new_terminal(person: &Person, machine: &Machine, name: &str) -> Result<Terminal> {
    let t = person.start(machine, name, Program::Shell).await?;
    person.types(&t, &format!("echo {name}-$((6*7))\r")).await?;
    person.sees(&t, &format!("{name}-42")).await?;
    person.detach(&t).await?;
    person.attach(&t).await?;
    person.sees(&t, &format!("{name}-42")).await?;
    Ok(t)
}

/// `host`, at `at`'s command line, invites someone to a session there as
/// an editor, and `joiner`, a person at the machine given, joins it with
/// the key code at their command line, which attaches them: they see what
/// `host` types.
async fn joins_a_session_of(w: &mut World, host: &Person, at: &Machine, joiner: (&str, &Machine)) -> Result<()> {
    let (name, from) = joiner;
    let t = host.start(at, &format!("by-{host}"), Program::Shell).await?;
    let invite = host.invites(&t, Role::Editor).await?;
    let joiner = w.person(name).cli().on(from).joins_with(&invite, &t).await?;
    host.types(&t, &format!("echo for-{name}-$((6*7))\r")).await?;
    joiner.sees(&t, &format!("for-{name}-42")).await?;
    joiner.sees_driver(&t, host).await
}

/// What a refusal of going back said is the refusal's own words.
fn says_going_back_is_refused(said: &str) -> Result<()> {
    let refused = going_back_refused();
    ensure!(said.contains(&refused), "the refusal doesn't say {refused:?}: {said}");
    Ok(())
}
