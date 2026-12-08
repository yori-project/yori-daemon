//! Control: who drives, and how it moves (take, ask, hand over, hand back).
//!
//! Scenarios with viewers or editors run an in-process machine, so people
//! can join with an exact role before networking exists.

use crate::prelude::*;

/// S-002: a viewer's keys are dropped; a viewer can't ask or start terminals.
#[scenario(id = "S-002", tags = ["fast", "control", "protocol"])]
async fn a_viewer_only_watches(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let vera = w.person("vera").joins(&studio, Role::Viewer).await?;

    let t = alice.start(&studio, "demo", Program::Shell).await?;
    alice.attach(&t).await?;
    vera.attach(&t).await?;
    vera.is_watching(&t).await?;
    vera.sees_driver(&t, &alice).await?;
    alice.types(&t, "echo from-alice-$((1+1))\r").await?;
    vera.sees(&t, "from-alice-2").await?;

    vera.types(&t, "echo from-vera\r").await?;
    vera.asks_to_drive(&t).await?;
    vera.is_refused("viewers can't drive").await?;
    let sneaky = vera.tries_to_start(&studio, "sneaky", Program::Cat).await?;
    vera.is_refused("only an owner can start").await?;

    // Something that does arrive, then the checks that the rest didn't.
    alice.drives(&t).await?;
    alice.types(&t, "echo after-$((2+3))\r").await?;
    vera.sees(&t, "after-5").await?;
    alice.sees(&t, "after-5").await?;
    vera.never_saw(&t, "from-vera")?;
    alice.never_saw(&t, "from-vera")?;
    alice.was_never_asked(&t)?;
    alice.sees_terminal_listed(&t).await?;
    alice.sees_terminal_not_listed(&sneaky).await?;
    Ok(())
}

/// S-003: an owner takes control without asking.
#[scenario(id = "S-003", tags = ["fast", "control", "protocol"])]
async fn an_owner_takes_control_without_asking(w: &mut World) -> Result<()> {
    // Driving is between people (D26): this machine's own connections are
    // its owner, one person, so the one taken from is another person, Kai,
    // an editor handed it.
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;

    let t = alice.start(&studio, "demo", Program::Shell).await?;
    alice.attach(&t).await?;
    alice.drives(&t).await?;
    kai.attach(&t).await?;
    kai.is_watching(&t).await?;
    alice.hands_over(&t, &kai).await?;
    kai.drives(&t).await?;
    alice.is_watching(&t).await?;

    alice.takes(&t).await?;
    alice.drives(&t).await?;
    kai.sees_driver(&t, &alice).await?;
    kai.is_watching(&t).await?;

    kai.types(&t, "echo stale-kai\r").await?;
    // A round trip on Kai's own connection: once he has the answer, the
    // daemon has dealt with his keys, before Alice types anything.
    kai.sees_terminal_listed(&t).await?;
    alice.types(&t, "echo alice-$((3*3))\r").await?;
    kai.sees(&t, "alice-9").await?;
    alice.never_saw(&t, "stale-kai")?;
    kai.never_saw(&t, "stale-kai")?;
    kai.was_never_asked(&t)?;
    Ok(())
}

/// S-004: an editor asks, the driver hands over.
#[scenario(id = "S-004", tags = ["fast", "control", "protocol"])]
async fn editor_asks_and_driver_hands_over(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;

    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.attach(&t).await?;
    kai.attach(&t).await?;

    alice.types(&t, "echo from-alice-$((40+2))\r").await?;
    kai.sees(&t, "from-alice-42").await?;

    kai.types(&t, "echo ignored\r").await?; // Kai watches: dropped
    kai.asks_to_drive(&t).await?;
    alice.is_asked_by(&kai, &t).await?;
    // Asking doesn't move control: Alice's keys, typed after she was
    // asked, still reach the program.
    alice.types(&t, "echo still-alice-$((1+2))\r").await?;
    kai.sees(&t, "still-alice-3").await?;
    alice.drives(&t).await?;
    alice.hands_over(&t, &kai).await?;
    kai.drives(&t).await?;
    alice.is_watching(&t).await?;

    kai.types(&t, "echo from-kai-$((6*7))\r").await?;
    alice.sees(&t, "from-kai-42").await?;
    alice.never_saw(&t, "ignored")?;
    Ok(())
}

