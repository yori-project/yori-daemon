//! Through a relay: machines with no path between them
//! reach each other through the run's relay, which passes what it can't
//! read. A daemon is at its relay only while someone needs the relay to
//! reach it; a `y1:` address is how a machine outside is given where to
//! find it; and the relay going away, limiting a key or showing the
//! wrong certificate each do what its scenario says, as does a relay of the
//! harness's own that meddles with what it carries, and strangers who
//! dial through the relay from addresses of their own.

use crate::Relay;
use crate::prelude::*;
use std::net::Ipv4Addr;
use yori_net::quic::HANDSHAKES_PER_ADDRESS;

/// Studio and the laptop, with Bob and Alice at their command lines,
/// paired through `relay` by studio's `y1:` address: no link joins them,
/// so the relay is the only path between them.
pub(super) async fn paired_through_the_relay(
    w: &mut World,
    relay: &Relay,
    studio: &Machine,
) -> Result<(Machine, Person, Person)> {
    let laptop = w.machine("laptop").await?;
    let bob = w.person("bob").cli().owner_on(studio).await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    let address = bob.opens_a_pairing_window_for_anywhere().await?;
    // Studio says it goes to the relay before it is there.
    relay.is_listened_at_by(&[studio]).await?;
    alice.pairs_at_the_y1_address("studio", &address).await?;
    both_say_the_codes_match(&alice, &bob).await?;
    bob.is_told_it_paired_with("laptop").await?;
    alice.is_told_it_paired_with("studio").await?;
    Ok((laptop, bob, alice))
}

/// `window` opens a pairing window for anywhere on the first of
/// `machines`, and `dialer`, at the second, pairs with it at the `y1:`
/// address it shows.
async fn pair_at_the_y1_address(dialer: &Person, window: &Person, machines: (&Machine, &Machine)) -> Result<()> {
    let (listening, dialing) = machines;
    let address = window.opens_a_pairing_window_for_anywhere().await?;
    dialer.pairs_at_the_y1_address(listening.name(), &address).await?;
    both_say_the_codes_match(dialer, window).await?;
    window.is_told_it_paired_with(dialing.name()).await?;
    dialer.is_told_it_paired_with(listening.name()).await
}

pub(super) async fn both_say_the_codes_match(dialer: &Person, window: &Person) -> Result<()> {
    dialer.is_asked_whether_the_codes_match().await?;
    window.is_asked_whether_the_codes_match().await?;
    dialer.was_shown_the_same_code_as(window)?;
    window.says_the_codes_match().await?;
    dialer.says_the_codes_match().await
}

/// What Alice types on studio from the laptop arrives, and its answer
/// comes back.
pub(super) async fn drives_a_shell(alice: &Person, t: &Terminal, word: &str) -> Result<()> {
    alice.types(t, &format!("echo {word}-$((6*7))\r")).await?;
    alice.sees(t, &format!("{word}-42")).await
}

/// S-080: the relay passes a session between two machines that can't
/// reach each other.
#[scenario(id = "S-080", tags = ["network", "cli"])]
async fn a_relay_passes_a_session_between_two_machines_whose_network_is_cut(w: &mut World) -> Result<()> {
    let relay = w.relay().await?;
    let (studio, alice) = relayed_after_pairing_on_the_lan(w, &relay).await?;
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    drives_a_shell(&alice, &t, "relayed").await
}

/// Studio and the laptop, Bob's and Alice's, paired on the LAN as before
/// relays; then Alice turns the relay on for studio and the network
/// between them is cut, so the relay is the only path left. Studio and
/// Alice.
async fn relayed_after_pairing_on_the_lan(w: &mut World, relay: &Relay) -> Result<(Machine, Person)> {
    let studio = w.machine("studio").await?;
    let laptop = w.machine("laptop").await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    // Paired on the LAN: the laptop dials studio at the address it found
    // it at, and neither went to the relay for it.
    bob.opens_a_pairing_window().await?;
    alice.pairs_with_nearby(&studio).await?;
    both_say_the_codes_match(&alice, &bob).await?;
    alice.is_told_it_paired_with("studio").await?;
    studio.has_never_been_at_its_relay().await?;
    // Alice turns the relay on for studio: studio is asked, and is at its
    // relay from then on; the laptop dials it both ways at once.
    alice.turns_the_relay(&studio, true).await?;
    relay.is_listened_at_by(&[&studio]).await?;
    w.net().between(&laptop, &studio)?.partition()?;
    Ok((studio, alice))
}

