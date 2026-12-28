//! Forwards: a port on a machine opened here, daemon to daemon, at the
//! command line. Studio runs a web server on its loopback; Alice, at the
//! laptop, an owner of studio by pairing, forwards its port and opens it in
//! her browser here. Only an owner forwards; a server at either loopback
//! address is reached; the relay carries a forward as any connection; the
//! port here is the machine's when free; a forward outlives its server's
//! restart, the command that opened it and its daemon's restart in place;
//! a terminal across the same link echoes as promptly while a forward
//! downloads; and every refusal is in the daemon's words.

use super::relay::{both_say_the_codes_match, paired_through_the_relay};
use crate::prelude::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

const V4: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const V6: IpAddr = IpAddr::V6(Ipv6Addr::LOCALHOST);

/// A hotel's Wi-Fi, in bits a second each way: the rate of gate M8f's
/// shaped link (Q4).
const HOTEL_WIFI: u64 = 20_000_000;

/// Half a round trip on it, as on the gate's shaped link.
const HOTEL_LATENCY: Duration = Duration::from_millis(30);

/// A file far larger than the link carries while typing is timed, so the
/// download never runs dry.
const LARGE_FILE: u64 = 1 << 30;

/// Studio and the laptop, Bob's and Alice's, both at the command line,
/// paired on the run's LAN: Alice's laptop is an owner of studio.
pub(super) async fn paired_on_the_lan(w: &mut World) -> Result<(Machine, Machine, Person, Person)> {
    let laptop = w.machine("laptop").await?;
    paired_with(w, laptop).await
}

/// As [`paired_on_the_lan`], with `laptop` made as the scenario needs.
async fn paired_with(w: &mut World, laptop: Machine) -> Result<(Machine, Machine, Person, Person)> {
    let studio = w.machine("studio").await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    bob.opens_a_pairing_window().await?;
    alice.pairs_with_nearby(&studio).await?;
    both_say_the_codes_match(&alice, &bob).await?;
    alice.is_told_it_paired_with("studio").await?;
    Ok((studio, laptop, bob, alice))
}

/// S-149: an owner's device forwards a machine's port; a member's forward
/// is refused.
#[scenario(id = "S-149", tags = ["network", "cli"])]
async fn an_owners_device_forwards_a_machines_port_and_a_members_is_refused(w: &mut World) -> Result<()> {
    let (studio, _laptop, bob, alice) = paired_on_the_lan(w).await?;
    let (server, forward) = forwards_a_web_server(&studio, V4, &bob, &alice).await?;
    alice.sees_forwards(&[(&forward, true)]).await?;

    // Kai, a member of a session on studio, forwards nothing: refused in
    // studio's own words.
    let kai = a_member_at_the_desk(w, &studio, &bob).await?;
    let only_owners = "only an owner of this machine can open its ports";
    kai.is_refused_forwarding("studio", server.port(), None, only_owners).await?;
    kai.sees_forwards(&[]).await?;
    Ok(())
}

/// S-142: a server listening at `127.0.0.1` and one at `::1` are both
/// reached.
#[scenario(id = "S-142", tags = ["network", "cli"])]
async fn a_server_at_either_loopback_address_is_reached(w: &mut World) -> Result<()> {
    let (studio, _laptop, bob, alice) = paired_on_the_lan(w).await?;
    let (_v4, to_v4) = forwards_a_web_server(&studio, V4, &bob, &alice).await?;
    let (_v6, to_v6) = forwards_a_web_server(&studio, V6, &bob, &alice).await?;
    alice.sees_forwards(&[(&to_v4, true), (&to_v6, true)]).await?;
    Ok(())
}

