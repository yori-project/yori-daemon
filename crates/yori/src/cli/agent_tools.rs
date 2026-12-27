//! Agent tools on this machine.

use anyhow::Result;
use clap::{Args, Subcommand};
use yori_client::agent_setup::{Action, Setup};
use yori_client::{Dials, OpenPlacement};

#[derive(Subcommand)]
pub(crate) enum AgentTools {
    /// Ask listening apps to open a file at an optional line, range and column.
    Open {
        #[arg(value_name = "PATH[:LINE[-END][:COL]]")]
        path: String,
        #[command(flatten)]
        options: Display,
    },
    /// Ask listening apps to show Changes for a folder or file.
    Diff {
        #[arg(default_value = ".")]
        path: String,
        #[command(flatten)]
        options: Display,
    },
    /// Install or remove managed instructions and MCP entries for installed agents.
    SetupAgents {
        #[arg(long)]
        dry_run: bool,
        #[arg(long)]
        remove: bool,
        #[arg(long)]
        json: bool,
    },
    /// Serve agent tools over MCP on stdin and stdout inside a Yori terminal.
    Mcp {
        /// Also allow starting helpers, reading, typing and waiting.
        #[arg(long)]
        orchestrate: bool,
    },
}

#[derive(Args)]
pub(crate) struct Display {
    #[arg(long, conflicts_with = "tab")]
    split: bool,
    #[arg(long)]
    tab: bool,
    #[arg(long, conflicts_with = "background")]
    focus: bool,
    #[arg(long)]
    background: bool,
    #[arg(long)]
    json: bool,
}

impl AgentTools {
    pub(crate) async fn run(self, dials: &Dials) -> Result<()> {
        let (path, options, resolve) = match self {
            Self::Open { path, options } => (path, options, crate::open::file as crate::open::Resolve),
            Self::Diff { path, options } => (path, options, crate::open::changes as crate::open::Resolve),
            Self::SetupAgents { dry_run, remove, json } => {
                let action = if remove { Action::Remove } else { Action::Install };
                return setup_agents(action, dry_run, json).await;
            }
            Self::Mcp { orchestrate } => return crate::mcp::serve(dials, orchestrate).await,
        };
        let placement = if options.split {
            OpenPlacement::Split
        } else if options.tab {
            OpenPlacement::Tab
        } else {
            OpenPlacement::Unspecified
        };
        let focus = (options.focus || options.background).then_some(options.focus);
        let ask = tokio::task::spawn_blocking(move || resolve(path, placement, focus)).await??;
        let client = yori_client::Client::connect_with(crate::attach::options(dials)?).await?;
        let count = client.open_in_app(ask).await?;
        if options.json {
            println!("{}", crate::open::report(count));
        } else {
            println!("{}", crate::open::message(count));
        }
        Ok(())
    }
}

async fn setup_agents(action: Action, dry_run: bool, json: bool) -> Result<()> {
    let outcomes = tokio::task::spawn_blocking(move || {
        let binary = std::env::current_exe()?;
        Setup { binary: &binary, action, dry_run }.apply()
    })
    .await??;
    if json {
        println!("{}", serde_json::to_string(&outcomes)?);
    } else {
        for entry in outcomes {
            let path = entry.file.map(|p| format!(" ({})", p.display())).unwrap_or_default();
            println!("{}{} — {}", entry.agent, path, entry.outcome);
        }
    }
    Ok(())
}