/// S-081: a relay that changes, replays or injects packets breaks the
/// connection and is never let in; a relay certificate that fails its
/// check is refused; the scenario relay's log holds no key or address.
#[scenario(id = "S-081", tags = ["network", "cli"])]
async fn a_relay_that_meddles_is_never_let_in_and_one_whose_certificate_fails_is_refused(w: &mut World) -> Result<()> {
    let relay = w.relay().await?;
    // Desk was given the relay with the pin of another key: whatever
    // answers there isn't the relay it means, and it says nothing to it.
    w.machines_know_the_relay_as(relay.written_with_another_pin());
    let desk = w.machine("desk").await?;
    let dana = w.person("dana").cli().owner_on(&desk).await?;
    dana.opens_a_pairing_window_for_anywhere().await?;
    desk.cant_listen_at_its_relay("certificate").await?;
    relay.is_listened_at_by(&[]).await?;

    // Machines that know it by its own pin connect through it.
    w.machines_know_the_relay_as(relay.written());
    let studio = w.machine("studio").await?;
    let (laptop, _bob, alice) = paired_through_the_relay(w, &relay, &studio).await?;
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    drives_a_shell(&alice, &t, "pinned").await?;
    // What it logged: how much it passed, and nothing of who they are.
    relay.logged_counts_and_nothing_of(&[&studio, &laptop]).await?;
    a_relay_that_meddles_breaks_the_connection_and_is_never_let_in(w).await
}

/// Workshop and the notebook, paired through a relay that meddles, which
/// is honest at first, then changes packets, replays them, and injects
/// packets of its own. Each machine ends a connection that hears nothing
/// for 3 s.
async fn a_relay_that_meddles_breaks_the_connection_and_is_never_let_in(w: &mut World) -> Result<()> {
    let relay = w.meddling_relay().await?;
    let workshop = w.machine("workshop").idle_timeout(Duration::from_secs(3)).await?;
    let notebook = w.machine("notebook").idle_timeout(Duration::from_secs(3)).await?;
    let erin = w.person("erin").cli().owner_on(&workshop).await?;
    let frank = w.person("frank").cli().owner_on(&notebook).await?;
    pair_at_the_y1_address(&frank, &erin, (&workshop, &notebook)).await?;
    let t = frank.starts_on(&workshop, Program::Shell).await?;
    frank.drives(&t).await?;
    drives_a_shell(&frank, &t, "honest").await?;
    workshop.holds_connections_from(&notebook, 1).await?;

    // It changes packets: what Frank types never arrives, his window's
    // connection ends, and while it changes, none of the notebook's
    // handshakes gets workshop to let it in.
    relay.changes_packets().await?;
    frank.types(&t, "echo changed-$((6*7))\r").await?;
    frank.sees_their_window_say_it_isnt_connected(&t).await?;
    workshop.holds_connections_from(&notebook, 0).await?;
    relay.changed_handshakes_from(&notebook, 2).await?;
    workshop.keeps_holding_connections_from(&notebook, 0).await?;

    // It replays: Frank's window reaches workshop again, each line he
    // types arrives once, and the handshake played to workshop on the
    // relay's own dial is never let in.
    relay.replays_packets().await?;
    frank.sees_their_window_reconnect(&t).await?;
    frank.drives(&t).await?;
    drives_a_shell(&frank, &t, "replayed").await?;
    relay.replayed_a_handshake_to(&workshop).await?;
    workshop.keeps_holding_connections_from(&notebook, 1).await?;

    // It injects: what it adds is dropped, and its own handshakes are
    // never let in.
    relay.injects_packets().await?;
    drives_a_shell(&frank, &t, "injected").await?;
    relay.injected_packets_into(&workshop).await?;
    workshop.keeps_holding_connections_from(&notebook, 1).await?;
    frank.sees_just_once(&t, "replayed-42").await?;
    frank.sees_just_once(&t, "injected-42").await?;
    frank.never_saw(&t, "changed-42")
}

