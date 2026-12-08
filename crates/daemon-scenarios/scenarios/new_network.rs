//! A machine that moves to another network while it is reached through
//! its relay: its connection to the
//! relay is taken over from where it is now, and what is typed through
//! the relay goes on.

use super::relay::{drives_a_shell, paired_through_the_relay};
use super::typed::{Typed, every_line_arrived_once_and_in_order};
use crate::Relay;
use crate::prelude::*;

/// The ends of the network studio reaches the relay across.
const STUDIO_END: &str = "studio's network";
const RELAY_END: &str = "the relay";

/// S-134: a machine that moves to another network while it is reached
/// through its relay: its connection to the relay is taken over from
/// where it is now, and every key typed through it arrives once, in
/// order, on the same attachment.
#[scenario(id = "S-134", tags = ["network", "cli"])]
async fn a_machine_that_moves_to_another_network_keeps_what_is_typed_through_its_relay(w: &mut World) -> Result<()> {
    let relay = w.relay().await?;
    // Studio reaches the relay across a network of its own, which changes
    // under it when it moves.
    let way = w.net().link(STUDIO_END, RELAY_END)?;
    w.machines_know_the_relay_as(relay.written_across(&way, RELAY_END)?);
    let studio = w.machine("studio").await?;
    w.machines_know_the_relay_as(relay.written());
    let (_laptop, _bob, alice) = paired_through_the_relay(w, &relay, &studio).await?;
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    drives_a_shell(&alice, &t, "relayed").await?;

    alice.types(&t, "cat > typed\r").await?;
    let typed = Typed::default();
    let moving = async {
        let moved = studio_moves(&relay, &studio, &way, &typed).await;
        typed.stop();
        moved
    };
    let (lines, moved) = tokio::join!(typed.lines(&alice, &t), moving);
    moved?;
    every_line_arrived_once_and_in_order(&alice, &t, lines?).await?;
    alice.sees_their_window_never_reconnect(&t).await
}

/// While Alice types, studio moves: the relay hands its place over to its
/// connection from the new network, and she goes on typing through it.
async fn studio_moves(relay: &Relay, studio: &Machine, way: &Link, typed: &Typed) -> Result<()> {
    typed.more(10).await?;
    studio.moves_to_another_network(way, STUDIO_END).await?;
    relay.handed_places_over(1).await?;
    typed.more(20).await
}
