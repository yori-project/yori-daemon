//! Across the network: machines that reach each other only
//! through the run's network, whose links the story cuts and slows.

use crate::prelude::*;

/// S-030: two machines connect directly by key.
#[scenario(id = "S-030", tags = ["fast", "network", "protocol"])]
async fn two_machines_connect_directly_by_key(w: &mut World) -> Result<()> {
    w.needs_the_transport()?;
    let laptop = w.machine("laptop").await?;
    let studio = w.machine("studio").await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    // Studio trusts nobody yet, so it has no port open at all; once it trusts
    // the laptop's key, it listens (on loopback only: the harness says so in
    // its config.toml, and fails the run otherwise).
    studio.listens_on_no_port().await?;
    bob.trusts_the_machine(&laptop).await?;

    // Alice, at the laptop, dials studio by its key with the laptop's key,
    // through the run's link only: studio lets her in as an owner of the
    // machine, by the key she proved and nothing she says.
    let alice = w.person("alice").on(&laptop).connects_to(&studio).await?;
    bob.sees_connected_from(&laptop).await?;

    // Everything that works at studio works from the laptop.
    let t = alice.start(&studio, "demo", Program::Shell).await?;
    alice.attach(&t).await?;
    alice.drives(&t).await?;
    alice.types(&t, "echo across-$((6*7))\r").await?;
    alice.sees(&t, "across-42").await?;
    bob.attach(&t).await?;
    bob.sees(&t, "across-42").await?;
    bob.sees_driver(&t, &alice).await?;
    let run =
        alice.starts_running_with(&studio, &["sh", "-c", "read x; echo got-$x; exit 7"], None, Some("it\n")).await?;
    alice.sees_it_exit_with(&run, 7).await?;
    alice.was_shown(&run, "got-it\n").await?;
    alice.ends(&t).await?;
    bob.sees_ended(&t).await?;

    // A machine studio doesn't trust is refused before anything is served,
    // and told why.
    let desk = w.machine("desk").await?;
    w.person("mallory").on(&desk).is_refused_by(&studio, "doesn't trust your key").await?;
    alice.is_on_the_same_connection()?;
    Ok(())
}

