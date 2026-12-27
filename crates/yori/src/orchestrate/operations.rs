//! Typed operations shared by the command line and MCP. No process I/O.

use yori_client::orchestrate::{Keys, Ran, Refusal, Run, ScreenText, Waited};
use yori_client::{Client, Error, TerminalId};

#[derive(Debug)]
pub(crate) enum Failure {
    Usage(String),
    Refused(Refusal),
    Client(Error),
}

pub(crate) type Outcome<T> = Result<T, Failure>;

fn answer<T>(result: Result<Result<T, Refusal>, Error>) -> Outcome<T> {
    result.map_err(Failure::Client)?.map_err(Failure::Refused)
}

pub(crate) async fn run(client: &Client, run: Run) -> Outcome<Ran> {
    if run.command.is_empty() {
        return Err(Failure::Usage("say what the helper runs: yori run [--task TEXT] -- <command>…".into()));
    }
    answer(client.run(run).await)
}

pub(crate) async fn send(client: &Client, address: &str, text: String, enter: bool) -> Outcome<()> {
    if text.len() > yori_proto::MAX_SEND {
        return Err(Failure::Usage(format!("at most {} bytes are sent at once", yori_proto::MAX_SEND)));
    }
    answer(client.send(address, text, enter).await)
}

pub(crate) async fn keys(client: &Client, address: &str, names: &[String]) -> Outcome<()> {
    if names.is_empty() {
        return Err(Failure::Usage("say which keys to press: yori keys <terminal> enter esc ctrl-c".into()));
    }
    let keys = Keys::parse(names).map_err(Failure::Usage)?;
    answer(client.keys(address, keys).await)
}

pub(crate) async fn read(client: &Client, address: &str, history: u32) -> Outcome<ScreenText> {
    answer(client.read(address, history.min(yori_proto::MAX_HISTORY_LINES)).await)
}

pub(crate) async fn wait(
    client: &Client,
    ids: &[TerminalId],
    seconds: u64,
) -> Result<Vec<(TerminalId, Waited)>, Error> {
    client.wait(ids, std::time::Duration::from_secs(seconds)).await
}
