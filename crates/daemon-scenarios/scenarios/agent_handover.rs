mod fixture;
mod refusals;

use crate::prelude::*;
use anyhow::{Context as _, ensure};
use fixture::Fixture;
use yori_client::agent_handover::{
    HandoverError, HandoverSource, HandoverSourceRequest, HandoverStarted, ReviewedBrief, StartHandover,
};
use yori_client::{Attachment, Client, Event, Options, Size};

const BRIEF: &str = "reviewed-handover-sentinel αλφα\nnext step\tverify";
const SENTINEL: &str = "reviewed-handover-sentinel";
const PROCESS_CAP: u32 = 4096;

/// S-181: an owner reviews a handover, opens a separate private agent and explicitly pastes without submitting.
#[scenario(id = "S-181", tags = ["agents", "protocol", "cli"])]
async fn an_owner_reviews_a_handover(w: &mut World) -> Result<()> {
    let shell = super::fixture_shell::compile(w).await?;
    let studio = w.machine("studio").shell(&shell).with_process_cap(PROCESS_CAP).await?;
    let alice = w.person("alice").cli().owner_on(&studio).await?;
    let fixture = Fixture::install(&studio).await?;
    let mut options = Options::new(studio.home());
    options.yori = Some("/nonexistent/yori".into());
    options.env = Some(Vec::new());
    let owner = Owner { client: Client::connect_with(options).await?, person: &alice, machine: &studio, fixture };
    let source = owner.source("source").await?;
    refusals::before_launch(w, &owner).await?;
    let reviewed = owner.observe(&source).await?;
    let source_id = reviewed.terminal();
    let source_session = reviewed.session();
    let source_sessions = owner.client.sessions_now().len();
    let launched = owner.launch(reviewed).await?;
    super::fixture_shell::check_captured(&studio)?;
    ensure!(launched.started.terminal != source_id, "handover reused the source terminal");
    ensure!(launched.started.session != source_session, "handover reused the source session");
    let target = owner.target(&source, &launched).await?;
    owner.deliver(&target, &launched).await?;
    owner.source_unchanged(&source, &source_id).await?;
    owner.check_metadata(&target).await?;
    refusals::replaced_target(&owner, &source).await?;
    ensure!(owner.client.sessions_now().len() == source_sessions + 2, "handover unexpectedly retried a launch");
    Ok(())
}

struct Owner<'a> {
    client: Client,
    person: &'a Person,
    machine: &'a Machine,
    fixture: Fixture,
}

