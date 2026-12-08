//! Sharing a terminal: who drives first, late joiners, ending.
//!
//! Only owners here, so the machines run the real `yori daemon`.

use crate::prelude::*;

/// S-001: the first owner to attach drives; a late joiner sees the current screen.
#[scenario(id = "S-001", tags = ["fast", "sharing", "protocol"])]
async fn first_owner_drives_and_a_late_joiner_sees_the_screen(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let bob = w.person("bob").owner_on(&studio).await?;

    let t = alice.start(&studio, "demo", Program::Shell).await?;
    alice.attach(&t).await?;
    alice.drives(&t).await?;
    alice.types(&t, "echo first-$((40+2))\r").await?;
    alice.sees(&t, "first-42").await?;
    // A program starts asking for the clipboard (OSC 52 with `?`) and
    // waits halfway through the question.
    alice
        .types(&t, "stty -echo; echo asking-$((1+1)); printf '\\033]52;c;?'; read x; printf '\\007'; stty echo\r")
        .await?;
    alice.sees(&t, "asking-2").await?;

    // Bob attaches later: he gets the screen as it is now, not a replay.
    // He is another of this machine's owners' windows: the same person as
    // Alice, so he drives it with her (D26).
    bob.attach(&t).await?;
    bob.sees(&t, "first-42").await?;
    bob.drives(&t).await?;
    bob.sees_driver(&t, &alice).await?;
    bob.sees_members(&t, &[&alice, &bob]).await?;
    alice.sees_members(&t, &[&alice, &bob]).await?;

    // And from then on he sees it live.
    alice.types(&t, "go\r").await?;
    alice.types(&t, "echo live-$((5*5))\r").await?;
    bob.sees(&t, "live-25").await?;
    // The question was never put to either terminal: clipboard reads
    // are never allowed.
    bob.was_never_sent_a_clipboard_read(&t)?;
    alice.was_never_sent_a_clipboard_read(&t)?;
    Ok(())
}

/// S-006: ending a terminal tells everyone; it stays listed as exited until removed.
#[scenario(id = "S-006", tags = ["fast", "sharing", "protocol"])]
async fn ending_a_terminal_tells_everyone(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let bob = w.person("bob").owner_on(&studio).await?;

    let build = alice.start(&studio, "build", Program::Cat).await?;
    let notes = alice.start(&studio, "notes", Program::Shell).await?;
    alice.attach(&build).await?;
    bob.attach(&build).await?;
    alice.types(&build, "still-running\r").await?;
    bob.sees(&build, "still-running").await?;
    bob.sees_terminal_listed(&build).await?;

    alice.ends(&build).await?;
    alice.sees_ended(&build).await?;
    bob.sees_ended(&build).await?;
    // It stays listed, exited, with its last screen: someone who comes
    // later still reads what happened there.
    bob.sees_listed_exited(&build).await?;
    let carol = w.person("carol").owner_on(&studio).await?;
    carol.attach(&build).await?;
    carol.sees(&build, "still-running").await?;
    carol.sees_ended(&build).await?;
    // Until someone removes it.
    alice.removes(&build).await?;
    bob.sees_terminal_not_listed(&build).await?;
    // Only that one: the other terminal's program still runs, after the
    // first one ended.
    alice.attach(&notes).await?;
    alice.types(&notes, "echo notes-$((2+2))\r").await?;
    alice.sees(&notes, "notes-4").await?;
    bob.sees_terminal_listed(&notes).await?;
    Ok(())
}