/// S-083: a daemon that listens is at its relay, one that lets nobody in
/// is not; pairing and joining by `y1:` address across the relay; a
/// second listener for one key is refused.
#[scenario(id = "S-083", tags = ["network", "cli"])]
async fn pairing_and_joining_by_a_y1_address_across_the_relay(w: &mut World) -> Result<()> {
    let relay = w.relay().await?;
    let studio = w.machine("studio").await?;
    // Studio lets nobody in: no port open. A window for anywhere brings
    // it to its relay while it is open, and it leaves once it closes.
    studio.listens_on_no_port().await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    bob.opens_a_pairing_window_for_anywhere().await?;
    relay.is_listened_at_by(&[&studio]).await?;
    bob.closes_the_pairing_window().await?;
    relay.is_listened_at_by(&[]).await?;
    studio.listens_on_no_port().await?;

    // Bob opens a window for a machine anywhere again: studio is at its
    // relay while it lasts, and nobody else can listen there for its key.
    // Alice pairs with the `y1:` address he gives her.
    let (laptop, alice) = paired_through_the_relay_watching(w, &studio, &bob, &relay).await?;
    studio.lets_in_exactly(&[&laptop]).await?;
    studio.lets_in_through_its_relay_exactly(&[&laptop]).await?;
    laptop.dials_exactly(&[&studio]).await?;
    laptop.dials_through_their_relays_exactly(&[&studio]).await?;
    laptop.lets_in_exactly(&[]).await?;
    // The window is closed. Studio stays at its relay, since the laptop
    // reaches it through it; the laptop lets nobody in, and isn't there.
    relay.is_listened_at_by(&[&studio]).await?;
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    drives_a_shell(&alice, &t, "by-key").await?;

    // Bob invites Carol, who is somewhere else again: the line she runs
    // names studio's `y1:` address, and she joins through the relay.
    let tablet = w.machine("tablet").await?;
    let carol = w.person("carol").cli().owner_on(&tablet).await?;
    let invite = bob.invites_from_anywhere(&t).await?;
    carol.joins_from_anywhere(&invite, &bob).await?;
    studio.lets_in_through_its_relay_exactly(&[&laptop, &tablet]).await?;
    relay.is_listened_at_by(&[&studio]).await
}

/// As [`paired_through_the_relay`], looking at the relay while the window
/// is open: studio is listened for there, and nobody takes its place.
async fn paired_through_the_relay_watching(
    w: &mut World,
    studio: &Machine,
    bob: &Person,
    relay: &Relay,
) -> Result<(Machine, Person)> {
    let laptop = w.machine("laptop").await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    let address = bob.opens_a_pairing_window_for_anywhere().await?;
    relay.is_listened_at_by(&[studio]).await?;
    relay.refuses_a_second_listener_for(studio).await?;
    alice.pairs_at_the_y1_address("studio", &address).await?;
    both_say_the_codes_match(&alice, bob).await?;
    bob.is_told_it_paired_with("laptop").await?;
    alice.is_told_it_paired_with("studio").await?;
    Ok((laptop, alice))
}