/// S-037: a partition heals with no lost output.
#[scenario(id = "S-037", tags = ["network", "protocol"])]
async fn a_partition_heals_with_no_lost_output(w: &mut World) -> Result<()> {
    // The transport the laptop dials studio with.
    w.needs_the_transport()?;
    // Studio ends a network connection that has heard nothing for 5 s (a
    // keepalive of 2 s): 3 s left a 2 s partition about 100 ms to spare
    // against QUIC's retransmission backoff (the idle timeout may be 3 to
    // 300 s).
    let laptop = w.machine("laptop").await?;
    let idle = Duration::from_secs(5);
    let studio = w.machine("studio").idle_timeout(idle).await?;
    // Bob, at studio, trusts the laptop (as pairing would) and watches
    // there: his connection never crosses the network.
    let bob = w.person("bob").owner_on(&studio).await?;
    bob.trusts_the_machine(&laptop).await?;
    // Alice, at the laptop, reaches studio through the run's link only.
    let alice = w.person("alice").on(&laptop).connects_to(&studio).await?;
    let link = w.net().between(&laptop, &studio)?;

    // Two terminals on her one connection: `count` prints a numbered line
    // 20 times a second throughout (each line only its number; under
    // 1 MiB in all), and `notes` is a shell she types into. Each check
    // that the count went on waits for a number above the last that Bob,
    // at studio, saw: a line counted after the event in question.
    let count = alice.start(&studio, "count", Program::Shell).await?;
    let notes = alice.starts_another(&count, Program::Shell).await?;
    alice.attach(&count).await?;
    alice.attach(&notes).await?;
    bob.attach(&count).await?;
    // (No number checked below appears in the command itself.)
    alice.types(&count, "i=0; while [ $i -lt 5000 ]; do i=$((i+1)); echo $i; sleep 0.05; done\r").await?;
    alice.sees_a_number_above(&count, 1).await?;

    // A partition shorter than the idle timeout: 1 s. What she types
    // meanwhile waits on the connection and arrives after it, in order;
    // every line arrives, with no redraw, on the same connection. QUIC's
    // retransmission backs off while it is cut, so studio may hear nothing
    // for nearly twice as long as the cut: 2 s left a little over a second
    // of the 5 to spare, too little on a busy machine; 1 s leaves 3.
    let (cut, typed) = tokio::join!(link.partitions_for(Duration::from_secs(1)), async {
        alice.types(&notes, "echo typed-blind-$((6*7))\r").await
    });
    cut?;
    typed?;
    // Her connection went through the link: it had something to cut
    // (a dial around the shim would leave it nothing).
    let cut = link.cut_more_than(0)?;
    alice.sees(&notes, "typed-blind-42").await?;
    let counted = bob.last_number(&count)?;
    alice.sees_a_number_above(&count, counted).await?;
    alice.was_never_redrawn(&count)?;
    alice.was_never_shown_torn_output(&count)?;
    alice.is_on_the_same_connection()?;

    // Under 1% loss and 50 ms of latency each way, typing still arrives;
    // the keypress-to-echo time is recorded, not judged.
    link.latency(Duration::from_millis(50))?.loss(1.0)?;
    alice.times_the_echo_of(&notes, "#timed").await?;
    alice.types(&notes, "\r").await?;
    link.clear()?;
    let counted = bob.last_number(&count)?;
    alice.sees_a_number_above(&count, counted).await?;

    // A second window of hers on the laptop (another client, with the
    // laptop's key too: a command-line window, say) attaches `notes`, and
    // so does Bob, at studio. All three are this machine's owners, one
    // person, so each of them drives it (D26).
    let window = w.person("window").on(&laptop).connects_to(&studio).await?;
    window.attach(&notes).await?;
    window.drives(&notes).await?;
    bob.attach(&notes).await?;
    bob.sees_driver(&notes, &alice).await?;
    bob.drives(&notes).await?;

    // A partition longer than the idle timeout: the connection ends on
    // both sides, and the program never waits for her (Bob, at studio,
    // sees the count go on while she is cut off).
    link.partition()?;
    let counted = bob.last_number(&count)?;
    bob.sees_a_number_above(&count, counted).await?;
    // The idle timeout, then a check's time to be told.
    alice.sees_the_connection_end().within(idle + CHECK_TIMEOUT).await?;
    window.sees_the_connection_end().within(idle + CHECK_TIMEOUT).await?;
    link.cut_more_than(cut)?;
    // Studio has ended her old connections too; Bob, the same person at
    // studio, still drives `notes`, and nothing is held for her (D26).
    bob.drives(&notes).await?;
    link.heal()?;
    // The window gets back first and attaches `notes` again: it drives it
    // with Bob, as every window of the owner's does.
    window.reconnects_to(&studio).await?;
    window.drives(&notes).await?;
    // Her app connects again, attaches again and is redrawn: her screen
    // is exactly the daemon's. Lines that scrolled off meanwhile aren't
    // replayed.
    alice.reconnects_to(&studio).await?;
    let counted = bob.last_number(&count)?;
    alice.sees_a_number_above(&count, counted).await?;
    alice.was_shown_an_exact_screen(&count)?;
    alice.was_never_shown_torn_output(&count)?;
    // Her new connection drives both terminals again with no request for
    // it: she is the machine's owner, as Bob is (D26), and Bob sees her
    // drive.
    alice.drives(&count).await?;
    alice.drives(&notes).await?;
    bob.sees_driver(&count, &alice).await?;
    alice.never_asked_for_control()?;
    window.sees_driver(&notes, &alice).await?;
    alice.types(&notes, "echo after-the-outage-$((7*7))\r").await?;
    alice.sees(&notes, "after-the-outage-49").await?;

    // Her laptop moves to another network: the path her connection takes
    // dies (nothing it sends, nor anything sent to it, gets through) while
    // the link carries everything else, and her app connects again by the
    // new path before studio's idle timeout ends the old connection. Her
    // new connection drives both terminals at once, the old one still
    // there: every window of the owner's types (D26), so nothing waits for
    // the old one to go silent, and nobody ever stops driving `notes`.
    bob.sees_driver(&notes, &alice).await?;
    link.cuts_the_path_of(alice.sends_from()?)?;
    alice.reconnects_to(&studio).await?;
    alice.drives(&notes).await?;
    alice.drives(&count).await?;
    bob.sees_driver(&notes, &alice).await?;
    bob.never_saw_nobody_drive(&notes)?;
    alice.never_asked_for_control()?;
    // The window, still connected by its own path, still drives with her.
    window.drives(&notes).await?;
    alice.types(&notes, "echo by-the-new-path-$((8*8))\r").await?;
    alice.sees(&notes, "by-the-new-path-64").await?;
    Ok(())
}

