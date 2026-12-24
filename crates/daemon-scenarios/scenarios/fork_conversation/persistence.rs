//! S-182 distinguishes adopted programs from new launches of the same kept terminals.

use super::{Owner, Sources};
use crate::prelude::*;
use anyhow::Context as _;
use yori_daemon::holder::sweep::TokenHash;
use yori_daemon::state::{self, Loaded};
use yori_scenario::poll;

pub(super) async fn check(
    w: &mut World,
    owner: &Owner<'_>,
    sources: &Sources,
    first: &Terminal,
    second: &Terminal,
) -> Result<()> {
    let studio = owner.machine;
    let mut survivors = Survivors::capture(owner, sources, [first, second]).await?;
    owner.client.close().await;
    survivors.check_planned_restart(w, studio).await?;

    let mut child = survivors.prepare_after_crash(w, studio, sources).await?;
    child.check_recovery(w, studio, first).await
}

struct Survivors<'a> {
    agents: [LiveAgent<'a>; 4],
    holders: Vec<u32>,
    forks: [&'a Terminal; 2],
}

impl<'a> Survivors<'a> {
    async fn capture(owner: &Owner<'_>, sources: &'a Sources, forks: [&'a Terminal; 2]) -> Result<Self> {
        let alice = owner.person;
        let [first, second] = forks;
        // Each agent has answered one inspect. All but the Claude source also received a hook command.
        let agents = [
            LiveAgent::capture(alice, &sources.codex, "codex", 2).await?,
            LiveAgent::capture(alice, &sources.claude, "claude", 1).await?,
            LiveAgent::capture(alice, first, "codex", 2).await?,
            LiveAgent::capture(alice, second, "claude", 2).await?,
        ];
        let holders = owner.machine.holder_pids();
        anyhow::ensure!(!holders.is_empty(), "missing holders before restart");
        Ok(Self { agents, holders, forks })
    }

    async fn check_planned_restart(&mut self, w: &mut World, studio: &Machine) -> Result<()> {
        studio.restarts_onto_a_new_build().await?;
        let bob = w.person("bob").owner_on(studio).await?;
        let restarted = Owner::connect(studio, &bob).await?;
        self.check_adoption(&restarted).await?;
        restarted.client.close().await;
        Ok(())
    }

    async fn prepare_after_crash(
        &mut self,
        w: &mut World,
        studio: &Machine,
        sources: &Sources,
    ) -> Result<Launches<'a>> {
        studio.daemon_crashes().await?;
        studio.daemon_starts_again().await?;
        let carol = w.person("carol").owner_on(studio).await?;
        let recovered = Owner::connect(studio, &carol).await?;
        self.check_adoption(&recovered).await?;
        carol.attach(&sources.agy).await?;
        recovered.prepare_recovery(sources).await?;
        let [_, known_child] = self.forks;
        let child = Launches::capture(&recovered, known_child).await?;
        recovered.client.close().await;
        Ok(child)
    }

    async fn check_adoption(&mut self, owner: &Owner<'_>) -> Result<()> {
        anyhow::ensure!(owner.machine.holder_pids() == self.holders, "holders changed during daemon adoption");
        for agent in &mut self.agents {
            agent.check(owner.person).await?;
        }
        let sessions = owner.client.sessions_now();
        // Each source and fork has its own session, as does the unsupported agent.
        anyhow::ensure!(sessions.len() == self.agents.len() + 1, "unexpected session count after adoption");
        for fork in self.forks {
            let session = sessions.iter().find(|s| s.name == fork.session()).context("missing fork session")?;
            anyhow::ensure!(!session.shared, "fork session became shared");
            let [pane] = session.terminals.as_slice() else { anyhow::bail!("expected just the fork") };
            anyhow::ensure!(
                pane.keep && pane.conversation.is_none() && !super::contains_parent(&pane.command),
                "invalid fork listing"
            );
            super::check_history(owner.person, fork).await?;
        }
        super::check_records(owner.machine)
    }
}

struct LiveAgent<'a> {
    pane: &'a Terminal,
    ids: (u64, u64),
    name: &'static str,
    pid: String,
    inputs: usize,
}

impl<'a> LiveAgent<'a> {
    async fn capture(person: &Person, pane: &'a Terminal, name: &'static str, inputs: usize) -> Result<Self> {
        let ids = person.ids_of(pane).await?;
        let pid = super::pid_after(&person.screen(pane).context("missing agent screen")?, "agent pid ")?;
        Ok(Self { pane, ids, name, pid, inputs })
    }

