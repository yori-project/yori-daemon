//! Agent tools on this machine.

use anyhow::Result;
use clap::{Args, Subcommand};
use yori_client::{Dials, OpenPlacement};

#[derive(Subcommand)]
pub(crate) enum AgentTools {
    #[command(flatten)]
    Orchestrate(super::orchestrate_command::OrchestrateCommand),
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
    /// Set up the agents installed here to use Yori: its tools, its browser,
    /// how to use them, and reopening their chats. This machine's daemon does
    /// it, and keeps it up to date from then on.
    SetupAgents {
        /// Say what would be written, and write nothing.
        #[arg(long, conflicts_with = "remove")]
        dry_run: bool,
        /// Take out everything Yori wrote.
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
        match self {
            Self::Orchestrate(ask) => ask.run(dials).await,
            Self::Open { path, options } => options.show(path, crate::open::file, dials).await,
            Self::Diff { path, options } => options.show(path, crate::open::changes, dials).await,
            Self::SetupAgents { dry_run, remove, json } => {
                let what = match (dry_run, remove) {
                    (true, _) => crate::setup_agents::What::Show,
                    (false, true) => crate::setup_agents::What::Remove,
                    (false, false) => crate::setup_agents::What::SetUp,
                };
                crate::setup_agents::run(what, json, dials).await
            }
            Self::Mcp { orchestrate } => crate::mcp::serve(dials, orchestrate).await,
        }
    }
}

impl Display {
    async fn show(self, path: String, resolve: crate::open::Resolve, dials: &Dials) -> Result<()> {
        let placement = if self.split {
            OpenPlacement::Split
        } else if self.tab {
            OpenPlacement::Tab
        } else {
            OpenPlacement::Unspecified
        };
        let focus = (self.focus || self.background).then_some(self.focus);
        let ask = tokio::task::spawn_blocking(move || resolve(path, placement, focus)).await??;
        let client = yori_client::Client::connect_with(crate::attach::options(dials)?).await?;
        let count = client.open_in_app(ask).await?;
        if self.json {
            println!("{}", crate::open::report(count));
        } else {
            println!("{}", crate::open::message(count));
        }
        Ok(())
    }
}