/// S-038: a peek from the command line types when it is the owner's, and never takes from another person.
// D26: every window of this machine's owners types;
// another person's peek only watches, and their keys go nowhere.
#[scenario(id = "S-038", tags = ["network", "cli"])]
async fn a_peek_from_the_command_line_types_when_it_is_the_owners(w: &mut World) -> Result<()> {
    let laptop = w.machine("laptop").await?;
    let studio = w.machine("studio").await?;
    let kai_box = w.machine("kai-box").await?;
    // As a pairing leaves them (S-031): studio trusts the laptop's key as
    // a device, and the laptop dials studio, through the run's link only.
    let bob = w.person("bob").owner_on(&studio).await?;
    bob.trusts_the_machine(&laptop).await?;
    let alice = w.person("alice").cli().owner_on(&laptop).await?;
    alice.dials(&studio, &w.net().between(&laptop, &studio)?).await?;

    // At the command line she starts a terminal on studio, and drives it.
    // Her app on the laptop opens a pane on it: another connection with
    // the laptop's key, the same person, so it types too.
    let t = alice.starts_on(&studio, Program::Shell).await?;
    alice.drives(&t).await?;
    let app = w.person("app").on(&laptop).connects_to(&studio).await?;
    app.attach(&t).await?;
    app.drives(&t).await?;
    alice.drives(&t).await?;
    app.types(&t, "echo from-the-pane-$((5*5))\r").await?;
    alice.sees(&t, "from-the-pane-25").await?;
    alice.types(&t, "echo from-the-window-$((4*4))\r").await?;
    app.sees(&t, "from-the-window-16").await?;

    // She detaches at the command line, and peeks again (`yori attach
    // --on studio`): a newer connection with the same key, which types
    // too, the pane still driving with it.
    alice.detach(&t).await?;
    app.drives(&t).await?;
    alice.peeks_at(&studio, &t).await?;
    alice.drives(&t).await?;
    alice.types(&t, "echo from-the-peek-$((3*3))\r").await?;
    app.sees(&t, "from-the-peek-9").await?;
    app.drives(&t).await?;

    // Another person's peek never takes: Kai, an editor of the session,
    // joins at his command line and only watches; his keys go nowhere, and
    // his window says so.
    let invite = app.invites(&t, Role::Editor).await?;
    let kai = w.person("kai").cli().on(&kai_box).joins_with(&invite, &t).await?;
    kai.is_watching(&t).await?;
    kai.types(&t, "echo from-kai-$((7*7))").await?;
    kai.sees_title(&t, "your keys go nowhere").await?;
    app.types(&t, "echo still-hers-$((8*8))\r").await?;
    kai.sees(&t, "still-hers-64").await?;
    app.never_saw(&t, "from-kai")?;
    alice.drives(&t).await?;
    app.drives(&t).await?;
    Ok(())
}
