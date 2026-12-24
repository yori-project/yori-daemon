use crate::Daemon;
use crate::conn::Conn;
use crate::grant::{RecordedStarter, Starter};
use crate::holder::sweep::TokenHash;
use crate::link::Link;
use crate::session::Sessions;
use crate::terminal::Terminal;
use anyhow::{Context as _, Result, ensure};
use std::sync::Arc;
use yori_net::PublicKey;

pub(crate) struct CheckedSource {
    caller: Conn,
    terminal: Arc<Terminal>,
    link: Arc<Link>,
    starter: RecordedStarter,
    session: u64,
    process: u32,
    hash: TokenHash,
}

impl CheckedSource {
    pub(crate) fn lookup(daemon: &Daemon, conn: &Conn, address: &str) -> Result<Self> {
        owner(daemon, conn)?;
        let id = yori_proto::parse_id(address).context("the source needs a stable terminal ID")?;
        let terminal = daemon.terminal_by_id(id).context("the source terminal is no longer available")?;
        ensure!(current_owner(daemon, terminal.started_by()), "the source was not started by a current machine owner");
        available(&daemon.sessions.lock().unwrap(), &terminal)?;
        Ok(Self {
            caller: conn.clone(),
            link: terminal.link(),
            starter: terminal.started_by(),
            session: terminal.session(),
            process: terminal.program_session().context("the source program is unknown")?,
            hash: terminal.token_hash().context("the source launch is unknown")?,
            terminal,
        })
    }

    pub(crate) fn check(&self, daemon: &Daemon) -> Result<()> {
        self.check_authority(daemon)?;
        self.check_locked(daemon, &daemon.sessions.lock().unwrap())
    }

    pub(crate) fn check_authority(&self, daemon: &Daemon) -> Result<()> {
        owner(daemon, &self.caller)?;
        ensure!(current_owner(daemon, self.starter), "the source was not started by a current machine owner");
        Ok(())
    }

    pub(crate) fn check_locked(&self, daemon: &Daemon, sessions: &Sessions) -> Result<()> {
        daemon.not_handing_over()?;
        let current = sessions
            .get(self.session)
            .and_then(|session| session.terminals().iter().find(|terminal| terminal.id() == self.terminal.id()))
            .context("the source terminal ended meanwhile")?;
        available(sessions, current)?;
        ensure!(
            Arc::ptr_eq(current, &self.terminal)
                && Arc::ptr_eq(&current.link(), &self.link)
                && current.session() == self.session
                && current.started_by() == self.starter
                && current.token_hash() == Some(self.hash)
                && current.program_session() == Some(self.process),
            "the source terminal changed while preparing its new session"
        );
        Ok(())
    }

    pub(crate) fn process(&self) -> u32 {
        self.process
    }

    pub(crate) fn token_hash(&self) -> TokenHash {
        self.hash
    }

    pub(crate) fn terminal(&self) -> &Arc<Terminal> {
        &self.terminal
    }

    pub(crate) fn require_session(&self, session: u64) -> Result<()> {
        ensure!(self.session == session, "the source terminal belongs to another session");
        Ok(())
    }
}

fn owner(daemon: &Daemon, conn: &Conn) -> Result<()> {
    daemon.not_handing_over()?;
    ensure!(
        conn.grant.owns_machine()
            && current_owner(daemon, RecordedStarter::Named(conn.starter()))
            && conn.hangup.borrow().is_none(),
        "only a current machine owner can start from a source terminal"
    );
    Ok(())
}

fn available(sessions: &Sessions, terminal: &Terminal) -> Result<()> {
    ensure!(
        terminal.is_running() && !terminal.is_unreachable() && terminal.link().is_open() && !terminal.link().is_cut(),
        "the source terminal is not running in a reachable holder"
    );
    ensure!(!sessions.is_shared(terminal.session()), "only private sessions can be used as a source");
    Ok(())
}

fn current_owner(daemon: &Daemon, starter: RecordedStarter) -> bool {
    if daemon.identity.set_aside().is_some() {
        return false;
    }
    match starter {
        RecordedStarter::Named(Starter::ThisMachine) => daemon.identity.read(|_| ()).is_some(),
        RecordedStarter::Named(Starter::Key(bytes)) => {
            let changing = daemon.trust.changing_keys.lock().unwrap().contains(&bytes);
            !changing
                && PublicKey::from_bytes(bytes)
                    .ok()
                    .and_then(|key| daemon.identity.trusted(&key))
                    .is_some_and(|trusted| trusted.owner)
        }
        _ => false,
    }
}