impl Owner<'_> {
    async fn source(&self, name: &str) -> Result<Terminal> {
        let source = self.person.start(self.machine, name, Program::Shell).await?;
        self.person
            .types(&source, "cd \"$YORI_HOME/work\"; printf 'source-ready-%s pid %s complete-%s\\n' \"$((2+2))\" \"$$\" \"$((2+2))\"\r")
            .await?;
        self.person.sees(&source, "complete-4").await?;
        Ok(source)
    }

    async fn observe(&self, source: &Terminal) -> Result<HandoverSource> {
        let listed = self.client.terminal(source.address()).context("source missing from listing")?;
        Ok(self
            .client
            .observe_handover_source(HandoverSourceRequest {
                session: listed.session,
                terminal: listed.id,
                folder: self.fixture.folder.clone(),
            })
            .await?)
    }

    async fn launch(&self, source: HandoverSource) -> Result<HandoverStarted, HandoverError> {
        self.client
            .start_handover(StartHandover {
                source,
                command: self.fixture.command(),
                size: Size::new(100, 30),
                keep: false,
            })
            .await
    }

    async fn target(&self, source: &Terminal, launched: &HandoverStarted) -> Result<Terminal> {
        let session = yori_scenario::poll(CHECK_TIMEOUT, || async {
            self.client
                .sessions_now()
                .into_iter()
                .find(|session| {
                    session.id == launched.started.session
                        && session.terminals.iter().any(|terminal| terminal.id == launched.started.terminal)
                })
                .context("confirmed destination not yet listed")
        })
        .await?;
        ensure!(!session.shared && session.terminals.len() == 1, "destination is not separate and private");
        let listed = &session.terminals[0];
        ensure!(!listed.keep, "handover changed the requested keep setting");
        ensure!(launched.target.terminal() == listed.id, "paste binding names another destination");
        ensure!(launched.target.folder() == self.fixture.folder, "destination binding changed folder");
        let target = source.in_another_session(&session.name, &listed.name);
        self.person.attach(&target).await?;
        self.person.sees(&target, "handover-ready").await?;
        self.person.sees(&target, &format!("folder [{}]", self.fixture.folder.display())).await?;
        Ok(target)
    }

    async fn deliver(&self, target: &Terminal, launched: &HandoverStarted) -> Result<()> {
        let _driving = self.driving(launched).await?;
        let mut expected = self.fixture.barrier(self.person, target, Vec::new()).await?;
        self.person
            .step("confirms the visible agent prompt and explicitly pastes the reviewed brief".into(), async {
                let receipt = self.client.paste_handover(&launched.target, brief()?).await?;
                ensure!(receipt.bytes_written as usize == BRIEF.len(), "incorrect brief byte receipt");
                Ok(())
            })
            .await?;
        expected.extend_from_slice(b"\x1b[200~");
        expected.extend_from_slice(BRIEF.as_bytes());
        expected.extend_from_slice(b"\x1b[201~");
        let expected = self.fixture.barrier(self.person, target, expected).await?;
        let replay = self.client.paste_handover(&launched.target, brief()?).await;
        ensure!(matches!(replay, Err(HandoverError::Refused(_))), "duplicate paste was not refused: {replay:?}");
        self.fixture.barrier(self.person, target, expected).await?;
        self.person.never_saw(target, SENTINEL)?;
        Ok(())
    }

    async fn driving(&self, launched: &HandoverStarted) -> Result<Attachment> {
        let mut attachment = self.client.attach(&launched.started.terminal, Size::new(80, 24)).await?;
        attachment.take()?;
        tokio::time::timeout(CHECK_TIMEOUT, async move {
            while let Some(event) = attachment.next().await {
                match event {
                    Event::Driver(Some(driver)) if driver.is_you => return Ok(attachment),
                    Event::Error(reason) => anyhow::bail!("originating attachment failed: {reason}"),
                    Event::Exited(_) | Event::Lost | Event::Detached(_) => anyhow::bail!("destination ended"),
                    _ => {}
                }
            }
            anyhow::bail!("originating attachment closed before driving")
        })
        .await?
    }

    async fn source_unchanged(&self, source: &Terminal, id: &yori_client::TerminalId) -> Result<()> {
        let screen = self.person.screen(source).context("source screen missing")?;
        let pid = super::printed_pid::pid_after(&screen, "source-ready-4 pid ")?;
        self.person.types(source, "printf 'source-alive-%s\\n' \"$$\"\r").await?;
        self.person.sees(source, &format!("source-alive-{pid}")).await?;
        ensure!(&self.client.terminal(source.address()).context("source vanished")?.id == id, "source replaced");
        self.person.never_saw(source, SENTINEL)
    }

    async fn check_metadata(&self, target: &Terminal) -> Result<()> {
        let sessions = self.client.sessions_now();
        ensure!(!format!("{sessions:?}").contains(SENTINEL), "brief leaked into listing");
        let listed = self.client.terminal(target.address()).context("destination missing from listing")?;
        let history = self.client.session_history(&listed.session, None, yori_proto::MAX_HISTORY_PAGE).await?;
        ensure!(!format!("{history:?}").contains(SENTINEL), "brief leaked into event metadata");
        self.fixture.check_metadata(self.machine, SENTINEL)
    }
}

fn brief() -> Result<ReviewedBrief> {
    ReviewedBrief::new(BRIEF.to_owned()).map_err(|reason| anyhow::anyhow!("invalid fixture brief: {reason:?}"))
}
