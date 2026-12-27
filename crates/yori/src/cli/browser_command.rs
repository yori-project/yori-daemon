//! `yori browser`: open a consented embedded browser pane for the current
//! session and report its live CDP URL and Chrome DevTools MCP command,
//! inspect status, serve a loopback CDP endpoint, or run `chrome-devtools-mcp`.

use anyhow::Result;
use clap::{Args, Subcommand};

/// Arguments for `yori browser`.
#[derive(Args)]
pub struct BrowserArgs {
    /// Target session id (`#...` or name; inferred automatically inside a Yori terminal).
    #[arg(long, global = true)]
    pub session: Option<String>,
    /// Print raw JSON output (supported by `open` and `status`).
    #[arg(long, global = true)]
    pub json: bool,
    /// Subcommand to run.
    #[command(subcommand)]
    pub action: BrowserSubcommand,
}

/// Subcommands of `yori browser`.
#[derive(Subcommand)]
pub enum BrowserSubcommand {
    /// Open (or reuse) a consented Agent/Preview browser pane in the attached Yori app
    /// and print the live CDP endpoint and Chrome DevTools MCP command for this session.
    Open {
        /// Optional `http(s)://` URL (throwaway Agent pane) or local/remote port number (Preview pane).
        target: Option<String>,
    },
    /// Show the active CDP endpoint and Chrome DevTools MCP command for this session, if open.
    Status,
    /// Serve a pure-Rust loopback Chrome DevTools Protocol endpoint (`http://127.0.0.1:<port>`)
    /// in the foreground, tunneled over Yori's authenticated connection.
    Cdp {
        /// Loopback TCP port to listen on (0 = pick an ephemeral port and print its URL).
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    /// Attach Google's official `chrome-devtools-mcp` to this session's browser over stdio.
    Mcp {
        /// Override the MCP server command (defaults to `npx -y chrome-devtools-mcp@latest`).
        #[arg(long)]
        mcp_cmd: Option<String>,
    },
}

impl BrowserArgs {
    /// Execute `yori browser ...`.
    pub async fn run(self, dials: &yori_client::Dials) -> Result<()> {
        crate::browser::run(self, dials).await
    }
}