    async fn check(&mut self, person: &Person) -> Result<()> {
        anyhow::ensure!(person.ids_of(self.pane).await? == self.ids, "session or terminal replaced for {}", self.pane);
        person.attach(self.pane).await?;
        // A replayed screen cannot answer the next input with the original pid.
        self.inputs += 1;
        person.types(self.pane, "inspect\r").await?;
        let reply = format!("agent {:?} input {} from {}\n", self.name, self.inputs, self.pid);
        person.sees(self.pane, &reply).await
    }
}

struct Launches<'a> {
    pane: &'a Terminal,
    ids: (u64, u64),
    hashes: Vec<TokenHash>,
}

impl<'a> Launches<'a> {
    async fn capture(owner: &Owner<'_>, pane: &'a Terminal) -> Result<Self> {
        let ids = owner.person.ids_of(pane).await?;
        let mut launches = Self { pane, ids, hashes: Vec::new() };
        launches.check_new_token(owner.machine, owner.person).await?;
        Ok(launches)
    }

    async fn check_recovery(&mut self, w: &mut World, studio: &Machine, unknown: &Terminal) -> Result<()> {
        studio.reboots().await?;
        let dana = w.person("dana").owner_on(studio).await?;
        check_shell(&dana, unknown).await?;
        self.check_resume(studio, &dana).await?;

        studio.reboots().await?;
        let erin = w.person("erin").owner_on(studio).await?;
        self.check_resume(studio, &erin).await?;
        let mut parent = super::CLAUDE.to_owned();
        parent[..1].make_ascii_uppercase();
        super::remember(&erin, self.pane, &parent).await?;
        self.check_shell_fallback(w, studio).await
    }

    async fn check_shell_fallback(&mut self, w: &mut World, studio: &Machine) -> Result<()> {
        studio.reboots().await?;
        let finn = w.person("finn").owner_on(studio).await?;
        check_shell(&finn, self.pane).await?;
        self.check_new_token(studio, &finn).await?;
        super::check_records(studio)
    }

    async fn check_resume(&mut self, studio: &Machine, person: &Person) -> Result<()> {
        let child = super::CHILD;
        person.attach(self.pane).await?;
        person.sees(self.pane, &format!("agent start [--resume {child}]")).await?;
        person.types(self.pane, "inspect\r").await?;
        person.sees(self.pane, "agent \"claude\" input 1 from ").await?;
        person.sees(self.pane, &format!("argv [\"--resume\", \"{child}\"]")).await?;
        person.never_saw(self.pane, "--fork-session")?;
        person.never_saw(self.pane, super::CLAUDE)?;
        super::wait_for_agents(studio, 1).await?;
        self.check_new_token(studio, person).await?;
        super::check_records(studio)
    }

    async fn check_new_token(&mut self, studio: &Machine, person: &Person) -> Result<()> {
        person.sees_listed_kept(self.pane).await?;
        anyhow::ensure!(person.ids_of(self.pane).await? == self.ids, "kept fork changed identity");
        // The sessions file is written asynchronously. Wait for this launch's hash to reach disk.
        let recorded = poll(CHECK_TIMEOUT, || async {
            let home = studio.home().to_owned();
            let ids = self.ids;
            let hash = tokio::task::spawn_blocking(move || token_hash(&home, ids)).await??;
            anyhow::ensure!(!self.hashes.contains(&hash), "kept fork reused an earlier token");
            Ok(hash)
        });
        let launch = self.hashes.len() + 1;
        let hash =
            person.step(format!("checks a distinct token hash for launch {launch} of {}", self.pane), recorded).await?;
        self.hashes.push(hash);
        Ok(())
    }
}

fn token_hash(home: &std::path::Path, ids: (u64, u64)) -> Result<TokenHash> {
    let Loaded::Read { value, .. } = state::load_sessions(home)? else { anyhow::bail!("no sessions file") };
    value
        .sessions
        .iter()
        .find(|s| s.id == ids.0)
        .and_then(|s| s.terminals.iter().find(|t| t.id == ids.1))
        .and_then(|t| t.token_hash)
        .context("missing token hash for kept fork")
}

async fn check_shell(person: &Person, pane: &Terminal) -> Result<()> {
    person.attach(pane).await?;
    person.types(pane, "echo shell-$((6*7))\r").await?;
    person.sees(pane, "shell-42").await?;
    person.never_saw(pane, "agent start [")
}