/// S-005: the driver leaves: nobody drives until someone types or takes.
#[scenario(id = "S-005", tags = ["fast", "control", "protocol"])]
async fn when_the_driver_leaves_nobody_drives(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;
    let vera = w.person("vera").joins(&studio, Role::Viewer).await?;

    let t = alice.start(&studio, "demo", Program::Shell).await?;
    alice.attach(&t).await?;
    kai.attach(&t).await?;
    vera.attach(&t).await?;
    alice.hands_over(&t, &kai).await?;
    kai.drives(&t).await?;
    kai.types(&t, "echo kai-$((2*21))\r").await?;
    vera.sees(&t, "kai-42").await?;

    kai.detach(&t).await?;
    vera.sees_nobody_driving(&t).await?;
    alice.sees_nobody_driving(&t).await?;
    vera.sees_members(&t, &[&alice, &vera]).await?;
    // Nothing is held for Kai (D26). A viewer's keys never take it.
    vera.types(&t, "echo from-vera\r").await?;
    vera.sees_terminal_listed(&t).await?;
    vera.sees_nobody_driving(&t).await?;
    // The first key from anyone watching who may drive takes it, and is sent.
    alice.types(&t, "echo first-key-$((50+50))\r").await?;
    alice.drives(&t).await?;
    vera.sees_driver(&t, &alice).await?;
    vera.sees(&t, "first-key-100").await?;
    vera.never_saw(&t, "from-vera")?;
    alice.never_saw(&t, "from-vera")?;

    // Handing back is leaving the driver's seat too; taking what nobody
    // drives works as ever.
    alice.hands_back(&t).await?;
    vera.sees_nobody_driving(&t).await?;
    alice.takes(&t).await?;
    alice.drives(&t).await?;
    Ok(())
}

/// S-022: two terminals in one session, two different drivers.
#[scenario(id = "S-022", tags = ["fast", "control", "protocol"])]
async fn two_terminals_in_one_session_two_different_drivers(w: &mut World) -> Result<()> {
    // Control is per terminal: each terminal has its own
    // driver, whose keys reach only it and whose size only it follows.
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let bob = w.person("bob").joins(&studio, Role::Editor).await?;

    let one = alice.start(&studio, "pair", Program::Shell).await?;
    let two = alice.starts_another(&one, Program::Shell).await?; // pair/2
    alice.attach(&one).await?; // nobody drives pair/1: she does
    bob.attach(&two).await?; // nobody drives pair/2: he does
    alice.attach(&two).await?; // Bob drives it: she watches
    bob.attach(&one).await?; // Alice drives it: he watches
    alice.drives(&one).await?;
    bob.drives(&two).await?;
    alice.is_watching(&two).await?;
    bob.is_watching(&one).await?;
    bob.sees_driver(&one, &alice).await?;
    alice.sees_driver(&two, &bob).await?;
    // The session's member list says who watches and drives what.
    bob.sees_listed_as(&alice, &[&one, &two], &[&one]).await?;
    alice.sees_listed_as(&bob, &[&one, &two], &[&two]).await?;

    // Each terminal follows its own driver's window; a watcher's changes neither.
    alice.resizes_window(&one, 100, 30).await?;
    bob.resizes_window(&two, 90, 20).await?;
    alice.resizes_window(&two, 60, 15).await?;
    bob.resizes_window(&one, 70, 18).await?;
    // Round trips: once answered, the daemon has dealt with each one's
    // resizes and keys, before the other types.
    alice.sees_terminal_listed(&two).await?;
    bob.sees_terminal_listed(&one).await?;
    bob.sees_size(&one, 100, 30).await?;
    alice.sees_size(&two, 90, 20).await?;

    // Keys typed into the terminal the other drives are dropped.
    bob.types(&one, "echo bob-in-one\r").await?;
    alice.types(&two, "echo alice-in-two\r").await?;
    alice.sees_terminal_listed(&one).await?;
    bob.sees_terminal_listed(&two).await?;

    // Each driver's keys reach their own terminal, which the program sees
    // at its driver's size.
    alice.types(&one, "stty size; echo one-$((1+1))\r").await?;
    bob.types(&two, "stty size; echo two-$((2+2))\r").await?;
    bob.sees(&one, "30 100\none-2").await?;
    alice.sees(&one, "30 100\none-2").await?;
    alice.sees(&two, "20 90\ntwo-4").await?;
    bob.sees(&two, "20 90\ntwo-4").await?;
    for person in [&alice, &bob] {
        person.never_saw(&one, "bob-in-one")?;
        person.never_saw(&two, "alice-in-two")?;
        person.never_saw(&one, "two-4")?;
        person.never_saw(&two, "one-2")?;
    }
    alice.sees_size(&one, 100, 30).await?;
    bob.sees_size(&two, 90, 20).await?;
    Ok(())
}