/// S-143: a terminal driven while a forward downloads on the same machine
/// pair echoes its keys as promptly as with the link idle.
#[scenario(id = "S-143", tags = ["network", "cli"])]
async fn a_terminal_driven_while_a_forward_downloads_echoes_as_promptly(w: &mut World) -> Result<()> {
    let (studio, laptop, bob, alice) = paired_on_the_lan(w).await?;
    // The link between them is a hotel's Wi-Fi, as gate M8f's shaped link is.
    let link = w.net().between(&laptop, &studio)?;
    link.rate(HOTEL_WIFI)?.latency(HOTEL_LATENCY)?;
    // Alice, at the laptop, has a shell on studio across the same link.
    let typing = w.person("alice").on(&laptop).connects_to(&studio).await?;
    let notes = typing.start(&studio, "notes", Program::Shell).await?;
    typing.attach(&notes).await?;
    typing.drives(&notes).await?;
    let alone = typing.times_their_typing(&notes, "alone", &link, &studio).await?;

    // A large file downloads through a forward of studio's server as fast
    // as the link carries it beside her typing, which echoes from studio
    // the way the download goes.
    let server = bob.starts_a_download_server(&studio, V4, LARGE_FILE).await?;
    let forward = alice.forwards(&studio, server.port()).await?;
    let downloading = alice.starts_downloading_through(&forward).await?;
    let from = downloading.mark();
    let beside = typing.times_their_typing(&notes, "beside", &link, &studio).await?;
    alice.sees_it_download_at_least(&downloading, from, HOTEL_WIFI / 4)?;
    typing.sees_their_keys_echo_as_promptly(&alone, &beside)?;
    Ok(())
}

/// S-144: a forward through a relay; a forward whose connection ended
/// serves the next request on a new one.
#[scenario(id = "S-144", tags = ["network", "cli"])]
async fn a_forward_goes_through_a_relay_and_dials_again_once_its_connection_ended(w: &mut World) -> Result<()> {
    let relay = w.relay().await?;
    let studio = w.machine("studio").await?;
    let (laptop, bob, alice) = paired_through_the_relay(w, &relay, &studio).await?;
    // Nothing else goes between the two meanwhile: what the relay passes
    // is the forward's.
    let before = relay.passed().await;
    let (server, forward) = forwards_a_web_server(&studio, V4, &bob, &alice).await?;
    relay.passes_again_since(before).await?;

    // Studio's daemon restarts in place, closing every connection to it,
    // the forward's too: the next request dials a new one, through the
    // relay studio is at again.
    studio.restarts_onto_a_new_build().await?;
    relay.is_listened_at_by(&[&studio]).await?;
    let before = relay.passed().await;
    alice.opens_through(&forward, &server).await?;
    relay.passes_again_since(before).await?;
    // Neither daemon logged where the forward reaches or what it carried.
    alice.sees_nothing_of_the_forward_logged(&forward, &server, &[&studio, &laptop]).await?;
    Ok(())
}

/// S-145: a forward listens at the machine's port when it is free here,
/// at another when it is taken, said, and on loopback alone.
#[scenario(id = "S-145", tags = ["network", "cli"])]
async fn a_forward_listens_at_the_machines_port_when_free_and_says_when_it_isnt(w: &mut World) -> Result<()> {
    let (studio, _laptop, bob, alice) = paired_on_the_lan(w).await?;
    // Servers at `::1`: where a run's forwards listen at `127.0.0.1`, their
    // ports are free here all the same.
    let (_free, same) = forwards_a_web_server(&studio, V6, &bob, &alice).await?;
    alice.sees_it_listen_at_the_machines_port(&same).await?;
    alice.sees_it_listen_on_loopback_alone(&same).await?;

    // Another program here holds the next server's port: the forward
    // listens at one the system picks, and says why.
    let taken = bob.starts_a_web_server(&studio, V6).await?;
    let _program = alice.has_a_program_listen_here(taken.port()).await?;
    let other = alice.forwards(&studio, taken.port()).await?;
    alice.is_told_it_listens_elsewhere_as_that_port_is_taken(&other).await?;
    alice.sees_it_listen_on_loopback_alone(&other).await?;
    alice.opens_through(&other, &taken).await?;
    alice.sees_forwards(&[(&same, true), (&other, true)]).await?;
    Ok(())
}

/// S-146: a forward outlives its server's restart, the command that opened
/// it and its daemon's restart in place; `--stop` ends it.
#[scenario(id = "S-146", tags = ["network", "cli", "restart"])]
async fn a_forward_outlives_its_servers_restart_and_its_daemons_until_stopped(w: &mut World) -> Result<()> {
    let laptop = a_laptop_that_restarts_in_place(w).await?;
    let (studio, laptop, bob, alice) = paired_with(w, laptop).await?;
    // `yori forward` has returned: the forward is the laptop daemon's.
    let (server, forward) = forwards_a_web_server(&studio, V4, &bob, &alice).await?;
    outlives_its_servers_restart(&bob, &alice, &server, &forward).await?;
    outlives_its_daemons_restart_in_place(&laptop, &alice, &server, &forward).await?;

    alice.stops_forwarding(&forward).await?;
    alice.finds_nothing_listening_at(&forward).await?;
    alice.sees_forwards(&[]).await?;
    Ok(())
}

