//! `yori new`: a new session, or a new terminal in one, attached to at once.

use super::On;
use crate::machines::Target;
use crate::{attach, saying, term_size};
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, ServerMsg};

/// `yori new`'s arguments.
#[derive(clap::Args)]
pub(crate) struct NewArgs {
    /// The terminal's name (only its number when left out): unique in
    /// its session, not a number, not starting with #.
    name: Option<String>,
    /// Start the terminal in this session instead of a new one.
    #[arg(long = "in", value_name = "SESSION")]
    session: Option<String>,
    /// Keep it: if its program is gone without ending by itself (a
    /// reboot, or its holder died), it comes back as a login shell or resumed chat
    /// in its last folder when the daemon next starts. Without it (or
    /// --no-keep), `keep_by_default` in the daemon's config.toml says.
    #[arg(long, conflicts_with = "no_keep")]
    keep: bool,
    /// Don't keep it, whatever `keep_by_default` says.
    #[arg(long)]
    no_keep: bool,
    /// The program to run instead of your shell, after `--`.
    #[arg(last = true)]
    command: Vec<String>,
    #[command(flatten)]
    on: On,
}

impl NewArgs {
    /// Start the terminal (in a new session, or the one asked for) and
    /// attach to it.
    pub(crate) async fn run(self, dials: &yori_client::Dials, saying: &saying::Saying) -> Result<()> {
        let NewArgs { name, session, command, keep, no_keep, on } = self;
        let keep = kept(keep, no_keep);
        let target = Target::of(on.on.as_deref()).await?;
        let mut conn = target.connect(dials).await?;
        let (cols, rows) = term_size();
        let cwd = starting_folder(&target);
        let command = (!command.is_empty()).then_some(command);
        let named = name.is_some();
        let new_session = session.is_none();
        let created = conn
            .request(|id| match session {
                None => ClientMsg::Create { id, name, command, cwd, cols, rows, keep, conversation: None },
                Some(session) => {
                    ClientMsg::Start { id, session, name, command, cwd, cols, rows, keep, conversation: None }
                }
            })
            .await?;
        let ServerMsg::Created { terminal, .. } = created else { bail!("unexpected reply {created:?}") };
        let shown = shown(&terminal, new_session, named);
        // Attached through the client crate, on a connection of its own:
        // this one's end told first.
        conn.close().await;
        attach::run(target, terminal, shown, dials, saying).await
    }
}

/// Whether the terminal is kept: `--keep`, `--no-keep`, or (`None`) as
/// the daemon's `keep_by_default` says.
fn kept(keep: bool, no_keep: bool) -> Option<bool> {
    match (keep, no_keep) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

/// Where the terminal starts: the folder you're in, for this machine.
fn starting_folder(target: &Target) -> Option<String> {
    // The folder you're in means nothing on another machine: its
    // daemon starts it in its home.
    match target.is_remote() {
        false => std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned()),
        true => None,
    }
}

/// What the terminal is called as it is attached to.
fn shown(terminal: &str, new_session: bool, named: bool) -> String {
    // A new session's one unnamed terminal goes by the session's
    // name, as `yori attach` would call it; any other by its address.
    match terminal.split_once('/') {
        Some((session, _)) if new_session && !named => session.to_string(),
        _ => terminal.to_string(),
    }
}
