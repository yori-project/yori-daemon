//! The same workspace on every device: a shared session's
//! tabs and splits, and each machine's pins, kept by that machine's daemon,
//! so another device of yours finds them as you left them. Only a shared
//! session's: a solo session's are each device's own (S-103), so here Kai
//! joins the session first.

use crate::prelude::*;

/// What is promised of a change: another device shows it within a second.
const CHANGE_SHOWN: &str = "another device shows the change";

/// S-052: the same workspace on a second device: pins, and a shared session's tabs and splits, follow; concurrent splits both kept.
#[scenario(id = "S-052", tags = ["network", "protocol"])]
async fn the_same_workspace_on_a_second_device_by_protocol(w: &mut World) -> Result<()> {
    // Alice's laptop and desktop, and her server studio, which trusts both
    // (as pairing them made it). Protocol people stand in for her app.
    let laptop = w.machine("laptop").await?;
    let desktop = w.machine("desktop").await?;
    let studio = w.machine("studio").await?;
    let kai_box = w.machine("kai-box").await?;
    studio.has_folders(&["src/api", "src/web", "src/docs"])?;
    let alice = w.person("alice").owner_on(&studio).await?;
    alice.trusts_the_machine(&laptop).await?;
    alice.trusts_the_machine(&desktop).await?;

    // On her laptop she opens a session on studio (started at the command
    // line, so it has no tabs yet), then arranges it: two tabs, three
    // splits; and pins two folders there.
    let on_laptop = w.person("alice").on(&laptop).connects_to(&studio).await?;
    let api = on_laptop.start(&studio, "api", Program::Shell).await?;
    // Kai joins it, so it is shared: its tabs are studio's.
    let invite = on_laptop.invites(&api, Role::Viewer).await?;
    let _kai = w.person("kai").on(&kai_box).joins_with(&invite, &api).await?;
    on_laptop.opens(&api).await?;
    on_laptop.sees_layout(&api, "[api/1]").await?;
    let two = on_laptop.starts_another(&api, Program::Shell).await?;
    let three = on_laptop.starts_another(&api, Program::Shell).await?;
    let four = on_laptop.starts_another(&api, Program::Shell).await?;
    let five = on_laptop.starts_another(&api, Program::Shell).await?;
    on_laptop.splits_beside(&api, &two).await?;
    on_laptop.splits_below(&two, &three).await?;
    on_laptop.opens_a_tab(&four).await?;
    on_laptop.splits_beside(&four, &five).await?;
    on_laptop.pins(&studio, "src/api").await?;
    on_laptop.pins(&studio, "src/web").await?;
    on_laptop.sees_layout(&api, "[api/1 | (api/2 / api/3)] [api/4 | api/5]").await?;

    // On her desktop the same tabs, splits and pins are there.
    let on_desktop = w.person("alice").on(&desktop).connects_to(&studio).await?;
    on_desktop.sees_layout(&api, "[api/1 | (api/2 / api/3)] [api/4 | api/5]").await?;
    on_desktop.sees_the_same_layout_as(&on_laptop, &api).await?;
    on_desktop.sees_pins(&studio, "src/api, src/web").await?;

    // And a pane there scrolls back to what was printed before it attached: on
    // the laptop the shell prints far more than a screen, whose first lines
    // scroll off before the desktop attaches.
    on_laptop.attach(&api).await?;
    on_laptop
        .types(&api, "i=1; while [ $i -le 200 ]; do echo history-$i; i=$((i+1)); done; echo printed-$((100+100))\r")
        .await?;
    on_laptop.sees(&api, "printed-200").await?;
    on_desktop.attaches_with_history(&api, 10_000).await?;
    on_desktop.sees(&api, "printed-200").await?;
    on_desktop.sees_in_history(&api, "history-2").await?;
    on_desktop.sees_in_history(&api, "history-150").await?;

    // She splits there, and pins a third folder onto the first: the laptop
    // shows the new pane within a second, and the group (story 3), with a
    // loaded machine's headroom (`promised`).
    let second = Duration::from_secs(1);
    let six = on_desktop.starts_another(&api, Program::Shell).await?;
    on_desktop.splits_below(&five, &six).await?;
    on_laptop
        .sees_layout(&api, "[api/1 | (api/2 / api/3)] [api/4 | (api/5 / api/6)]")
        .within_promise(second, CHANGE_SHOWN)
        .await?;
    on_desktop.pins(&studio, "src/docs").await?;
    on_desktop.drags_pin_onto(&studio, "src/docs", "src/api").await?;
    on_laptop.sees_pins(&studio, "Group [src/api, src/docs], src/web").within_promise(second, CHANGE_SHOWN).await?;

    // Both split the same pane at the same moment: both splits are kept,
    // one after the other, as the daemon ordered them; both devices agree.
    let seven = on_laptop.starts_another(&api, Program::Shell).await?;
    let eight = on_desktop.starts_another(&api, Program::Shell).await?;
    let (from_laptop, from_desktop) =
        tokio::join!(on_laptop.splits_below(&api, &seven), on_desktop.splits_beside(&api, &eight));
    from_laptop?;
    from_desktop?;
    on_laptop.sees_pane_of(&seven).await?;
    on_laptop.sees_pane_of(&eight).await?;
    on_desktop.sees_the_same_layout_as(&on_laptop, &api).await?;

    // An edit that no longer fits is refused, saying why: the laptop
    // splits a pane the desktop has just closed.
    let pane = on_laptop.sees_pane_of(&eight).await?;
    on_desktop.closes_the_pane_of(&eight).await?;
    on_laptop.sees_no_pane_of(&eight).await?;
    let nine = on_laptop.starts_another(&api, Program::Shell).await?;
    on_laptop.tries_to_split(&pane, &nine).await?;
    on_laptop.is_refused("that pane was closed on desktop").await?;
    on_desktop.sees_the_same_layout_as(&on_laptop, &api).await?;
    Ok(())
}
