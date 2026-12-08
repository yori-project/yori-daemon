//! A session's Owner taking a terminal of a shared session into a private
//! session of their own.
//!
//! Editors and viewers here, so the machine runs in-process.

use crate::prelude::*;

/// S-106: an owner moves a terminal of a shared session to a new private session; the other members see it leave, an editor's and a viewer's move is refused, the terminal keeps running; an agent's helpers go with it, ended ones too.
#[scenario(id = "S-106", tags = ["fast", "sharing", "protocol"])]
async fn an_owner_moves_a_terminal_of_a_shared_session_to_a_private_one(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").in_process().await?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    let kai = w.person("kai").joins(&studio, Role::Editor).await?;
    let ana = w.person("ana").joins(&studio, Role::Viewer).await?;

    // `api` is shared: Kai and Ana are in it, each with `api/2` open.
    let api = alice.start(&studio, "api", Program::Shell).await?;
    let build = alice.starts_another(&api, Program::Shell).await?;
    alice.subscribes(&studio).await?;
    kai.subscribes(&studio).await?;
    ana.subscribes(&studio).await?;
    alice.attach(&build).await?;
    kai.attach(&build).await?;
    ana.attach(&build).await?;
    alice.types(&build, "echo before-$((40+2))\r").await?;
    kai.sees(&build, "before-42").await?;
    ana.sees(&build, "before-42").await?;
    // Kai drives it when Alice moves it: control ends, whoever drove.
    alice.hands_over(&build, &kai).await?;
    kai.drives(&build).await?;

    // Only an Owner of the session moves a terminal out of it.
    kai.tries_to_move_to_a_private_session(&build).await?;
    kai.is_refused("only an owner of api can move api/2 to a private session").await?;
    ana.tries_to_move_to_a_private_session(&build).await?;
    ana.is_refused("only an owner of api can move api/2 to a private session").await?;
    kai.sees_driver(&build, &kai).await?;
    ana.sees_terminal_listed(&build).await?;

    let private = alice.moves_to_a_private_session(&build).await?;
    assert_eq!(private.name(), "api-2", "named after the old session, with the first free number");
    // The others' panes on it close and their apps no longer list it:
    // nothing tells them why, who moved it or where it went (silent).
    kai.sees_the_pane_close_untold(&build).await?;
    ana.sees_the_pane_close_untold(&build).await?;
    kai.sees_it_removed_untold(&build).await?;
    ana.sees_it_removed_untold(&build).await?;
    kai.sees_terminal_not_listed(&build).await?;
    kai.sees_terminal_listed(&api).await?;
    alice.is_told_moved_to_a_private_session_by(&build, &alice).await?;
    alice.is_told_of(&private).await?;
    // No history records it: the session it left, or the one it is in.
    alice.reads_nothing_of_a_private_move_in_the_history_of(&api).await?;
    alice.reads_nothing_of_a_private_move_in_the_history_of(&private).await?;

    // The same program, uninterrupted: Alice's pane carries on, nobody
    // drives it now, and her keys take it.
    alice.sees_nobody_driving(&private).await?;
    alice.types(&private, "echo after-$((6*7))\r").await?;
    alice.sees(&private, "after-42").await?;
    // Her other device opens it in its new session: its screen and what
    // ran before the move.
    bob.attach(&private).await?;
    bob.sees(&private, "before-42").await?;
    bob.sees(&private, "after-42").await?;
    kai.never_saw(&build, "after-42")?;
    ana.never_saw(&build, "after-42")?;

    // A solo session's terminal is private already.
    alice.tries_to_move_to_a_private_session(&private).await?;
    alice.is_refused("api-2 isn't shared").await?;

    // An agent's helpers go with it: `api/3` runs
    // an agent that starts helper `api/t`, which Kai opens and drives.
    let agent = alice.starts_another(&api, Program::ReportingAgent).await?;
    alice.attach(&agent).await?;
    alice.sees(&agent, "fake agent status: answered").await?;
    // An in-process daemon starts it from its own PATH: by its full path.
    alice.types(&agent, "helper --name t -- /bin/cat\r").await?;
    alice.sees(&agent, "fake agent ran: 0").await?;
    let helper = agent.named_in_session("t");
    alice.is_told_helper_of(&helper, &agent).await?;
    // And one that has ended, still listed with its last screen.
    alice.types(&agent, "helper --name e -- /bin/echo last-words-ok\r").await?;
    let ended = agent.named_in_session("e");
    alice.is_told_helper_of(&ended, &agent).await?;
    alice.is_told_ended(&ended).await?;
    kai.attach(&helper).await?;
    kai.drives(&helper).await?;
    // A helper on its own doesn't move: its parent decides.
    alice.tries_to_move_to_a_private_session(&helper).await?;
    alice.is_refused("api/t is a helper of api/3: it moves only with it").await?;
    kai.drives(&helper).await?;
    // Nor does the agent while its helper is a tab's only pane: a private
    // move never closes a tab of the shared layout ("Refuse the move"). Nothing
    // moves, the helper neither.
    alice.opens_a_tab(&api).await?;
    alice.opens_a_tab(&helper).await?;
    alice.tries_to_move_to_a_private_session(&agent).await?;
    alice.is_refused("api/t, a helper of api/3, is its tab's only pane: api/3 can't leave api").await?;
    kai.drives(&helper).await?;
    // Its pane closed, the helper is in no tab, and goes with its parent.
    alice.closes_the_pane_of(&helper).await?;
    let private_agent = alice.moves_to_a_private_session(&agent).await?;
    assert_eq!(private_agent.name(), "api-3", "the next free name");
    let private_helper = private_agent.named_in_session("t");
    // Kai's pane on the helper closes and his app no longer lists any of
    // the three, told nothing more; Alice's lists them there, still parent
    // and helper; control of it ended; no history records any of it.
    kai.sees_the_pane_close_untold(&helper).await?;
    kai.sees_it_removed_untold(&helper).await?;
    kai.sees_it_removed_untold(&agent).await?;
    kai.sees_it_removed_untold(&ended).await?;
    alice.is_told_of(&private_agent).await?;
    alice.is_told_helper_of(&private_helper, &private_agent).await?;
    // The ended one went too, still its helper, ended, its last screen kept.
    let private_ended = private_agent.named_in_session("e");
    alice.is_told_helper_of(&private_ended, &private_agent).await?;
    alice.is_told_ended(&private_ended).await?;
    bob.attach(&private_ended).await?;
    bob.sees(&private_ended, "last-words-ok").await?;
    alice.reads_nothing_of_a_private_move_in_the_history_of(&api).await?;
    // It runs on there: Alice opens it (nobody drives it, so she does) and
    // types into it.
    alice.attach(&private_helper).await?;
    alice.drives(&private_helper).await?;
    alice.types(&private_helper, "still-here\r").await?;
    alice.sees(&private_helper, "still-here").await?;
    kai.never_saw(&helper, "still-here")?;
    Ok(())
}
