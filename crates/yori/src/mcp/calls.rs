//! Tool arguments are decoded before any operation. No shell or stdin expansion.

use crate::app_bridge::Via;
use crate::layout::{self, Source};
use crate::orchestrate::operations::{self, Failure, Outcome};
use anyhow::{Context as _, Result, anyhow, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
use yori_client::{
    Client, OpenChanges, OpenFile, OpenInApp, OpenPlacement, agents,
    orchestrate::{Run, Waited},
};

const MAX_WAIT: u64 = 45;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Call {
    OpenFile {
        path: String,
        line: Option<u32>,
        end_line: Option<u32>,
        column: Option<u32>,
        placement: Option<Placement>,
        focus: Option<bool>,
    },
    OpenChanges {
        folder: String,
        file: Option<String>,
        placement: Option<Placement>,
        focus: Option<bool>,
    },
    ListAgents {},
    ListPorts {},
    ListLayouts {},
    LayoutGuide {
        schema: Option<bool>,
    },
    ReadLayout {
        name: String,
    },
    WriteLayout {
        name: String,
        text: String,
    },
    CheckLayout(Source),
    SwitchLayout {
        name: String,
    },
    RunHelper {
        command: Vec<String>,
        name: Option<String>,
        cwd: Option<String>,
    },
    ReadTerminal {
        terminal: String,
        history: Option<u32>,
    },
    SendText {
        terminal: String,
        text: String,
        enter: Option<bool>,
    },
    SendKeys {
        terminal: String,
        keys: Vec<String>,
    },
    WaitTerminal {
        terminal: String,
        timeout: Option<u64>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Placement {
    Split,
    Tab,
}

fn hint(value: Option<Placement>) -> OpenPlacement {
    match value {
        Some(Placement::Split) => OpenPlacement::Split,
        Some(Placement::Tab) => OpenPlacement::Tab,
        None => OpenPlacement::Unspecified,
    }
}

pub(super) async fn call(c: &Client, params: &Value) -> Result<Value> {
    let via = Via::Client(c);
    match decode(params)? {
        Call::ListLayouts {} => {
            let mut listing = layout::list(via).await?;
            listing.reply["app_running"] = json!(listing.app_running);
            Ok(listing.reply)
        }
        Call::LayoutGuide { schema } => layout::guide(via, schema.unwrap_or(false)).await,
        Call::ReadLayout { name } => layout::read(via, &name).await,
        Call::WriteLayout { name, text } => layout::write(via, &name, text).await,
        Call::CheckLayout(source) => check_layout(via, source).await,
        Call::SwitchLayout { name } => layout::switch(via, &name).await,
        other => daemon_call(c, other).await,
    }
}

async fn daemon_call(c: &Client, call: Call) -> Result<Value> {
    match call {
        Call::OpenFile { path, line, end_line, column, placement, focus } => {
            let file = OpenFile { path, line, end_line, column, placement: hint(placement), focus };
            open(c, OpenInApp::File(file)).await
        }
        Call::OpenChanges { folder, file, placement, focus } => {
            let changes = OpenChanges { folder, file, placement: hint(placement), focus };
            open(c, OpenInApp::Changes(changes)).await
        }
        Call::ListAgents {} => {
            let mut rows = agents::rows(&c.sessions_now(), None);
            agents::by_urgency(&mut rows);
            Ok(json!({"agents":rows.iter().map(crate::orchestrate::agents::row_json).collect::<Vec<_>>()}))
        }
        Call::ListPorts {} => Ok(json!({"ports":c.ports().await?})),
        other => orchestrate(c, other).await,
    }
}

async fn check_layout(via: Via<'_>, source: Source) -> Result<Value> {
    if let Source::Path(path) = &source {
        absolute(path)?;
    }
    layout::check(via, source).await
}

fn decode(params: &Value) -> Result<Call> {
    let name = params["name"].as_str().context("expected a tool name")?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    ensure!(args.is_object(), "expected tool arguments");
    Ok(serde_json::from_value(json!({(name):args}))?)
}

async fn open(c: &Client, ask: OpenInApp) -> Result<Value> {
    match &ask {
        OpenInApp::File(file) => absolute(&file.path)?,
        OpenInApp::Changes(changes) => {
            absolute(&changes.folder)?;
            if let Some(file) = &changes.file {
                absolute(file)?;
            }
        }
    }
    Ok(crate::open::report(c.open_in_app(ask).await?))
}

async fn orchestrate(c: &Client, call: Call) -> Result<Value> {
    match call {
        Call::RunHelper { command, name, cwd } => run_helper(c, command, name, cwd).await,
        Call::ReadTerminal { terminal, history } => {
            let text = answer(operations::read(c, &terminal, history.unwrap_or_default()).await, &terminal)?;
            Ok(
                json!({"lines":text.lines,"history":text.history,"cursor":text.cursor,"agent":text.agent.as_ref().map(crate::orchestrate::agent_json)}),
            )
        }
        Call::SendText { terminal, text, enter } => {
            answer(operations::send(c, &terminal, text, enter.unwrap_or(true)).await, &terminal)?;
            Ok(json!({"sent":true}))
        }
        Call::SendKeys { terminal, keys } => {
            answer(operations::keys(c, &terminal, &keys).await, &terminal)?;
            Ok(json!({"sent":true}))
        }
        Call::WaitTerminal { terminal, timeout } => wait_terminal(c, &terminal, timeout).await,
        _ => unreachable!("status and display tools dispatched separately"),
    }
}

async fn run_helper(c: &Client, command: Vec<String>, name: Option<String>, cwd: Option<String>) -> Result<Value> {
    if let Some(path) = &cwd {
        absolute(path)?;
    }
    let run = Run { command, name, folder: cwd.map(Into::into), outlive: false };
    let ran = answer(operations::run(c, run).await, "")?;
    Ok(json!({"address":ran.helper.address,"id":ran.helper.id.as_str(),"parent":ran.parent.address}))
}

async fn wait_terminal(c: &Client, terminal: &str, timeout: Option<u64>) -> Result<Value> {
    let id = c.terminal(terminal).context("terminal not found")?.id;
    let seconds = timeout.unwrap_or(MAX_WAIT).min(MAX_WAIT);
    ensure!(seconds > 0, "timeout must be positive");
    let outcomes = operations::wait(c, &[id], seconds).await?;
    let (_, result) = outcomes.first().context("missing wait result")?;
    Ok(json!({"outcome":result.outcome(),"still_running":*result==Waited::TimedOut}))
}

fn answer<T>(outcome: Outcome<T>, terminal: &str) -> Result<T> {
    outcome.map_err(|why| match why {
        Failure::Usage(message) => anyhow!(message),
        Failure::Refused(r) => anyhow!(r.words(terminal)),
        Failure::Client(e) => e.into(),
    })
}

fn absolute(path: &str) -> Result<()> {
    ensure!(Path::new(path).is_absolute(), "MCP requires an absolute path");
    Ok(())
}
