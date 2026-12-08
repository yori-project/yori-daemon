//! Events and snapshots: an app watching a
//! machine's sessions is told every change, in order, and keeps that
//! order across reconnects, planned restarts and crashes.

use crate::prelude::*;

/// S-021: events arrive in order across reconnects.
#[scenario(id = "S-021", tags = ["fast", "events", "protocol"])]
async fn events_arrive_in_order_across_reconnects(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let bob = w.person("bob").owner_on(&studio).await?;

    // Alice's app watches the machine's sessions: a snapshot (nothing yet),
    // then every change as it happens.
    alice.subscribes(&studio).await?;
    let api = bob.start(&studio, "api", Program::Shell).await?;
    bob.attach(&api).await?;
    alice.is_told_of(&api).await?;
    bob.types(&api, "printf '\\033]2;api-%s\\007' $((6+1))\r").await?;
    alice.is_told_title(&api, "api-7").await?;

    // Her link drops. While she is away, Bob starts another terminal and
    // ends the first.
    alice.loses_connection().await?;
    let web = bob.start(&studio, "web", Program::Shell).await?;
    bob.ends(&api).await?;
    bob.sees_listed_exited(&api).await?;
    bob.removes(&api).await?;
    bob.sees_terminal_not_listed(&api).await?;
    // She connects again from where she was: the daemon still keeps what
    // she missed, and sends it, once each, in order.
    alice.reconnects().await?;
    alice.was_resumed()?;
    alice.is_told_of(&web).await?;
    alice.is_told_gone(&api).await?;
    alice.agrees_with_a_fresh_snapshot().await?;
    alice.was_told_every_event_in_order()?;

    // A planned restart: the next daemon carries the seq on, in the same
    // epoch, but not the events, so she is told she missed some and sent a
    // fresh snapshot.
    studio.restarts_onto_a_new_build().await?;
    alice.reconnects().await?;
    alice.missed_events_in_the_same_epoch()?;
    alice.is_told_of(&web).await?;
    alice.agrees_with_a_fresh_snapshot().await?;

    // A crash starts a new epoch: she takes its snapshot in place of what
    // she had, and never mixes the two.
    studio.daemon_crashes().await?;
    studio.daemon_starts_again().await?;
    alice.reconnects().await?;
    alice.sees_a_new_epoch()?;
    alice.is_told_of(&web).await?;
    alice.agrees_with_a_fresh_snapshot().await?;
    alice.was_told_every_event_in_order()?;
    Ok(())
}