/// S-084: a key past its limits is slowed, not cut; an address with as
/// many handshakes in progress as it may have is turned away until they end.
#[scenario(id = "S-084", tags = ["network", "cli"])]
async fn a_key_past_its_limits_is_slowed_and_an_address_past_its_handshakes_waits_for_them(
    w: &mut World,
) -> Result<()> {
    let relay = w.relay().await?;
    let studio = w.machine("studio").await?;
    let (_laptop, _bob, alice) = paired_through_the_relay(w, &relay, &studio).await?;
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    drives_a_shell(&alice, &t, "before").await?;

    // Eve, a stranger dialing through the relay, which says where she is,
    // holds as many handshakes in progress as one address may have: her
    // next is turned away. Once she lets them go, studio gives them up
    // within its handshake time, and her next goes through.
    let eve = w.stranger("eve", Ipv4Addr::LOCALHOST).await?;
    let held = eve.holds_handshakes_with(&studio, HANDSHAKES_PER_ADDRESS).await?;
    eve.is_turned_away_by(&studio).await?;
    studio.says_it_turned_away_a_dialer_at("127.0.0.1").await?;
    drop(held);
    eve.gets_a_handshake_through_again(&studio).await?;

    // The relay lets each key pass a few packets a second from now on.
    // Studio prints more than that at once: the relay holds it back, the
    // daemon says so in its log, and every line still arrives.
    relay.limits_each_key_to(2000).await?;
    alice.types(&t, "seq 1 1500 | tr '\\n' ' '; echo; echo all-$((6*7))\r").await?;
    alice.sees(&t, "all-42").within(Duration::from_secs(30)).await?;
    relay.held_packets_back().await?;
    studio.says_its_relay_limits_it().await?;
    // Nothing was cut: the same connection goes on.
    drives_a_shell(&alice, &t, "after").await?;
    alice.sees_their_window_never_reconnect(&t).await
}

/// S-085: a relay that restarts: the daemon comes back to it and the
/// sessions through it resume.
#[scenario(id = "S-085", tags = ["network", "cli"])]
async fn a_relay_that_restarts_is_come_back_to(w: &mut World) -> Result<()> {
    let relay = w.relay().await?;
    let studio = w.machine("studio").await?;
    let (_laptop, _bob, alice) = paired_through_the_relay(w, &relay, &studio).await?;
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    drives_a_shell(&alice, &t, "before").await?;

    // The relay goes away: studio says so, once, and keeps trying. What
    // went through it hears nothing more, as on a cut network.
    relay.stops().await?;
    studio.says_it_lost_its_relay().await?;
    // It is back at the same address: studio comes back to it by itself,
    // and so does Alice's machine, whose session through it resumes there:
    // her window, which heard nothing meanwhile, goes on as it was, never
    // saying it isn't connected.
    relay.starts_again().await?;
    studio.says_it_is_at_its_relay_again().await?;
    relay.is_listened_at_by(&[&studio]).await?;
    alice.sees_their_window_never_reconnect(&t).await?;
    alice.drives(&t).await?;
    drives_a_shell(&alice, &t, "after").await
}

/// S-128: someone joins from anywhere a machine that was at no relay:
/// both ends record the join, and the machine stays at its relay for
/// them.
#[scenario(id = "S-128", tags = ["network", "cli"])]
async fn joining_from_anywhere_a_machine_that_was_at_no_relay(w: &mut World) -> Result<()> {
    let relay = w.relay().await?;
    let studio = w.machine("studio").await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    let t = bob.start(&studio, "pair", Program::Shell).await?;
    studio.listens_on_no_port().await?;

    // Bob invites Carol, who is somewhere else: the invite is studio's
    // only reason to be at its relay, until she uses it.
    let invite = bob.invites_from_anywhere(&t).await?;
    relay.is_listened_at_by(&[&studio]).await?;
    let tablet = w.machine("tablet").await?;
    let carol = w.person("carol").cli().owner_on(&tablet).await?;
    carol.joins_from_anywhere(&invite, &bob).await?;
    // Both ends recorded it: she reaches studio through its relay, which
    // studio stays at for her, and her home dials studio through it.
    studio.lets_in_through_its_relay_exactly(&[&tablet]).await?;
    tablet.dials_through_their_relays_exactly(&[&studio]).await?;
    relay.is_listened_at_by(&[&studio]).await
}

/// S-129: the relay can't be turned off from a device that reaches its
/// machine only through it: refused, saying why, and nothing is cut.
#[scenario(id = "S-129", tags = ["network", "cli"])]
async fn the_relay_isnt_turned_off_from_a_device_that_reaches_its_machine_only_through_it(w: &mut World) -> Result<()> {
    let relay = w.relay().await?;
    let (studio, alice) = relayed_after_pairing_on_the_lan(w, &relay).await?;
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    alice.is_refused_turning_the_relay_off(&studio, "reaches this machine through its relay now").await?;
    // Studio is still at its relay, and the session goes on through it.
    relay.is_listened_at_by(&[&studio]).await?;
    drives_a_shell(&alice, &t, "still").await
}
