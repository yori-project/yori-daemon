//! What a [`Client`] asks as an orchestrator: the terminal it
//! was made from, helpers started, typed into and read as an agent does,
//! and waits on terminals from the list's events alone.

use crate::{AgentState, Client, Error, Session, TerminalId, TerminalState, orchestrate, v17};

impl Client {
    /// The terminal this client's connection was made from, as its daemon
    /// found it from the connecting process: `None` from
    /// outside every terminal there. Requests of this client act with that
    /// terminal's starter's authority.
    pub async fn caller(&self) -> Result<Option<orchestrate::Placed>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.caller().await }).await?
    }

    /// Start a helper of the terminal this client's connection was made
    /// from: in its session, started by its starter, ending
    /// with its program unless `run.outlive`. Returns once it is listed,
    /// or how the daemon refused it.
    pub async fn run(&self, run: orchestrate::Run) -> Result<Result<orchestrate::Ran, orchestrate::Refusal>, Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.run(run).await }).await?
    }

    /// Type `text` into `terminal` (an address or an id) as an agent does, then
    /// Enter unless `enter` is false: once nobody has typed into it for a
    /// second (at most 30 s), and only while this client's person drives it or
    /// nobody does; never taking control. Returns once it was delivered, or how
    /// the daemon refused it.
    pub async fn send(
        &self,
        terminal: &str,
        text: String,
        enter: bool,
    ) -> Result<Result<(), orchestrate::Refusal>, Error> {
        let (core, terminal) = (self.core.clone(), terminal.to_string());
        self.runtime.run(async move { core.send(&terminal, text, enter).await }).await?
    }

    /// Press `keys` in `terminal` as an agent does ([`Client::send`]'s
    /// rules): the daemon encodes them in its modes now.
    pub async fn keys(
        &self,
        terminal: &str,
        keys: orchestrate::Keys,
    ) -> Result<Result<(), orchestrate::Refusal>, Error> {
        let (core, terminal) = (self.core.clone(), terminal.to_string());
        self.runtime.run(async move { core.keys(&terminal, keys).await }).await?
    }

    /// `terminal`'s screen as text, with the newest `history` lines of its
    /// scrollback before it, without attaching it: nothing
    /// of who is there changes.
    pub async fn read(
        &self,
        terminal: &str,
        history: u32,
    ) -> Result<Result<orchestrate::ScreenText, orchestrate::Refusal>, Error> {
        let (core, terminal) = (self.core.clone(), terminal.to_string());
        self.runtime.run(async move { core.read(&terminal, history).await }).await?
    }

    /// Wait on `terminals`, from the list's events alone:
    /// each until a turn owed since it was last asked has ended, it needs
    /// a person, failed, or ended ([`orchestrate::settled`]); all of them
    /// until each is so, or as soon as one needs a person or failed; any
    /// still waited on when `within` has passed is
    /// [`orchestrate::Waited::TimedOut`]. One that leaves the list has
    /// ended. Each terminal's outcome, in the order given.
    pub async fn wait(
        &self,
        terminals: &[TerminalId],
        within: std::time::Duration,
    ) -> Result<Vec<(TerminalId, orchestrate::Waited)>, Error> {
        let mut list = self.core.subscribe();
        let terminals = terminals.to_vec();
        self.runtime
            .run(async move {
                let deadline = tokio::time::Instant::now() + within;
                loop {
                    let now: Vec<(TerminalId, Option<orchestrate::Waited>)> = {
                        let sessions = list.borrow_and_update();
                        let of = |id: &TerminalId| match v17::sessions::find(&sessions, id.as_str()) {
                            Some(t) => orchestrate::settled(t),
                            None => Some(orchestrate::Waited::Exited(None)),
                        };
                        terminals.iter().map(|id| (id.clone(), of(id))).collect()
                    };
                    let over = now.iter().all(|(_, w)| w.is_some())
                        || now.iter().any(|(_, w)| w.as_ref().is_some_and(orchestrate::Waited::ends_every_wait));
                    let timed_out = tokio::time::Instant::now() >= deadline;
                    if over || timed_out {
                        let waited = |w: Option<orchestrate::Waited>| w.unwrap_or(orchestrate::Waited::TimedOut);
                        return Ok(now.into_iter().map(|(id, w)| (id, waited(w))).collect());
                    }
                    match tokio::time::timeout_at(deadline, list.changed()).await {
                        Ok(Ok(())) | Err(_) => {}
                        Ok(Err(_)) => return Err(Error::Closed),
                    }
                }
            })
            .await?
    }

    /// Wait until `terminal`'s program is ready for a task:
    /// it reports a state other than `working`. `Ok(true)` once it is,
    /// `Ok(false)` if `within` passed first; [`orchestrate::Refusal::Ended`]
    /// if its program ended (or it left the list) first.
    pub async fn until_ready(
        &self,
        terminal: &TerminalId,
        within: std::time::Duration,
    ) -> Result<Result<bool, orchestrate::Refusal>, Error> {
        let mut list = self.core.subscribe();
        let terminal = terminal.clone();
        self.runtime
            .run(async move {
                let ready = |sessions: &Vec<Session>| match v17::sessions::find(sessions, terminal.as_str()) {
                    None => Some(Err(orchestrate::Refusal::Ended)),
                    Some(t) if t.state != TerminalState::Running && t.state != TerminalState::Unreachable => {
                        Some(Err(orchestrate::Refusal::Ended))
                    }
                    Some(t) => t.agent.as_ref().filter(|a| a.state != AgentState::Working).map(|_| Ok(true)),
                };
                let mut found = None;
                let waited = tokio::time::timeout(
                    within,
                    list.wait_for(|s| {
                        found = ready(s);
                        found.is_some()
                    }),
                );
                match waited.await {
                    Ok(Ok(_)) => Ok(found.unwrap_or(Ok(true))),
                    Ok(Err(_)) => Err(Error::Closed),
                    Err(_) => Ok(Ok(false)),
                }
            })
            .await?
    }
}
