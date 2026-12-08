//! Going direct: machines dialed through the relay that
//! can also reach each other move to the direct path, on a new connection
//! that carries the attachment on, and back to the relay when it is cut;
//! one gone direct outlives the relay, and an owner's home dials a machine
//! at the address it told while its relay is down.

use super::relay::{drives_a_shell, paired_through_the_relay};
use super::typed::{Typed, every_line_arrived_once_and_in_order};
use crate::Relay;
use crate::prelude::*;

/// S-082: two machines that can reach each other but were dialed through
/// the relay move to the direct path, and back to the relay when the
/// direct path is cut, without ending the attachment.
#[scenario(id = "S-082", tags = ["network", "cli"])]
async fn machines_dialed_through_the_relay_go_direct_and_back(w: &mut World) -> Result<()> {
    let Relayed { relay, studio, laptop, alice, t } = a_shell_on_studio_through_the_relay(w).await?;
    // From here Alice types one line after another into a file, all
    // through the moves: each is to arrive once, and in order.
    alice.types(&t, "cat > typed\r").await?;
    let typed = Typed::default();
    // A network comes to join them: the laptop can reach studio at its
    // address there, which studio tells the laptop inside their
    // connection; then it is cut.
    let link = w.net().between(&laptop, &studio)?;
    let moves = async {
        let moved = the_session_goes_direct_and_back(&relay, &link, &studio, &typed).await;
        typed.stop();
        moved
    };
    let (lines, moved) = tokio::join!(typed.lines(&alice, &t), moves);
    moved?;
    every_line_arrived_once_and_in_order(&alice, &t, lines?).await?;
    alice.sees_their_window_never_reconnect(&t).await
}

/// What S-082 and S-133 start from: the laptop and studio paired through
/// the relay, and Alice, at the laptop, driving a shell on studio
/// through it.
struct Relayed {
    relay: Relay,
    studio: Machine,
    laptop: Machine,
    alice: Person,
    t: Terminal,
}

async fn a_shell_on_studio_through_the_relay(w: &mut World) -> Result<Relayed> {
    let relay = w.relay().await?;
    let studio = w.machine("studio").await?;
    let (laptop, _bob, alice) = paired_through_the_relay(w, &relay, &studio).await?;
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    drives_a_shell(&alice, &t, "relayed").await?;
    Ok(Relayed { relay, studio, laptop, alice, t })
}

/// Studio can be reached on `link` from now on: the attachment moves
/// there, and back to the relay once `link` is cut.
async fn the_session_goes_direct_and_back(relay: &Relay, link: &Link, studio: &Machine, typed: &Typed) -> Result<()> {
    studio.can_be_reached_on(link).await?;
    the_session_goes_direct(relay, link, studio, typed).await?;
    the_session_goes_back_through_the_relay(relay, link, studio, typed).await
}

/// The attachment moves to `link`, a new connection there taking its old
/// one's place at studio: the relay passes nothing between them, nor
/// anything of what Alice types.
async fn the_session_goes_direct(relay: &Relay, link: &Link, studio: &Machine, typed: &Typed) -> Result<()> {
    studio.says_a_connection_moved(1, "to a direct path").await?;
    relay.is_bypassed_on(link).await?;
    let passed = relay.passed().await;
    typed.more(10).await?;
    relay.passed_none_of(10, passed).await
}

/// `link` is cut under what Alice types: the attachment moves back to the
/// relay, on another new connection, and goes on.
async fn the_session_goes_back_through_the_relay(
    relay: &Relay,
    link: &Link,
    studio: &Machine,
    typed: &Typed,
) -> Result<()> {
    link.partition()?;
    studio.says_a_connection_moved(2, "back to the relay").await?;
    relay.passes_again_since(relay.passed().await).await?;
    typed.more(10).await
}

/// S-133: a machine first reached by its `y1:` address is reached
/// directly while its relay is down: the connection that went direct goes
/// on, and its owner's home dials it at the address it told.
#[scenario(id = "S-133", tags = ["network", "cli"])]
async fn a_machine_reached_by_its_y1_address_is_reached_directly_while_its_relay_is_down(w: &mut World) -> Result<()> {
    let Relayed { relay, studio, laptop, alice, t } = a_shell_on_studio_through_the_relay(w).await?;
    let link = w.net().between(&laptop, &studio)?;
    the_laptop_keeps_where_studio_told_it_is(&relay, &link, &laptop, &studio).await?;

    // The relay goes away: what went direct goes on, and a new
    // connection reaches studio at the address it told.
    relay.stops().await?;
    studio.says_it_lost_its_relay().await?;
    drives_a_shell(&alice, &t, "outlived").await?;
    alice.sees_their_window_never_reconnect(&t).await?;
    dana_attaches_afresh(w, &laptop, &studio, &t).await
}

/// Studio can be reached on `link`: Alice's connection goes direct there,
/// and the laptop's home keeps the address studio told it.
async fn the_laptop_keeps_where_studio_told_it_is(
    relay: &Relay,
    link: &Link,
    laptop: &Machine,
    studio: &Machine,
) -> Result<()> {
    studio.can_be_reached_on(link).await?;
    relay.is_bypassed_on(link).await?;
    laptop.keeps_the_address_told_by(studio, link.address_of(studio)?).await
}

/// Dana, at the laptop too, attaches to `t` in a window of her own, a
/// connection dialed afresh, and drives it.
async fn dana_attaches_afresh(w: &mut World, laptop: &Machine, studio: &Machine, t: &Terminal) -> Result<()> {
    let dana = w.person("dana").cli().owner_on(laptop).await?;
    dana.peeks_at(studio, t).await?;
    dana.drives(t).await?;
    drives_a_shell(&dana, t, "fresh").await
}
