use super::HandoverSource;
use crate::Daemon;
use crate::conn::Conn;
use crate::sessions_saved::StartedAs;
use crate::start_terminal::{StartProgram, source::StartSource};
use crate::terminal::{Terminal, held_size};
use std::path::PathBuf;
use yori_proto::ServerMsg;
use yori_proto::agent_handover::{Ask, Fingerprint, Refusal, Reply, Source, SourceAddress, Start, Target};

impl Daemon {
    pub(crate) async fn agent_handover(&self, conn: &Conn, id: u64, ask: Ask) -> ServerMsg {
        let reply = match ask {
            Ask::Observe(address) => self.observe_agent_handover(conn, address).await,
            Ask::Start(request) => self.start_agent_handover(conn, request).await,
            Ask::Paste(paste) => self.paste_agent_handover(conn, paste).await,
        };
        ServerMsg::AgentHandover { id, reply }
    }

    async fn observe_agent_handover(&self, conn: &Conn, address: SourceAddress) -> Reply {
        if !conn.grant.owns_machine() {
            return Reply::Refused(Refusal::NotOwner);
        }
        match HandoverSource::observe(self, conn, address).await {
            Ok(source) => Reply::Source(source.descriptor().clone()),
            Err(_) => Reply::Refused(Refusal::SourceUnavailable),
        }
    }

    async fn start_agent_handover(&self, conn: &Conn, request: Start) -> Reply {
        if !conn.grant.owns_machine() {
            return Reply::Refused(Refusal::NotOwner);
        }
        let size = match held_size(request.cols, request.rows) {
            Ok(size) => size,
            Err(_) => return Reply::Refused(Refusal::InvalidRequest),
        };
        let source = match HandoverSource::reviewed(self, conn, request.source, request.command).await {
            Ok(source) => source,
            Err(reason) => return Reply::Refused(reason),
        };
        let holder = match self.current_holder().await {
            Ok(holder) => holder,
            Err(_) => return Reply::Refused(Refusal::StartFailed),
        };
        let caps = &holder.hello.capabilities;
        if !caps.iter().any(|name| name == yori_proto::capability::CHECKED_SPAWN)
            || !caps.iter().any(|name| name == yori_proto::capability::CHECKED_PTY_PASTE)
        {
            return Reply::Refused(Refusal::Unsupported);
        }
        self.launch_agent_handover(conn, source, (size, request.keep)).await
    }

    async fn launch_agent_handover(
        &self,
        conn: &Conn,
        source: HandoverSource,
        (size, keep): ((u16, u16), bool),
    ) -> Reply {
        let (base, descriptor, program) = match prepared_program(self, source, size, keep).await {
            Ok(plan) => plan,
            Err(reason) => return Reply::Refused(reason),
        };
        let begin = |sessions: &mut crate::session::Sessions| Ok((sessions.begin_new(&base, None)?, ()));
        let (place, (), _begun, _conversation) = match self.begin_conversation(None, begin) {
            Ok(begun) => begun,
            Err(_) => return Reply::Refused(Refusal::StartFailed),
        };
        let started =
            StartedAs { by: conn.starter(), name: conn.name.clone(), parent: None, outlive: false, conversation: None };
        let _written = match self.write_down(&place, &program.command, &program.cwd, keep, &started).await {
            Ok(written) => written,
            Err(_) => return Reply::Refused(Refusal::StartFailed),
        };
        match self.start_checked(place, conn, program).await {
            Ok(terminal) => started_reply(&terminal, descriptor),
            Err(crate::start_terminal::checked::StartFailure::Refused(_)) => Reply::Refused(Refusal::StartFailed),
            Err(crate::start_terminal::checked::StartFailure::Uncertain) => Reply::StartUncertain,
        }
    }
}

async fn prepared_program(
    daemon: &Daemon,
    source: HandoverSource,
    size: (u16, u16),
    keep: bool,
) -> Result<(String, Source, StartProgram), Refusal> {
    let descriptor = source.descriptor().clone();
    let folder = descriptor.address.folder().to_owned();
    let naming = PathBuf::from(&folder);
    let base = tokio::task::spawn_blocking(move || crate::session::automatic_base(Some(&naming)))
        .await
        .map_err(|_| Refusal::StartFailed)?;
    let command = source.command().ok_or(Refusal::InvalidRequest)?.argv();
    source.recheck(daemon).await.map_err(|_| Refusal::SourceChanged)?;
    let mut program = StartProgram::new(Some(command), Some(folder), size, keep);
    program.checked_folder = Some(source.directory().clone());
    program.source = Some(StartSource::Handover(source));
    Ok((base, descriptor, program))
}

fn started_reply(terminal: &Terminal, source: Source) -> Reply {
    let Some(hash) = terminal.token_hash() else { return Reply::StartUncertain };
    Reply::Started(Target {
        session: terminal.session(),
        terminal: terminal.id(),
        source,
        launch: Fingerprint::read(&hash.0).expect("launch hashes have the protocol fingerprint length"),
    })
}