/// S-148: each refusal, in the daemon's words: nothing listens there, the
/// port here is taken, no such machine, and the machine isn't answering.
#[scenario(id = "S-148", tags = ["network", "cli"])]
async fn each_forward_refusal_is_in_the_daemons_words(w: &mut World) -> Result<()> {
    let (studio, _laptop, bob, alice) = paired_on_the_lan(w).await?;
    let server = bob.starts_a_web_server(&studio, V6).await?;
    is_refused_for_either_port(&bob, &alice, &server).await?;
    let port = server.port();
    alice.is_refused_forwarding("nowhere", port, None, "no machine is called \"nowhere\"").await?;

    studio.daemon_crashes().await?;
    alice.is_refused_forwarding("studio", port, None, "studio isn't answering").await?;
    alice.sees_forwards(&[]).await?;
    Ok(())
}

/// Bob's agent starts a web server on `studio` at `ip`, and Alice forwards
/// its port and opens its page here.
async fn forwards_a_web_server(
    studio: &Machine,
    ip: IpAddr,
    bob: &Person,
    alice: &Person,
) -> Result<(WebServer, Forward)> {
    let server = bob.starts_a_web_server(studio, ip).await?;
    let forward = alice.forwards(studio, server.port()).await?;
    alice.opens_through(&forward, &server).await?;
    Ok((server, forward))
}

/// Kai, at the desk, joins a session Bob starts on `studio` with a key
/// code, as an editor: a member there, never an owner.
async fn a_member_at_the_desk(w: &mut World, studio: &Machine, bob: &Person) -> Result<Person> {
    let desk = w.machine("desk").await?;
    let t = bob.start(studio, "pair", Program::Shell).await?;
    let invite = bob.invites(&t, Role::Editor).await?;
    w.person("kai").cli().on(&desk).joins_with(&invite, &t).await
}

/// The laptop, its daemon its service manager's, running the `yori`
/// installed there: asked to restart, it restarts in place, keeping its
/// pid.
async fn a_laptop_that_restarts_in_place(w: &mut World) -> Result<Machine> {
    let yori = yori_scenario::yori_binary().await?;
    w.machine("laptop").running(&yori).started_by_its_service_manager().await
}

/// The server stops: the forward stays, refusing at once, shown as not
/// listening; the server starts again and is reached at the same port.
async fn outlives_its_servers_restart(
    bob: &Person,
    alice: &Person,
    server: &WebServer,
    forward: &Forward,
) -> Result<()> {
    bob.stops_the_web_server(server).await?;
    alice.is_refused_at_once_opening(forward).await?;
    alice.sees_forwards(&[(forward, false)]).await?;
    bob.starts_the_web_server_again(server).await?;
    alice.opens_through(forward, server).await?;
    alice.sees_forwards(&[(forward, true)]).await
}

/// Another build is installed at the laptop, whose daemon restarts in
/// place onto it: the forward is held again, at the same port here.
async fn outlives_its_daemons_restart_in_place(
    laptop: &Machine,
    alice: &Person,
    server: &WebServer,
    forward: &Forward,
) -> Result<()> {
    laptop.installs_as_an_update(&laptop.new_build().await?).await?;
    alice.sees_forwards(&[(forward, true)]).await?;
    alice.opens_through(forward, server).await
}

/// With `server` stopped, forwarding its port is refused as nothing
/// listens there; started again, forwarding it at that very port here,
/// which another program holds, is refused as taken.
async fn is_refused_for_either_port(bob: &Person, alice: &Person, server: &WebServer) -> Result<()> {
    let port = server.port();
    bob.stops_the_web_server(server).await?;
    alice.is_refused_forwarding("studio", port, None, &format!("nothing listens on studio:{port}")).await?;
    bob.starts_the_web_server_again(server).await?;
    let _program = alice.has_a_program_listen_here(port).await?;
    alice.is_refused_forwarding("studio", port, Some(port), &format!("port {port} is taken here")).await
}
