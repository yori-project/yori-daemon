//! Release 0.1.1, whose protocols are legacy (the protocol major before
//! major 1), and this build work together: machines of each pair with and
//! join the other, each one's command line uses the other's daemon, and
//! `yori connect` takes a server of 0.1.1 to this build. Going back is
//! refused plainly while this build's daemon runs: 0.1.1 can't read its
//! files. Release 0.1.1 is fetched and checked as every released run's
//! release is (`Released`), pinned rather than the latest.

use super::legacy_update::LEGACY_RELEASE;

/// The relay release deployed when 0.1.1 was published, which its machines
/// reach: it speaks legacy alone.
const DEPLOYED_RELAY: &str = "0.1.0";

/// What this build's daemon says refusing a successor of 0.1.1: the
/// release it runs, whose files 0.1.1 can't read, and the one to install
/// instead.
pub(super) fn going_back_refused() -> String {
    let running = yori_daemon::version::release_of(yori_daemon::version::current());
    format!("this machine runs Yori {running}, whose files 0.1.1 can't read: install 0.1.2 or later")
}
use super::relay::both_say_the_codes_match;
use crate::prelude::*;
use crate::{Relay, Released};
use anyhow::ensure;
use yori_proto::major::Major;
use yori_scenario::yori_binary;
use yori_test_relay::release::MAJOR_ONE_SINCE;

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
// Through a relay, both ways, with no other path between them, once
// through each relay a machine of 0.1.1 meets: the deployed one, which
// speaks legacy alone, and the latest, which speaks major 1 too. 0.1.1's
// machine reaches each in legacy, this build's in the newest major the
// relay speaks, and the relay carries what the two say to each other
// unread.
#[scenario(id = "S-140", tags = ["network", "released", "cli"])]
async fn machines_of_0_1_1_and_this_build_pair_through_the_deployed_relay_and_the_latest(w: &mut World) -> Result<()> {
    let released = Released::fetched(LEGACY_RELEASE).await?;
    let deployed = w.relay_of_release(DEPLOYED_RELAY).await?;
    pair_both_ways_through(w, &released, &deployed, [("studio", "bob"), ("laptop", "alice")]).await?;
    let latest = w.relay().await?;
    if speaks_legacy_alone(w, &latest).await? {
        return Ok(());
    }
    pair_both_ways_through(w, &released, &latest, [("workshop", "carol"), ("notebook", "dee")]).await
}

/// Whether `latest`, the run's relay, is older than the first relay
/// release that speaks major 1: pairing through it would then be the
/// deployed relay's half again, so the story says so where it would be.
async fn speaks_legacy_alone(w: &World, latest: &Relay) -> Result<bool> {
    let release = latest.release().await?;
    if release >= MAJOR_ONE_SINCE {
        return Ok(false);
    }
    let what = format!(
        "is release {release}, older than {MAJOR_ONE_SINCE}, the first that speaks major 1: it speaks legacy alone, as \
         the deployed relay does, so pairing through it is left out"
    );
    w.steps().record_now("the relay", what, Ok(()))?;
    Ok(true)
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
// This build's client crate settles legacy with 0.1.1's daemon, which
// answers no preamble, and major 1 with this build's. Then, on one
// machine: this build's `yori` with 0.1.1's daemon and 0.1.1's with this
// build's, then 0.1.1's `yori restart` refused, `--force` too.
#[scenario(id = "S-140", tags = ["released", "cli", "restart"])]
async fn each_releases_command_line_uses_the_others_daemon(w: &mut World) -> Result<()> {
    let released = Released::fetched(LEGACY_RELEASE).await?;
    let studio = w.machine("studio").running(released.yori()).await?;
    let laptop = w.machine("laptop").await?;
    the_client_crate_settles(w, &studio, Major::Legacy).await?;
    the_client_crate_settles(w, &laptop, Major::One).await?;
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

/// This build's client crate, connecting to `machine`'s running daemon
/// through its socket, settles on `major`.
async fn the_client_crate_settles(w: &World, machine: &Machine, major: Major) -> Result<()> {
    let what =
        format!("this build's client crate connects to its daemon and settles on protocol major {}", major.number());
    let connecting = async {
        let mut options = yori_client::Options::new(machine.home());
        // Its daemon runs: no command is run to start one.
        options.yori = Some("/nonexistent/yori".into());
        options.env = Some(Vec::new());
        let client = yori_client::Client::connect_with(options).await?;
        let settled = client.major_for_tests();
        client.close().await;
        ensure!(settled == Some(major), "it settled on {settled:?}");
        Ok(())
    };
    w.steps().record(machine.name(), what, connecting).await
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

/// A machine of 0.1.1 and one of this build, made now and so at `relay`,
/// each with its owner at its command line, as `names` say (machine, then
/// person): each pairs with the other at its `y1:` address, so through
/// the relay, and starts and drives a terminal there.
async fn pair_both_ways_through(
    w: &mut World,
    released: &Released,
    relay: &Relay,
    names: [(&str, &str); 2],
) -> Result<()> {
    let [(old, at_old), (new, at_new)] = names;
    let old = w.machine(old).running(released.yori()).await?;
    let new = w.machine(new).await?;
    let at_old = w.person(at_old).cli().owner_on(&old).await?;
    at_old.sees_yori_version_say(&released.version_line()).await?;
    let at_new = w.person(at_new).cli().owner_on(&new).await?;
    pairs_through(relay, (&at_old, &old), (&at_new, &new), &[&old]).await?;
    drives_a_terminal_on(&at_new, &old).await?;
    pairs_through(relay, (&at_new, &new), (&at_old, &old), &[&old, &new]).await?;
    drives_a_terminal_on(&at_old, &new).await
}

/// A person at their machine.
type At<'a> = (&'a Person, &'a Machine);

/// The person of `window` opens a pairing window for anywhere at their
/// machine; once `relay` listens for exactly `listened`, the person of
/// `dialer` pairs with it at the `y1:` address it shows, so through the
/// relay: both compare the code and say it matches.
async fn pairs_through(relay: &Relay, window: At<'_>, dialer: At<'_>, listened: &[&Machine]) -> Result<()> {
    let ((host, at), (guest, from)) = (window, dialer);
    let address = host.opens_a_pairing_window_for_anywhere().await?;
    relay.is_listened_at_by(listened).await?;
    guest.pairs_at_the_y1_address(at.name(), &address).await?;
    both_say_the_codes_match(guest, host).await?;
    host.is_told_it_paired_with(from.name()).await?;
    guest.is_told_it_paired_with(at.name()).await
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
