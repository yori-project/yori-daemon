//! A call owns the connection it verified. Only later calls can use a replacement.

use anyhow::{Context as _, Result, ensure};
use std::sync::Arc;
use tokio::sync::Mutex;
use yori_client::{Client, Dials, Error, Options, TerminalId, TerminalState};

const NEED_TERMINAL: &str = "yori mcp requires a live Yori terminal (YORI_TERMINAL_TOKEN missing or invalid)";

pub(crate) struct Caller {
    options: Option<Options>,
    session: Mutex<Session>,
}

#[derive(Default)]
struct Session {
    terminal: Option<TerminalId>,
    client: Option<Arc<Client>>,
}

impl Caller {
    pub(crate) fn new(dials: &Dials) -> Result<Self> {
        let token = std::env::var_os(yori_daemon::holder::sweep::TOKEN_VAR)
            .filter(|v| !v.is_empty() && !v.to_string_lossy().contains("${"));
        if token.is_none() && std::env::var_os("YORI_HOME").is_none() {
            return Ok(Self { options: None, session: Mutex::default() });
        }
        let home = crate::home::path()?;
        ensure!(
            home.is_absolute() && !home.to_string_lossy().contains("${"),
            "YORI_HOME must be an absolute, expanded path"
        );
        let options = token.map(|_| {
            let mut options = Options::new(home);
            options.dials = dials.clone();
            options.name = Some(crate::user_name());
            options
        });
        Ok(Self { options, session: Mutex::default() })
    }

    pub(crate) async fn verified(&self) -> Result<Arc<Client>> {
        let options = self.options.as_ref().context(NEED_TERMINAL)?;
        let mut session = self.session.lock().await;
        // Only the side-effect-free Caller query may be retried.
        if let Some(client) = session.client.clone() {
            match client.caller().await {
                Err(Error::Disconnected) => session.client = None,
                answer => {
                    session.check(&client, answer?.context(NEED_TERMINAL)?.id)?;
                    return Ok(client);
                }
            }
        }
        let client = Arc::new(Client::connect_once(options.clone()).await?);
        let id = client.caller().await?.context(NEED_TERMINAL)?.id;
        session.check(&client, id)?;
        session.client = Some(client.clone());
        Ok(client)
    }
}

impl Session {
    fn check(&mut self, client: &Client, id: TerminalId) -> Result<()> {
        let terminal = client.terminal(id.as_str()).context(NEED_TERMINAL)?;
        ensure!(matches!(terminal.state, TerminalState::Running), NEED_TERMINAL);
        self.pin(id)
    }

    fn pin(&mut self, id: TerminalId) -> Result<()> {
        ensure!(self.terminal.as_ref().is_none_or(|expected| *expected == id), "the calling terminal changed");
        self.terminal = Some(id);
        Ok(())
    }
}

#[test]
fn a_replacement_must_resolve_the_original_terminal() {
    let mut session = Session::default();
    let original = TerminalId::new("#1");
    session.pin(original.clone()).unwrap();
    assert!(session.pin(TerminalId::new("#2")).is_err());
    session.pin(original).unwrap();
}
