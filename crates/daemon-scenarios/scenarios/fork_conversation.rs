//! Native forks through the client crate against a scratch machine's real daemon.

mod persistence;

use super::kept_chats::{install_agents, wait_for_agents};
use super::printed_pid::pid_after;
use crate::prelude::*;
use anyhow::Context as _;
use yori_client::{Client, ForkError, Options, Size, StartTerminal, TerminalId};
use yori_daemon::state;
use yori_proto::{Conversation, Happened};

const CODEX: &str = "abcdef11-1111-4111-8111-111111111111";
const CLAUDE: &str = "fedcba22-2222-4222-8222-222222222222";
const CHILD: &str = "33333333-3333-4333-8333-333333333333";
const OTHER: &str = "44444444-4444-4444-8444-444444444444";
const NO_ID: &str = "no saved conversation";

/// S-182: an owner forks a conversation in the same folder and keeps both agents running privately.
#[scenario(id = "S-182", tags = ["agents", "persist", "protocol"])]
async fn an_owner_forks_a_conversation(w: &mut World) -> Result<()> {
    let shell = super::fixture_shell::compile(w).await?;
    let studio = w.machine("studio").shell(&shell).await?;
    install_agents(&studio)?;
    let alice = w.person("alice").owner_on(&studio).await?;
    let sources = Sources::open(&alice, &studio).await?;

    let owner = Owner::connect(&studio, &alice).await?;
    let (first, second) = owner.fork_sources(&sources).await?;
    super::fixture_shell::check_captured(&studio)?;
    owner.check_child_ids(&first, &second).await?;
    persistence::check(w, &owner, &sources, &first, &second).await
}

struct Sources {
    codex: Terminal,
    claude: Terminal,
    agy: Terminal,
}

impl Sources {
    async fn open(alice: &Person, studio: &Machine) -> Result<Self> {
        alice.makes_the_folder(studio, "work").await?;
        let codex = start(alice, studio, "first", "codex; echo back-$((2+2))").await?;
        let claude = start(alice, studio, "second", &format!("claude --resume {CLAUDE}")).await?;
        let agy = start(alice, studio, "third", &format!("agy --resume {OTHER}")).await?;
        wait_for_agents(studio, 3).await?;
        Ok(Self { codex, claude, agy })
    }
}

async fn start(alice: &Person, machine: &Machine, session: &str, command: &str) -> Result<Terminal> {
    let source = alice.start(machine, session, Program::Shell).await?;
    alice.attach(&source).await?;
    // Its current folder differs from both the machine's home and the launch folder.
    alice.types(&source, &format!("cd \"$YORI_HOME/work\" && {command}\r")).await?;
    alice.sees(&source, "agent start [").await?;
    Ok(source)
}

async fn remember(alice: &Person, pane: &Terminal, id: &str) -> Result<()> {
    alice.types(pane, &format!("remember {id}\r")).await?;
    alice.sees(pane, &format!("agent remembered {id}")).await
}

struct Owner<'a> {
    machine: &'a Machine,
    person: &'a Person,
    client: Client,
}

impl<'a> Owner<'a> {
    async fn connect(machine: &'a Machine, person: &'a Person) -> Result<Self> {
        let mut options = Options::new(machine.home());
        options.yori = Some("/nonexistent/yori".into());
        options.env = Some(Vec::new());
        Ok(Self { machine, person, client: Client::connect_with(options).await? })
    }

    async fn fork_sources(&self, sources: &Sources) -> Result<(Terminal, Terminal)> {
        self.refused(&sources.agy, "unsupported agent", "cannot fork").await?;
        self.refused(&sources.codex, "no saved ID", NO_ID).await?;
        remember(self.person, &sources.codex, CODEX).await?;
        let first = self.fork(&sources.codex, "codex", &["fork", CODEX]).await?;
        let second = self.fork(&sources.claude, "claude", &["--resume", CLAUDE, "--fork-session"]).await?;
        Ok((first, second))
    }

    async fn check_child_ids(&self, first: &Terminal, second: &Terminal) -> Result<()> {
        wait_for_agents(self.machine, 5).await?;
        self.refused(first, "fork has no ID of its own", NO_ID).await?;
        remember(self.person, first, &CODEX.to_uppercase()).await?;
        self.refused(first, "hook repeated the parent ID", NO_ID).await?;
        remember(self.person, second, CHILD).await
    }

    async fn prepare_recovery(&self, sources: &Sources) -> Result<()> {
        self.check_replacement(&sources.codex).await?;
        check_records(self.machine)?;
        // Neither parent can mask an erroneous resume by still reserving its ID.
        for source in [&sources.codex, &sources.claude, &sources.agy] {
            self.person.ends(source).await?;
            self.person.sees_ended(source).await?;
        }
        self.check_parent_available().await
    }

    fn id(&self, pane: &Terminal) -> Result<TerminalId> {
        Ok(self.client.terminal(pane.address()).context("terminal missing from the listing")?.id)
    }

    async fn refused(&self, pane: &Terminal, why: &str, expected: &str) -> Result<()> {
        self.person
            .step(format!("is refused a fork of {pane} ({why})"), async {
                let before = self.client.sessions_now().len();
                let answer = self.client.fork_conversation(&self.id(pane)?, Size::new(80, 24), false).await;
                let Err(ForkError::Refused(reason)) = answer else {
                    anyhow::bail!("expected a refusal, got {answer:?}")
                };
                anyhow::ensure!(!contains_parent(&reason), "parent ID in refusal for {why}");
                anyhow::ensure!(reason.contains(expected), "unexpected refusal for {why}: {reason}");
                anyhow::ensure!(self.client.sessions_now().len() == before, "a refused fork created a session");
                Ok(())
            })
            .await
    }