/// S-007: detach and reattach later: the terminal kept running, the screen is current.
#[scenario(id = "S-007", tags = ["fast", "sharing", "cli"])]
async fn detach_and_reattach_later(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;

    // A job that waits for a word through a named pipe and answers through
    // another, both in her scratch home (each terminal starts in a folder
    // of its own, named as its session is: `cd` goes home): it can only
    // answer if it is running while nobody is attached. No timers anywhere.
    let work = alice.start(&studio, "work", Program::Shell).await?;
    alice
        .types(
            &work,
            "cd && mkfifo in out && echo ready-$((1+1)); read x < in; echo got-$x > out; echo done-$((2*5))\r",
        )
        .await?;
    alice.sees(&work, "ready-2").await?;
    alice.detach(&work).await?; // Ctrl-] d: "[detached]", and yori exits
    alice.sees_terminal_listed(&work).await?; // `yori ls`: still there, nobody attached

    // From another terminal (`yori new other`: her default shell) she
    // talks to the job. Were it stopped, `cat` would never return; had it
    // ended, the `echo` would block. Either fails with what she saw.
    let other = alice.start(&studio, "other", Program::Default).await?;
    alice.types(&other, "cd; echo go > in; cat out\r").await?;
    alice.sees(&other, "got-go").await?;
    alice.detach(&other).await?;

    // Back on `work`: the screen as it is now, with the job's last line.
    alice.attach(&work).await?; // `yori attach work`
    alice.sees(&work, "done-10").await?;
    alice.drives(&work).await?;
    alice.types(&work, "echo back-$((6*7))\r").await?;
    alice.sees(&work, "back-42").await?;

    alice.ends(&work).await?; // `yori kill work`: "ended work"
    alice.sees_ended(&work).await?; // her window: "[terminal ended]"
    // It stays listed, exited, until she removes it; then
    // the next `yori ls` doesn't list it.
    alice.sees_terminal_listed(&work).await?;
    alice.removes(&work).await?; // `yori rm work`: "removed work"
    alice.sees_terminal_not_listed(&work).await?;
    Ok(())
}

/// S-008: the window title shows who drives and who's here.
#[scenario(id = "S-008", tags = ["fast", "sharing", "cli"])]
async fn the_window_title_shows_who_drives_and_whos_here(w: &mut World) -> Result<()> {
    // Alice and Bob at the command line (this machine's owners: one person
    // for driving, D26); Kai an editor, over the protocol until networking
    // exists.
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let bob = w.person("bob").cli().owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;

    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.sees_title(&t, "yori pair · you drive · ^] ? keys").await?;

    // The program sets a title of its own: once its next line is on her
    // screen, yori's status shows it, with the program's title in it.
    alice.types(&t, "printf '\\033]2;%s\\007' own-title-$((2+2)); echo titled-$((3+3))\r").await?;
    alice.sees(&t, "titled-6").await?;
    alice.sees_title(&t, "yori pair · own-title-4 · you drive · ^] ? keys").await?;

    kai.attach(&t).await?;
    alice.sees_title(&t, "yori pair · own-title-4 · you drive · with kai · ^] ? keys").await?;
    // Bob joins late: the redraw brings the program's title into his
    // status too. He is another window of this machine's owners, as Alice
    // is: one person, so he drives with her (D26), and his keys reach it.
    bob.attach(&t).await?;
    bob.sees(&t, "titled-6").await?;
    bob.sees_title(&t, "yori pair · own-title-4 · you drive").await?;
    // Each other's window is their own person's, so neither's title says
    // "with" the other (D26; until protocol 20's `you`, every Owner window
    // is you to an owner, `yori_proto::same_person`): only Kai.
    bob.sees_members(&t, &[&bob, &kai]).await?;
    alice.sees_members(&t, &[&alice, &kai]).await?;
    bob.types(&t, "echo from-bobs-window-$((2+2))\r").await?;
    alice.sees(&t, "from-bobs-window-4").await?;

    // Kai asks; Alice's title tells her, and she hands over.
    kai.asks_to_drive(&t).await?;
    alice.sees_title(&t, "kai asks to drive: ^] y").await?;
    alice.hands_over(&t, &kai).await?; // Ctrl-] y
    alice.sees_title(&t, "yori pair · own-title-4 · kai drives").await?;
    bob.sees_title(&t, "yori pair · own-title-4 · kai drives").await?;

    // Kai watches no more and drives at 80x24; Bob's window shrinks below
    // it: his title says so, and he sees the part that fits instead of
    // wrapped lines: the long line cut at his edge, the prompt on the next
    // row. His keys stay with him now, and his title says why.
    bob.types(&t, "echo nope\r").await?;
    bob.sees_title(&t, "kai drives: your keys go nowhere · ^] t take").await?;
    bob.resizes_window(&t, 40, 10).await?;
    bob.sees_title(&t, "screen is 80×24, cropped").await?;
    kai.types(&t, "printf '\\033[H\\033[2J'; echo 0123456789012345678901234567890123456789-past-the-edge-$((2*4))\r")
        .await?;
    kai.sees(&t, "0123456789012345678901234567890123456789-past-the-edge-8\n$").await?;
    bob.sees(&t, "0123456789012345678901234567890123456789\n$").await?;
    // Kai types past his right edge: his window follows the cursor.
    kai.types(&t, "echo following-the-cursor-past-column-forty-on-and-on-$((3*3))").await?;
    bob.sees(&t, "456789-past-the-edge-8").await?;
    kai.types(&t, "\r").await?;
    bob.sees(&t, "following-the-cursor-past-column-forty-o\n$").await?;
    // A new title from the program reaches Bob's status while he sees a
    // cropped window, which never shows the program's own title sequence.
    kai.types(&t, "printf '\\033]2;%s\\007' kai-title-$((2+5)); echo from-kai-$((3*4))\r").await?;
    bob.sees(&t, "from-kai-12").await?;
    bob.sees_title(&t, "yori pair · kai-title-7 · kai drives").await?;

    // Bob, an owner, takes without asking. The terminal follows his
    // window, which leads: it fits again, and his title stops saying
    // cropped. Alice's window, the same person's, drives too and is now
    // the bigger one, so hers says the terminal's size.
    bob.takes(&t).await?; // Ctrl-] t
    bob.sees_title(&t, "yori pair · kai-title-7 · you drive").await?;
    alice.sees_title(&t, "yori pair · kai-title-7 · you drive").await?;
    alice.sees_title(&t, "screen is 40×10 · ^] ? keys").await?;
    // His keys arrive in order: once this line is on Alice's screen, his
    // earlier one would have been too.
    bob.types(&t, "echo from-bob-$((5*5))\r").await?;
    alice.sees(&t, "from-bob-25").await?;
    bob.sees(&t, "from-bob-25").await?;
    alice.never_saw(&t, "nope")?;

    // Handing back gives it to whoever drove before, Kai, who still
    // watches.
    bob.hands_back(&t).await?; // Ctrl-] r
    alice.sees_title(&t, "yori pair · kai-title-7 · kai drives").await?;
    kai.drives(&t).await?;

    // Alice leaves, then Bob takes and types: once his line is on Kai's
    // screen, Bob's title says both that he drives and that Alice has gone,
    // and the terminal is his window's size, so nothing about the screen.
    alice.detach(&t).await?;
    bob.takes(&t).await?; // Ctrl-] t
    bob.drives(&t).await?; // his yori passes keys on only once it knows
    bob.types(&t, "echo without-alice-$((4+4))\r").await?;
    kai.sees(&t, "without-alice-8").await?;
    bob.sees_title(&t, "yori pair · kai-title-7 · you drive · with kai · ^] ? keys").await?;
    kai.sees_members(&t, &[&bob, &kai]).await?;
    Ok(())
}

