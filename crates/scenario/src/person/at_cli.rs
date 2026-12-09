//! Steps and expectations for a person at the `yori` command line.
//!
//! Each does what a person at a terminal does: runs `yori new`, `yori
//! attach`, `yori ls` or `yori kill`, presses keys (Ctrl-] then a letter
//! for the CLI's own), and reads their screen and window title. Who drives
//! and who is here come from the title the CLI shows: `yori pair · kai
//! drives · with kai, bob · ^] ? keys`.

mod command_line_only;
mod reading;

use super::{Person, Program, Terminal};
use crate::cli::{Cli, CommandLineSetup, PREFIX, Purpose};
use crate::client::secs;
use crate::wait::PROCESS_TIMEOUT;
use crate::{Machine, World};
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, Role};

/// A new CLI person on `machine`. The CLI reaches the daemon through the
/// machine's socket, which makes everyone an owner; nothing lets it claim
/// another role.
pub(super) fn joins(
    world: &mut World,
    machine: &Machine,
    name: &str,
    role: Role,
    setup: CommandLineSetup,
) -> Result<Cli> {
    if role != Role::Owner {
        bail!(
            "{name} uses the yori command line, which reaches {}'s daemon through its socket, and the \
             socket makes everyone an owner. Viewers and editors join over the protocol until \
             networking exists: w.person(\"{name}\").joins(&m, Role::{role:?})",
            machine.name()
        );
    }
    if !machine.is_up() {
        bail!("{}'s daemon isn't running", machine.name());
    }
    Ok(Cli::new(name, machine, world.steps(), world.tracker()?, setup))
}

// Steps.
impl Person {
    /// `yori new <name> -- <program>`; with `attached`, wait until the
    /// window shows it attached (`start`), otherwise don't (`tries_to_start`).
    pub(super) async fn cli_start(
        &self,
        cli: &Cli,
        machine: &Machine,
        name: &str,
        program: Program,
        attached: bool,
    ) -> Result<Terminal> {
        // A session is named after its folder: `yori new` in a folder named
        // `name` starts session `name`.
        let what = match attached {
            true => format!(
                "starts terminal {name} on {} running {} (`yori new` in folder {name}, which attaches them)",
                machine.name(),
                program.describe()
            ),
            false => format!("tries to start terminal {name} on {} (`yori new` in folder {name})", machine.name()),
        };
        self.step(what, async {
            if machine.name() != self.0.machine.name() {
                bail!("{self} is on {}, not {}", self.0.machine.name(), machine.name());
            }
            program.check(machine)?;
            let t = Terminal::first_in(machine, name);
            let folder = machine.folder(name)?;
            // `yori new` alone starts the daemon's default shell.
            let mut args = vec!["new".to_string()];
            if let Some(argv) = program.argv(machine.home()) {
                args.push("--".into());
                args.extend(argv);
            }
            cli.begin_step();
            if attached {
                self.open_attached(cli, &t, &args, Some(&folder)).await?;
            } else {
                cli.open_in(&args, Purpose::Shows(name.into()), &folder).await?;
            }
            Ok(t)
        })
        .await
    }

    /// `yori new --in <session> -- <program>` in a new window: another
    /// terminal in `t`'s session, which attaches them to it. The story calls
    /// it by the address the window's title gives (`pair/2`).
    pub(super) async fn cli_starts_another(&self, cli: &Cli, t: &Terminal, program: Program) -> Result<Terminal> {
        let what = format!(
            "starts another terminal in {} running {} (`yori new --in {}`)",
            t.session,
            program.describe(),
            t.session
        );
        self.step(what, async {
            self.on_machine_of(t)?;
            let mut args = vec!["new".to_string(), "--in".into(), t.session.clone()];
            if let Some(argv) = program.argv(self.0.machine.home()) {
                args.push("--".into());
                args.extend(argv);
            }
            cli.begin_step();
            let window = cli.open(&args, Purpose::Command).await?;
            let prefix = format!("{}/", t.session);
            // A new `yori` and a new terminal: a process's time.
            let address = cli
                .wait_for(PROCESS_TIMEOUT, |v| {
                    let s = v.windows[window].status()?;
                    (s.terminal.starts_with(&prefix) && s.driver.is_some()).then_some(s.terminal)
                })
                .await;
            let Some(address) = address else {
                bail!(
                    "{self}'s `yori new --in {}` didn't attach\n{}",
                    t.session,
                    cli.with(|v| v.windows[window].printed())
                )
            };
            cli.shows_as(window, &address);
            Ok(Terminal { machine: t.machine.clone(), session: t.session.clone(), name: address.clone(), address })
        })
        .await
    }

    /// `yori attach <t>` in a new window.
    pub(super) async fn cli_attach(&self, cli: &Cli, t: &Terminal) -> Result<()> {
        self.step(format!("attaches to {t} (`yori attach {t}`)"), async {
            self.on_machine_of(t)?;
            if cli.with(|v| v.running(&t.name).is_some()) {
                bail!("{self} already has a window attached to {t}");
            }
            cli.begin_step();
            self.open_attached(cli, t, &["attach".to_string(), t.name.clone()], None).await
        })
        .await
    }

