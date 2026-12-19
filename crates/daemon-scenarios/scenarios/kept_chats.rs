//! Reboot a machine with several interactive agents in the same folder.

use crate::prelude::*;
use yori_scenario::poll;

const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const SECOND: &str = "22222222-2222-4222-8222-222222222222";
const THIRD: &str = "33333333-3333-4333-8333-333333333333";
const FOURTH: &str = "44444444-4444-4444-8444-444444444444";

/// S-150: kept chats resume in their own panes after reboot.
#[scenario(id = "S-150", tags = ["persist", "protocol"])]
async fn kept_chats_resume_in_their_own_panes(w: &mut World) -> Result<()> {
    let studio = w.machine("studio").await?;
    for name in ["claude", "codex", "agy"] {
        std::os::unix::fs::symlink(std::env::current_exe()?, studio.home().join(".bin").join(name))?;
    }
    let alice = w.person("alice").owner_on(&studio).await?;
    let one = alice.start(&studio, "project", Program::Shell).await?;
    let two = alice.starts_another(&one, Program::Shell).await?;
    let three = alice.starts_another(&one, Program::Shell).await?;
    let same_agent = alice.starts_another(&one, Program::Shell).await?;
    let picker = alice.starts_another(&one, Program::Shell).await?;
    let no_picker = alice.starts_another(&one, Program::Shell).await?;
    let exited = alice.starts_another(&one, Program::Shell).await?;
    for (pane, command) in [
        (&one, format!("exec claude --session-id {FIRST}")),
        (&two, "codex".into()),
        (&three, "agy".into()),
        (&same_agent, "codex".into()),
        (&picker, "codex".into()),
        (&no_picker, "agy".into()),
        (&exited, "claude; echo returned-$((2+2))".into()),
    ] {
        alice.keeps(pane).await?;
        alice.attach(pane).await?;
        alice.types(pane, &format!("{command}\r")).await?;
        alice.sees(pane, "agent start [").await?;
    }
    wait_for_agents(&studio, 7).await?;
    for (pane, id) in [(&two, SECOND), (&three, THIRD), (&same_agent, FOURTH)] {
        alice.types(pane, &format!("remember {id}\r")).await?;
        alice.sees(pane, &format!("agent remembered {id}")).await?;
    }
    alice.types(&exited, "quit\r").await?;
    alice.sees(&exited, "returned-4").await?;
    wait_for_agents(&studio, 6).await?;
    studio.keeps_its_state_private().await?;
    studio.restarts_onto_a_new_build().await?;
    let bob = w.person("bob").owner_on(&studio).await?;
    bob.attach(&one).await?;
    bob.sees(&one, &format!("agent start [--session-id {FIRST}]")).await?;
    studio.reboots().await?;
    let carol = w.person("carol").owner_on(&studio).await?;
    for (pane, args) in [
        (&one, format!("--resume {FIRST}")),
        (&two, format!("resume {SECOND}")),
        (&three, format!("--resume {THIRD}")),
        (&same_agent, format!("resume {FOURTH}")),
        (&picker, "resume".into()),
    ] {
        carol.sees_listed_kept(pane).await?;
        carol.attach(pane).await?;
        carol.sees(pane, &format!("agent start [{args}]")).await?;
    }
    for pane in [&exited, &no_picker] {
        carol.attach(pane).await?;
        carol.types(pane, "echo restored-$((3+4))\r").await?;
        carol.sees(pane, "restored-7").await?;
    }
    // A resumed conversation has its own reservation in the sessions file.
    // That reservation must not prevent the next recovery.
    wait_for_agents(&studio, 5).await?;
    studio.reboots().await?;
    let dana = w.person("dana").owner_on(&studio).await?;
    dana.attach(&one).await?;
    dana.sees(&one, &format!("agent start [--resume {FIRST}]")).await?;
    Ok(())
}

async fn wait_for_agents(studio: &Machine, expected: usize) -> Result<()> {
    let dir = studio.home().join("state/kept-chats");
    poll(CHECK_TIMEOUT, || async {
        let files = std::fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
        let active = files.iter().filter(|f| f.path().extension().is_some_and(|e| e == "active")).count();
        anyhow::ensure!(active == expected, "expected {expected} foreground agents, found {active}");
        Ok(())
    })
    .await
}
