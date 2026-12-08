//! Sharing a session with a key code: an owner invites,
//! someone at another machine joins with the code across the run's network
//! once both have compared the digits on their screens, an expired code
//! lets nobody in, and removing a member cuts them off at once.

use crate::prelude::*;

/// S-033: join with a key code as an editor.
#[scenario(id = "S-033", tags = ["network", "cli"])]
async fn join_with_a_key_code_as_an_editor(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let laptop = w.machine("laptop").await?;
    // Alice, at studio's command line, shares the session she works in.
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    let invite = alice.invites(&t, Role::Editor).await?;

    // Kai, at the laptop, runs `yori join <code>`, which finds studio on
    // the run's LAN by the code's tag:
    // both
    // windows show the same six digits, both say yes, and Kai's window is
    // attached to the session.
    let kai = w.person("kai").cli().on(&laptop).joins_with(&invite, &t).await?;
    alice.types(&t, "echo from-alice-$((6*7))\r").await?;
    kai.sees(&t, "from-alice-42").await?;
    kai.sees_driver(&t, &alice).await?;

    // An editor: he asks, she hands over, and his keys reach the shell.
    kai.asks_to_drive(&t).await?;
    alice.is_asked_by(&kai, &t).await?;
    alice.hands_over(&t, &kai).await?;
    kai.drives(&t).await?;
    kai.types(&t, "echo from-kai-$((7*7))\r").await?;
    alice.sees(&t, "from-kai-49").await?;

    // He starts a terminal in the session there, and ends what he started.
    let mine = kai.starts_another(&t, Program::Shell).await?;
    kai.types(&mine, "echo his-own-$((2*21))\r").await?;
    kai.sees(&mine, "his-own-42").await?;
    kai.ends(&mine).await?;
    kai.sees_ended(&mine).await?;
    // Neither machine's daemon ever logged the key code or its verifier.
    alice.sees_no_secret_logged(&invite, &[&studio, &laptop])?;
    Ok(())
}

/// S-034: an expired key code is refused.
#[scenario(id = "S-034", tags = ["fast", "network", "protocol"])]
async fn an_expired_key_code_is_refused(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let laptop = w.machine("laptop").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    // One invite stays live, so studio still listens once the other has
    // expired (with nothing to let in it would have no port open at all).
    let live = alice.invites(&t, Role::Viewer).await?;
    // Its second, then a check's time to be told (the bound is the
    // expiry's, not how fast a busy machine tells it).
    let expires = Duration::from_secs(1);
    let short = alice.invites_for(&t, Role::Editor, expires).await?;
    alice.sees_the_invite_end(&short, "it expired").within(expires + CHECK_TIMEOUT).await?;

    // Kai types the expired code: refused, saying it may have expired, in
    // the words a wrong code gets (no oracle), and nothing is recorded.
    w.person("kai").on(&laptop).is_refused_joining(&studio, short.code(), "it expired").await?;
    alice.sees_members_trusted(&[]).await?;
    // Guessing waits: from the address a wrong code came from, even the
    // live code is refused for now.
    w.person("kai").on(&laptop).is_refused_joining(&studio, live.code(), "try again in").await?;
    alice.sees_members_trusted(&[]).await?;
    Ok(())
}

/// S-035: removing a member disconnects them at once.
#[scenario(id = "S-035", tags = ["fast", "network", "protocol"])]
async fn removing_a_member_disconnects_them_at_once(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let laptop = w.machine("laptop").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.attach(&t).await?;
    alice.drives(&t).await?;
    let invite = alice.invites(&t, Role::Editor).await?;
    let kai = w.person("kai").on(&laptop).joins_with(&invite, &t).await?;
    alice.sees_members_trusted(&["kai"]).await?;

    // Kai watches, and types once she hands over.
    kai.attach(&t).await?;
    alice.types(&t, "echo before-$((6*7))\r").await?;
    kai.sees(&t, "before-42").await?;
    alice.hands_over(&t, &kai).await?;
    kai.drives(&t).await?;
    kai.types(&t, "echo kai-typed-$((2*3))\r").await?;
    alice.sees(&t, "kai-typed-6").await?;

    // Another invite is live, so studio keeps listening once Kai is gone
    // (with nobody to let in it would have no port open at all).
    alice.invites(&t, Role::Viewer).await?;

    // Removed: his connection is closed before the removal is answered,
    // and nothing typed after it reaches him.
    alice.removes_member(&kai).await?;
    kai.sees_the_connection_end().await?;
    alice.takes(&t).await?;
    alice.types(&t, "echo after-$((7*8))\r").await?;
    alice.sees(&t, "after-56").await?;
    kai.never_saw(&t, "after-56")?;
    // His key is trusted no more: connecting again is refused.
    kai.is_refused_reconnecting_to(&studio, "doesn't trust your key").await?;
    alice.sees_members_trusted(&[]).await?;
    Ok(())
}

/// S-035: removing a member disconnects them at once.
// At the command line: a viewer removed is told so, and his home keeps it.
#[scenario(id = "S-035", tags = ["network", "cli"])]
async fn removing_a_member_disconnects_them_at_once_at_the_command_line(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    let laptop = w.machine("laptop").await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let t = alice.start(&studio, "pair", Program::Shell).await?;
    alice.attach(&t).await?;
    let invite = alice.invites(&t, Role::Viewer).await?;
    // Kai joins at the laptop's command line, which attaches him, watching.
    let kai = w.person("kai").cli().on(&laptop).joins_with(&invite, &t).await?;
    kai.is_watching(&t).await?;
    alice.types(&t, "echo before-$((6*7))\r").await?;
    kai.sees(&t, "before-42").await?;
    alice.sees_members_trusted(&["kai"]).await?;

    // Removed, with nothing else to let in: studio tells him why as it
    // closes his connection, then stops listening, so a dial gets no answer
    // at all. His window says his access was removed and ends, rather than
    // dialing on; his home keeps what studio said, so `yori machines` says
    // studio no longer trusts this machine, not that it is offline.
    alice.removes_member(&kai).await?;
    kai.sees_the_window_end_saying(&t, "your access to studio was removed").await?;
    kai.sees_machines_list(&studio, "doesn't trust this machine").await?;
    alice.sees_members_trusted(&[]).await?;
    Ok(())
}