    /// Ctrl-] d: the CLI says `[detached]` and exits.
    pub(super) async fn cli_detach(&self, cli: &Cli, t: &Terminal) -> Result<()> {
        self.step(format!("detaches from {t} (Ctrl-] d)"), async {
            cli.begin_step();
            let window = cli.press(&t.name, &format!("{PREFIX}d"))?;
            // Its `yori` exits: a process's time.
            let detached = cli
                .wait_for(PROCESS_TIMEOUT, |v| {
                    let w = &v.windows[window];
                    (!w.running() && w.printed().contains("[detached]")).then_some(())
                })
                .await;
            match detached {
                Some(()) => Ok(()),
                None => bail!(
                    "{self}'s yori didn't say [detached] and exit within {}\n{}",
                    secs(PROCESS_TIMEOUT),
                    cli.describe(&t.name)
                ),
            }
        })
        .await
    }

    /// Press `keys` in their window on `t`.
    pub(super) async fn cli_presses(&self, cli: &Cli, t: &Terminal, what: String, keys: &str) -> Result<()> {
        self.step(what, async {
            self.on_machine_of(t)?;
            cli.begin_step();
            cli.press(&t.name, keys).map(drop)
        })
        .await
    }

    /// Resize their window on `t`: its PTY, and the terminal they read it in.
    pub(super) async fn cli_resizes_window(
        &self,
        cli: &Cli,
        t: &Terminal,
        what: String,
        cols: u16,
        rows: u16,
    ) -> Result<()> {
        self.step(what, async {
            self.on_machine_of(t)?;
            cli.begin_step();
            cli.resize(&t.name, cols, rows)
        })
        .await
    }

    /// Take, ask or hand back: Ctrl-] t or Ctrl-] r.
    pub(super) async fn cli_control(&self, cli: &Cli, t: &Terminal, what: String, msg: &ClientMsg) -> Result<()> {
        let key = match msg {
            ClientMsg::TakeControl { .. } => 't',
            ClientMsg::ReleaseControl { .. } => 'r',
            other => bail!("the yori command line has no key for {other:?}"),
        };
        self.cli_presses(cli, t, format!("{what} (Ctrl-] {key})"), &format!("{PREFIX}{key}")).await
    }

    /// Ctrl-] y hands over to whoever asked, so `to` must be the one the
    /// title shows asking.
    pub(super) async fn cli_hands_over(&self, cli: &Cli, t: &Terminal, to: &Person) -> Result<()> {
        self.step(format!("hands {t} over to {to} (Ctrl-] y)"), async {
            self.on_machine_of(t)?;
            let asking = cli.with(|v| v.running(&t.name).and_then(|w| w.status()).and_then(|s| s.asked_by));
            if asking.as_deref() != Some(to.name()) {
                let shown = asking.unwrap_or_else(|| "nobody".into());
                bail!(
                    "the yori command line hands over to whoever asked, and {self}'s title shows {shown} \
                     asking, not {to}\n{}",
                    cli.describe(&t.name)
                );
            }
            cli.begin_step();
            cli.press(&t.name, &format!("{PREFIX}y")).map(drop)
        })
        .await
    }

    /// `yori kill <t>`, which prints `ended <t>`.
    pub(super) async fn cli_ends(&self, cli: &Cli, t: &Terminal) -> Result<()> {
        self.step(format!("ends {t} (`yori kill {t}`)"), async {
            self.on_machine_of(t)?;
            cli.begin_step();
            let printed = cli.run(&["kill".to_string(), t.name.clone()], PROCESS_TIMEOUT).await?;
            if !printed.contains(&format!("ended {}", t.name)) {
                bail!("{self} couldn't end {t}: `yori kill {t}` printed:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    /// `yori rm <t>`: removes an exited terminal from the list.
    pub(super) async fn cli_removes(&self, cli: &Cli, t: &Terminal) -> Result<()> {
        self.step(format!("removes {t} from the list (`yori rm {t}`)"), async {
            self.on_machine_of(t)?;
            cli.begin_step();
            let printed = cli.run(&["rm".to_string(), t.name.clone()], PROCESS_TIMEOUT).await?;
            if !printed.contains(&format!("removed {}", t.name)) {
                bail!("{self} couldn't remove {t}: `yori rm {t}` printed:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    /// Run `yori <args>` in a window showing `t`, and wait until it is
    /// attached: its title says who drives. (The CLI passes keys on only
    /// once it knows that.) A new process, maybe a new terminal too: up to
    /// [`PROCESS_TIMEOUT`].
    pub(super) async fn open_attached(
        &self,
        cli: &Cli,
        t: &Terminal,
        args: &[String],
        cwd: Option<&std::path::Path>,
    ) -> Result<()> {
        let cwd = cwd.unwrap_or(self.0.machine.home());
        let window = cli.open_in(args, Purpose::Shows(t.name.clone()), cwd).await?;
        let ready = cli
            .wait_for(PROCESS_TIMEOUT, |v| {
                let w = &v.windows[window];
                if w.status().is_some_and(|s| s.names(&t.name) && s.driver.is_some()) {
                    Some(true)
                } else {
                    (!w.running()).then_some(false)
                }
            })
            .await;
        match ready {
            Some(true) => Ok(()),
            Some(false) => bail!("{self}'s `yori {}` exited\n{}", args.join(" "), cli.describe(&t.name)),
            None => bail!(
                "{self}'s window didn't show {t} attached within {}\n{}",
                secs(PROCESS_TIMEOUT),
                cli.describe(&t.name)
            ),
        }
    }
}
