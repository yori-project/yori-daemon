//! `yori`: the command line. Runs the daemon, and is a minimal terminal
//! client for it until the native app exists.

#![cfg_attr(test, allow(clippy::disallowed_methods, reason = "tests start their programs as they like"))]

mod app_bridge;
mod attach;
mod browser;
mod chat;
mod chat_folder;
mod check_install;
mod cli;
mod conn;
mod connect;
mod direct_paths;
mod failed_why;
mod forward;
#[cfg(test)]
mod golden;
mod history;
mod home;
mod invite;
mod join;
mod kill;
mod layout;
mod ls;
mod machines;
mod mcp;
mod newer_release;
mod open;
mod orchestrate;
mod pair;
mod ports;
mod release;
mod remote;
mod restart;
mod sandbox;
mod sandbox_display;
mod saying;
mod service_start;
mod settings_for_tests;
mod setup_agents;
mod stop;
mod trust;
mod update;

use anyhow::Result;
use clap::Parser;
use cli::{Cli, Command, DaemonArgs, On, SharingCommand};
use conn::connect;
pub use conn::{
    Conn, HELLO_WAIT, Rd, Settled, Speech, Wr, hello, hello_in_legacy, hello_over, settle_here, speaks, user_name,
};
pub use ls::list;
use ls::listing;
pub(crate) use ls::role_word;

fn main() {
    // What this build's daemons and holders say they are.
    yori_daemon::version::set(yori_version::stamped!());
    let cli = Cli::try_parse().unwrap_or_else(|said| newer_release::exit_saying(said));
    // A daemon restarted in place looks at what crossed the exec before
    // the runtime opens anything of its own.
    let crossed = match &cli.command {
        Command::Daemon(DaemonArgs { in_place: Some(carried), .. }) => Some(home::crossed(carried)),
        _ => None,
    };
    // `yori daemon` takes SIGINT only where it acts on it: blocked here,
    // before the runtime starts a thread, it is blocked in every thread.
    if matches!(cli.command, Command::Daemon(_)) {
        block_sigint();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build();
    let runtime = match runtime {
        Ok(r) => r,
        Err(e) => {
            eprintln!("yori: starting the async runtime: {e}");
            std::process::exit(FAILED);
        }
    };
    // `connect` and `pair` read the person's answers from stdin on a
    // blocking thread, which a read still waiting would hold the runtime
    // open on as it drops: done, they don't wait for one more Enter (found
    // building `--events`).
    let reads_answers =
        matches!(cli.command, Command::Sharing(SharingCommand::Connect { .. } | SharingCommand::Pair { .. }));
    // This process's dials of other machines say what they must on stderr
    // (an attached window's status line while it holds the terminal), and
    // its one hearing of its networks is made here: `yori daemon`'s, and every
    // client's.
    let saying = saying::Saying::new(std::sync::Arc::new(|line| eprintln!("{line}")));
    let dials = yori_client::Dials::of_this_process(saying.log());
    let ran = runtime.block_on(async {
        let ran = run(cli, crossed, &dials, &saying).await;
        // Another machine told at once that this one is gone.
        machines::close_all(&dials).await;
        ran
    });
    if reads_answers {
        runtime.shutdown_background();
    }
    if let Err(e) = ran {
        eprintln!("{}", failed_saying(&e));
        std::process::exit(FAILED);
    }
}

/// The exit code of a command that failed, saying why on stderr
/// ([`failed_saying`]).
const FAILED: i32 = 1;

/// Block SIGINT in this thread ([`home::block_sigint`]), or exit saying
/// why not.
fn block_sigint() {
    if let Err(e) = home::block_sigint() {
        eprintln!("yori: blocking SIGINT: {e}");
        std::process::exit(FAILED);
    }
}

/// What a command that failed with `e` says on stderr.
fn failed_saying(e: &anyhow::Error) -> String {
    format!("yori: {e:#}")
}

async fn run(
    cli: Cli,
    crossed: Option<Result<home::Crossed>>,
    dials: &yori_client::Dials,
    saying: &saying::Saying,
) -> Result<()> {
    match cli.command {
        Command::Daemon(daemon) => daemon.run(crossed, dials).await,
        Command::New(new) => new.run(dials, saying).await,
        Command::RememberChat | Command::Browser(_) | Command::Sandbox(_) | Command::Layout(_) => {
            run_aux(cli.command, dials).await
        }
        Command::AgentTools(asked) => asked.run(dials).await,
        Command::Terminal(asked) => asked.run(dials, saying).await,
        Command::Upkeep(asked) => asked.run(dials).await,
        Command::Remote(asked) => asked.run(dials).await,
        Command::Access(asked) => asked.run(dials).await,
        Command::Sharing(asked) => asked.run(dials, saying).await,
        Command::Process(asked) => asked.run().await,
    }
}

async fn run_aux(command: Command, dials: &yori_client::Dials) -> Result<()> {
    match command {
        Command::RememberChat => remember_chat().await,
        Command::Browser(asked) => asked.run(dials).await,
        Command::Sandbox(asked) => asked.run(dials).await,
        Command::Layout(asked) => asked.run(dials).await,
        _ => unreachable!(),
    }
}

async fn remember_chat() -> Result<()> {
    tokio::task::spawn_blocking(|| yori_daemon::holder::remember_chat(&home::path()?, std::io::stdin().lock())).await?
}

/// Run one of the orchestration commands and exit with its
/// code, its `--json` object printed first if `json`.
async fn orchestrated(
    json: bool,
    ask: impl std::future::Future<Output = orchestrate::Ended>,
    dials: &yori_client::Dials,
) -> Result<()> {
    orchestrate::JSON.store(json, std::sync::atomic::Ordering::Relaxed);
    let code = orchestrate::finish(ask.await);
    machines::close_all(dials).await;
    std::process::exit(code);
}

/// This terminal's size; 80x24 when it doesn't know (some report 0x0).
pub fn term_size() -> (u16, u16) {
    match crossterm::terminal::size() {
        Ok((cols, rows)) if cols > 0 && rows > 0 => (cols, rows),
        _ => (80, 24),
    }
}
