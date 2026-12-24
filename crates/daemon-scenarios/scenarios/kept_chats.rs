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
    install_agents(&studio)?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let panes = Panes::open(&alice, &studio).await?;
    panes.prepare_chats(&alice, &studio).await?;
    check_handover(w, &studio, &panes.direct).await?;
    studio.reboots().await?;
    let carol = w.person("carol").owner_on(&studio).await?;
    panes.check_recovery(&carol).await?;
    check_second_reboot(w, &studio, &panes.direct).await
}

/// Only the scratch machine's PATH sees these names for the Rust stand-in.
pub(super) fn install_agents(studio: &Machine) -> Result<()> {
    for name in ["claude", "codex", "agy"] {
        std::os::unix::fs::symlink(std::env::current_exe()?, studio.home().join(".bin").join(name))?;
    }
    Ok(())
}

struct Panes {
    direct: Terminal,
    codex: Terminal,
    agy: Terminal,
    other_codex: Terminal,
    picker: Terminal,
    no_picker: Terminal,
    exited: Terminal,
}

impl Panes {
    async fn open(alice: &Person, studio: &Machine) -> Result<Self> {
        let direct = alice.start(studio, "project", Program::Shell).await?;
        Ok(Self {
            codex: alice.starts_another(&direct, Program::Shell).await?,
            agy: alice.starts_another(&direct, Program::Shell).await?,
            other_codex: alice.starts_another(&direct, Program::Shell).await?,
            picker: alice.starts_another(&direct, Program::Shell).await?,
            no_picker: alice.starts_another(&direct, Program::Shell).await?,
            exited: alice.starts_another(&direct, Program::Shell).await?,
            direct,
        })
    }

    async fn start_agents(&self, alice: &Person) -> Result<()> {
        for (pane, command) in [
            (&self.direct, format!("exec claude --session-id {FIRST}")),
            (&self.codex, "codex".into()),
            (&self.agy, "agy".into()),
            (&self.other_codex, "codex".into()),
            (&self.picker, "codex".into()),
            (&self.no_picker, "agy".into()),
            (&self.exited, "claude; echo returned-$((2+2))".into()),
        ] {
            alice.keeps(pane).await?;
            alice.attach(pane).await?;
            alice.types(pane, &format!("{command}\r")).await?;
            alice.sees(pane, "agent start [").await?;
        }
        Ok(())
    }

    async fn prepare_chats(&self, alice: &Person, studio: &Machine) -> Result<()> {
        self.start_agents(alice).await?;
        wait_for_agents(studio, 7).await?;
        for (pane, id) in [(&self.codex, SECOND), (&self.agy, THIRD), (&self.other_codex, FOURTH)] {
            alice.types(pane, &format!("remember {id}\r")).await?;
            alice.sees(pane, &format!("agent remembered {id}")).await?;
        }
        alice.types(&self.exited, "quit\r").await?;
        alice.sees(&self.exited, "returned-4").await?;
        wait_for_agents(studio, 6).await
    }

    async fn check_recovery(&self, carol: &Person) -> Result<()> {
        for (pane, args) in [
            (&self.direct, format!("--resume {FIRST}")),
            (&self.codex, format!("resume {SECOND}")),
            (&self.agy, format!("--resume {THIRD}")),
            (&self.other_codex, format!("resume {FOURTH}")),
            (&self.picker, "resume".into()),
        ] {
            carol.sees_listed_kept(pane).await?;
            carol.attach(pane).await?;
            carol.sees(pane, &format!("agent start [{args}]")).await?;
        }
        for pane in [&self.exited, &self.no_picker] {
            carol.attach(pane).await?;
            carol.types(pane, "echo restored-$((3+4))\r").await?;
            carol.sees(pane, "restored-7").await?;
        }
        Ok(())
    }
}

async fn check_handover(w: &mut World, studio: &Machine, direct: &Terminal) -> Result<()> {
    studio.keeps_its_state_private().await?;
    studio.restarts_onto_a_new_build().await?;
    let bob = w.person("bob").owner_on(studio).await?;
    bob.attach(direct).await?;
    bob.sees(direct, &format!("agent start [--session-id {FIRST}]")).await?;
    Ok(())
}

async fn check_second_reboot(w: &mut World, studio: &Machine, direct: &Terminal) -> Result<()> {
    // A resumed conversation has its own reservation in the sessions file.
    // That reservation must not prevent the next recovery.
    wait_for_agents(studio, 5).await?;
    studio.reboots().await?;
    let dana = w.person("dana").owner_on(studio).await?;
    dana.attach(direct).await?;
    dana.sees(direct, &format!("agent start [--resume {FIRST}]")).await?;
    Ok(())
}

/// Wait until the holder has observed the foreground changes on this machine.
pub(super) async fn wait_for_agents(studio: &Machine, expected: usize) -> Result<()> {
    let dir = studio.home().join("state/kept-chats");
    poll(CHECK_TIMEOUT, || async {
        let files = std::fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
        let active = files.iter().filter(|f| f.path().extension().is_some_and(|e| e == "active")).count();
        anyhow::ensure!(active == expected, "expected {expected} foreground agents, found {active}");
        Ok(())
    })
    .await
}