    async fn private_target(&self, source: &Terminal, before: &TerminalId) -> Result<Terminal> {
        let size = Size::new(113, 37);
        self.person
            .step(format!("forks {source} into a new private session"), async {
                let started = self.client.fork_conversation(before, size, true).await?;
                // Confirmation can arrive before the listing. Never repeat the fork while waiting.
                let session = yori_scenario::poll(CHECK_TIMEOUT, || async {
                    self.client
                        .sessions_now()
                        .into_iter()
                        .find(|s| s.id == started.session && s.terminals.iter().any(|t| t.id == started.terminal))
                        .context("confirmed fork missing from the listing")
                })
                .await?;
                anyhow::ensure!(!session.shared && session.name != source.session(), "expected a new private session");
                let [pane] = session.terminals.as_slice() else { anyhow::bail!("expected just the fork") };
                anyhow::ensure!(pane.id == started.terminal && &pane.id != before, "wrong terminal forked");
                anyhow::ensure!(
                    pane.keep && pane.size == size,
                    "unexpected fork settings, size {}, keep {}",
                    pane.size,
                    pane.keep
                );
                anyhow::ensure!(pane.conversation.is_none() && !contains_parent(&pane.command), "parent ID in listing");
                Ok(source.in_another_session(&session.name, &pane.name))
            })
            .await
    }

    async fn fork(&self, source: &Terminal, agent: &str, args: &[&str]) -> Result<Terminal> {
        let before = self.id(source)?;
        let pid = pid_after(&self.person.screen(source).context("missing source screen")?, "agent pid ")?;
        let target = self.private_target(source, &before).await?;
        let folder = self.check_target(&target, agent, args).await?;
        check_history(self.person, &target).await?;
        anyhow::ensure!(self.id(source)? == before, "source replaced");
        self.check_source(source, agent, &pid, &folder).await?;
        Ok(target)
    }

    async fn check_target(&self, target: &Terminal, agent: &str, args: &[&str]) -> Result<String> {
        self.person.attach(target).await?;
        self.person.sees(target, "agent start [").await?;
        self.person.types(target, "inspect\r").await?;
        self.person.sees(target, &format!("agent {agent:?} input 1")).await?;
        self.person.sees(target, &format!("argv {args:?}")).await?;
        let folder = format!("folder [{}]", self.machine.home().join("work").canonicalize()?.display());
        self.person.sees(target, &folder).await?;
        Ok(folder)
    }

    async fn check_source(&self, source: &Terminal, agent: &str, pid: &str, folder: &str) -> Result<()> {
        self.person.types(source, "inspect\r").await?;
        let input = if agent == "codex" { 2 } else { 1 };
        self.person.sees(source, &format!("agent {agent:?} input {input} from {pid}")).await?;
        self.person.sees(source, folder).await?;
        self.person.never_saw(source, "--fork-session")?;
        self.person.never_saw(source, "fork ")
    }

    async fn check_replacement(&self, source: &Terminal) -> Result<()> {
        self.person.types(source, "quit\r").await?;
        self.person.sees(source, "back-4").await?;
        wait_for_agents(self.machine, 4).await?;
        self.person.types(source, "mkdir gone && cd gone && codex resume\r").await?;
        self.person.sees(source, "agent start [resume]").await?;
        wait_for_agents(self.machine, 5).await?;
        self.refused(source, "previous process's hook", NO_ID).await?;
        self.refuse_replaced_folder(source).await
    }

    async fn refuse_replaced_folder(&self, source: &Terminal) -> Result<()> {
        remember(self.person, source, OTHER).await?;
        let folder = self.machine.home().join("work/gone");
        std::fs::remove_dir(&folder)?;
        std::fs::create_dir(&folder)?;
        self.refused(source, "another folder at the same path", "folder").await
    }

    async fn check_parent_available(&self) -> Result<()> {
        self.person
            .step("resumes the original while its fork is still running".into(), async {
                let claude = self.machine.home().join(".bin/claude").display().to_string();
                let parent = StartTerminal {
                    session: None,
                    folder: Some(self.machine.home().join("work")),
                    command: Some(vec![claude, "--resume".into(), CLAUDE.into()]),
                    size: Size::new(80, 24),
                    keep: Some(false),
                    conversation: Some(Conversation { program: "claude-code".into(), id: CLAUDE.into() }),
                };
                let started = self.client.start(parent).await?;
                self.client.end(&started.terminal).await?;
                // Leave only the forks' records for the privacy checks after reboot.
                self.client.remove(&started.terminal).await?;
                Ok(())
            })
            .await
    }
}

async fn check_history(alice: &Person, target: &Terminal) -> Result<()> {
    let history = alice.reads_the_session_history_of(target).await?;
    let mut starts = history.iter().filter_map(|e| match &e.what {
        Happened::TerminalStarted { address, command, conversation, .. } if address == target.address() => {
            Some((command, conversation))
        }
        _ => None,
    });
    let (command, conversation) = starts.next().context("no fork recorded")?;
    anyhow::ensure!(starts.next().is_none(), "duplicate fork recorded for {target}");
    anyhow::ensure!(conversation.is_none() && !contains_parent(command), "parent ID in fork history");
    Ok(())
}

fn contains_parent(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains(CODEX) || lower.contains(CLAUDE) || lower.contains(OTHER)
}

fn check_records(machine: &Machine) -> Result<()> {
    for file in [state::sessions_file(machine.home()), state::terminals_file(machine.home())] {
        let bytes = std::fs::read(&file)?;
        anyhow::ensure!(!contains_parent(&String::from_utf8_lossy(&bytes)), "parent ID in {}", file.display());
    }
    Ok(())
}