/// S-020: a slow subscriber is redrawn, never shown torn output.
#[scenario(id = "S-020", tags = ["fast", "sharing", "protocol"])]
async fn a_slow_subscriber_is_redrawn_never_shown_torn_output(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let bob = w.person("bob").owner_on(&studio).await?;

    let flood = alice.start(&studio, "flood", Program::Shell).await?;
    let notes = alice.start(&studio, "notes", Program::Shell).await?;
    alice.attach(&flood).await?;
    // Bob watches both, on one connection: each terminal on a channel of
    // its own, with its own credit.
    bob.attach(&flood).await?;
    bob.attach(&notes).await?;
    bob.sees_driver(&flood, &alice).await?;

    // Bob's link to the flood goes slow: his client stops reading it. The
    // program prints about 2 MB, more than the 1 MiB his channel may be
    // sent before he catches up, and it never waits for him: Alice sees
    // the end of it while he is still behind.
    bob.stops_reading(&flood).await?;
    alice.types(&flood, "seq 1 300000; echo flood-$((2*21))\r").await?;
    alice.sees(&flood, "flood-42").await?;
    // His other terminal isn't held up by the slow one.
    bob.types(&notes, "echo notes-$((3+4))\r").await?;
    bob.sees(&notes, "notes-7").await?;

    // He catches up: what he was sent, then the screen as it is now, never
    // the output he missed in between.
    bob.resumes_reading(&flood).await?;
    bob.sees(&flood, "flood-42").await?;
    bob.is_redrawn(&flood).await?;
    bob.sees(&flood, "299999").await?;
    bob.was_never_shown_torn_output(&flood)?;
    // And from then on he sees it live.
    alice.types(&flood, "echo after-$((3*3))\r").await?;
    bob.sees(&flood, "after-9").await?;
    alice.was_never_shown_torn_output(&flood)?;
    Ok(())
}