/// S-004: an editor asks, the driver hands over.
#[scenario(id = "S-004", tags = ["fast", "control", "cli"])]
async fn editor_asks_and_driver_hands_over_at_the_command_line(w: &mut World) -> Result<()> {
    // Alice uses the real `yori` in a real terminal, one that answers what
    // yori asks it about her look, slowly, as over a slow
    // link: the rest after the first only once 2.5 s have passed. The
    // machine's socket makes her an owner. Kai is an editor, over the
    // protocol until networking exists.
    let studio = w.machine("studio").in_process().await?;
    let slow = Answering { first: Duration::ZERO, rest: Duration::from_millis(2500) };
    let alice = w.person("alice").answering(slow).owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;

    let t = alice.start(&studio, "pair", Program::Shell).await?; // `yori new pair` attaches her
    alice.drives(&t).await?;
    kai.attach(&t).await?;
    kai.sees_driver(&t, &alice).await?;
    alice.sees_members(&t, &[&alice, &kai]).await?;

    // Typed while her terminal's answers are still on their way: it
    // arrives intact and in order.
    alice.types(&t, "echo from-alice-$((40+2))\r").await?;
    kai.sees(&t, "$ echo from-alice-$((40+2))\nfrom-alice-42").await?;
    // Once every answer is in, her next line follows it directly: no
    // answer was typed into the shell (its echo would be on the screen).
    alice.terminal_has_answered(&t).await?;
    alice.types(&t, "echo answered-$((2+3))\r").await?;
    kai.sees(&t, "from-alice-42\n$ echo answered-$((2+3))\nanswered-5").await?;
    kai.never_saw(&t, "rgb:")?;

    kai.types(&t, "echo ignored\r").await?; // Kai watches: dropped
    kai.asks_to_drive(&t).await?;
    alice.is_asked_by(&kai, &t).await?; // her title: "kai asks to drive: ^] y"
    // Asking doesn't move control: her keys, sent after she saw the
    // request, still reach the shell.
    alice.types(&t, "echo still-alice-$((1+2))\r").await?;
    kai.sees(&t, "still-alice-3").await?;
    alice.hands_over(&t, &kai).await?; // Ctrl-] y
    kai.drives(&t).await?;
    alice.is_watching(&t).await?;
    alice.sees_driver(&t, &kai).await?; // her title: "kai drives"

    // Kai's keys arrive in order, so once his marker is on Alice's real
    // screen his earlier, dropped line would have been too.
    kai.types(&t, "echo from-kai-$((6*7))\r").await?;
    alice.sees(&t, "from-kai-42").await?;
    alice.never_saw(&t, "ignored")?;
    Ok(())
}
