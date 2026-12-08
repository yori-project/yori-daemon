//! A person's steps with a terminal, in the same words for every client kind:
//! start one, attach and detach, type, resize, ask for, take and hand over
//! control, and end it.

use crate::Machine;
use crate::client::{self, COLS, ROWS, Reply, View};
use crate::person::program::Program;
use crate::person::{Person, Terminal, typing};
use crate::wait::{CHECK_TIMEOUT, Expect, PROCESS_TIMEOUT};
use anyhow::{Result, bail};
use yori_proto::ClientMsg;

// Steps.
impl Person {
    /// Their name, as the daemon, other people and the story see it.
    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// Start a terminal called `name` on `machine`. Fails if refused. At
    /// the command line this is `yori new`, which attaches them to it too.
    pub async fn start(&self, machine: &Machine, name: &str, program: Program) -> Result<Terminal> {
        if let Some(cli) = &self.0.cli {
            return self.cli_start(cli, machine, name, program, true).await;
        }
        let what = format!("starts terminal {name} on {} running {}", machine.name(), program.describe());
        self.step(what, async {
            let c = self.client_on(machine)?;
            program.check(machine)?;
            self.begin_step();
            let id = c.next_id();
            c.send(0, self.create(id, machine, name, program)?)?;
            // Its holder and program start first: a process's time.
            match c.answer(id, PROCESS_TIMEOUT).await {
                Some(Reply::Created(address)) => Ok(Terminal { address, ..Terminal::first_in(machine, name) }),
                Some(Reply::Error(e)) => bail!("{self} couldn't start {name}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} to starting {name}"),
                None => bail!("{self} got no answer to starting {name} within {}", client::secs(PROCESS_TIMEOUT)),
            }
        })
        .await
    }

    /// Start another terminal in `t`'s session, running `program`; the story
    /// calls it by its address (`pair/2`). Fails if refused. At the command
    /// line this is `yori new --in <session>`, which attaches them to it.
    pub async fn starts_another(&self, t: &Terminal, program: Program) -> Result<Terminal> {
        if let Some(cli) = &self.0.cli {
            return self.cli_starts_another(cli, t, program).await;
        }
        let what = format!("starts another terminal in {}, running {}", t.session, program.describe());
        self.step(what, async {
            let c = self.client_for(t)?;
            program.check(&self.0.machine)?;
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            let start = |id| ClientMsg::Start {
                id,
                session: t.session.clone(),
                name: None,
                command: program.argv(self.0.machine.home()),
                cwd: None,
                cols: COLS,
                rows: ROWS,
                keep: None,
                conversation: None,
            };
            match c.request(start, PROCESS_TIMEOUT).await? {
                Some(Reply::Created(address)) => Ok(Terminal {
                    machine: t.machine.clone(),
                    session: t.session.clone(),
                    name: address.clone(),
                    address,
                }),
                Some(Reply::Error(e)) => bail!("{self} couldn't start another terminal in {}: {e}", t.session),
                Some(other) => bail!("{self} was answered {other:?} to starting another terminal in {}", t.session),
                None => bail!("{self} got no answer to starting a terminal within {}", client::secs(PROCESS_TIMEOUT)),
            }
        })
        .await
    }

    /// Ask to start a terminal without expecting it to work; follow with
    /// `is_refused` (or a check that it's listed).
    pub async fn tries_to_start(&self, machine: &Machine, name: &str, program: Program) -> Result<Terminal> {
        if let Some(cli) = &self.0.cli {
            return self.cli_start(cli, machine, name, program, false).await;
        }
        let what = format!("tries to start terminal {name} on {}", machine.name());
        self.step(what, async {
            let c = self.client_on(machine)?;
            program.check(machine)?;
            self.begin_step();
            c.send(0, self.create(c.next_id(), machine, name, program)?)?;
            Ok(Terminal::first_in(machine, name))
        })
        .await
    }

    /// Join `t`: they get its current screen, then live output. Fails if refused.
    pub async fn attach(&self, t: &Terminal) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_attach(cli, t).await;
        }
        if let Some(added) = &self.0.added {
            return added.opens_session(self, t).await;
        }
        self.step(format!("attaches to {t}"), async {
            let c = self.client_for(t)?;
            // A viewer or editor joins its session: their grant gives them their role there.
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            let attach = |id| ClientMsg::Attach { id, terminal: t.address.clone(), cols: COLS, rows: ROWS };
            match c.request(attach, CHECK_TIMEOUT).await? {
                Some(Reply::Attached(n)) if n == t.address => Ok(()),
                Some(Reply::Error(e)) => bail!("{self} couldn't attach to {t}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} on attaching to {t}"),
                None => bail!("{self} wasn't attached to {t} within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// Join `t` as a pane does that hasn't shown it before: with the newest
    /// `lines` of its history, then its screen, then live output. A protocol
    /// person only.
    pub async fn attaches_with_history(&self, t: &Terminal, lines: u32) -> Result<()> {
        if self.0.cli.is_some() || self.0.added.is_some() {
            bail!("{self} attaches with history as a protocol person only (an app pane always asks for it)");
        }
        self.step(format!("attaches to {t} with its history"), async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            let attach =
                |id| ClientMsg::AttachWithHistory { id, terminal: t.address.clone(), cols: COLS, rows: ROWS, lines };
            match c.request(attach, CHECK_TIMEOUT).await? {
                Some(Reply::Attached(n)) if n == t.address => Ok(()),
                Some(Reply::Error(e)) => bail!("{self} couldn't attach to {t}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} on attaching to {t}"),
                None => bail!("{self} wasn't attached to {t} within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// Their screen of `t` has a row of history (its scrollback, above the
    /// visible rows) that is exactly `text` (trailing blanks aside).
    pub fn sees_in_history(&self, t: &Terminal, text: &str) -> Expect<'_> {
        let (t, text) = (t.clone(), text.to_string());
        self.expect(format!("sees {text:?} in {t}'s history"), t.clone(), move |_, tv| {
            tv.is_some_and(|tv| tv.screen.scrollback().iter().any(|row| row.trim_end() == text))
        })
    }

    /// Their screen of `t` has no history at all (nothing above the
    /// visible rows).
    pub fn sees_no_history(&self, t: &Terminal) -> Expect<'_> {
        self.expect(format!("sees no history in {t}"), t.clone(), move |_, tv| {
            tv.is_some_and(|tv| tv.screen.scrollback().iter().all(|row| row.trim().is_empty()))
        })
    }

    /// Leave `t`; it keeps running. Fails if they weren't attached to it.
    pub async fn detach(&self, t: &Terminal) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_detach(cli, t).await;
        }
        self.step(format!("detaches from {t}"), async {
            let c = self.attached_to(t)?;
            self.begin_step();
            // Closing its channel detaches; `Closed` is the channel's last message.
            let mark = c.mark();
            c.send_to(&t.address, ClientMsg::Close)?;
            let closed = |v: &View| v.replies_since(mark).any(|r| matches!(r, Reply::Closed(n) if *n == t.address));
            match c.wait_for(CHECK_TIMEOUT, |v| closed(v).then_some(())).await {
                Some(()) => Ok(()),
                None => bail!("{self} wasn't detached from {t} within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// Type into `t`. Whether the keys reach the program is the daemon's
    /// decision (only the driver's do), so this never fails for a watcher.
    pub async fn types(&self, t: &Terminal, text: &str) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_presses(cli, t, typing(text), text).await;
        }
        if let Some(added) = &self.0.added {
            return added.types(self, t, text).await;
        }
        self.step(typing(text), async {
            let c = self.attached_to(t)?;
            self.begin_step();
            c.send_to(&t.address, ClientMsg::Input(text.as_bytes().to_vec().into()))
        })
        .await
    }

    /// Their window on `t` becomes `cols` × `rows`. At the command line the
    /// window's PTY is resized, as dragging its edge would (`yori attach`
    /// hears SIGWINCH); a protocol person tells the daemon (`Resize`). The
    /// terminal follows only its driver's size.
    pub async fn resizes_window(&self, t: &Terminal, cols: u16, rows: u16) -> Result<()> {
        let what = format!("resizes their window on {t} to {cols}x{rows}");
        if let Some(cli) = &self.0.cli {
            return self.cli_resizes_window(cli, t, what, cols, rows).await;
        }
        self.step(what, async {
            let c = self.attached_to(t)?;
            self.begin_step();
            c.send_to(&t.address, ClientMsg::Resize { id: c.next_id(), cols, rows })
        })
        .await
    }

    /// An editor (or a viewer, who is refused) asks the driver for control.
    pub async fn asks_to_drive(&self, t: &Terminal) -> Result<()> {
        self.control(t, format!("asks to drive {t}"), |id| ClientMsg::TakeControl { id }).await
    }

    /// An owner takes control, without asking.
    pub async fn takes(&self, t: &Terminal) -> Result<()> {
        if let Some(added) = &self.0.added {
            return added.takes(self, t).await;
        }
        self.control(t, format!("takes control of {t}"), |id| ClientMsg::TakeControl { id }).await
    }

    /// The driver (or an owner) hands control to `to`.
    pub async fn hands_over(&self, t: &Terminal, to: &Person) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_hands_over(cli, t, to).await;
        }
        let what = format!("hands {t} over to {to}");
        self.step(what, async {
            let id = self.id_of(to, t)?;
            let c = self.attached_to(t)?;
            self.begin_step();
            c.send_to(&t.address, ClientMsg::GiveControl { id: c.next_id(), to: id })
        })
        .await
    }

    /// Stop driving.
    pub async fn hands_back(&self, t: &Terminal) -> Result<()> {
        if let Some(added) = &self.0.added {
            return added.hands_back(self, t).await;
        }
        self.control(t, format!("hands back {t}"), |id| ClientMsg::ReleaseControl { id }).await
    }

    /// End the terminal's program. Fails if refused.
    pub async fn ends(&self, t: &Terminal) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_ends(cli, t).await;
        }
        self.step(format!("ends {t}"), async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            match c.request(|id| ClientMsg::Kill { id, terminal: t.address.clone() }, CHECK_TIMEOUT).await? {
                Some(Reply::Done) => Ok(()),
                Some(Reply::Error(e)) => bail!("{self} couldn't end {t}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} on ending {t}"),
                None => bail!("{self} got no answer from the daemon within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    async fn control(&self, t: &Terminal, what: String, ask: impl Fn(u64) -> ClientMsg) -> Result<()> {
        let msg = ask(0);
        if let Some(cli) = &self.0.cli {
            return self.cli_control(cli, t, what, &msg).await;
        }
        self.step(what, async {
            let c = self.attached_to(t)?;
            self.begin_step();
            // Its answer (`Done`, or a refusal) is for `is_refused` to look at.
            c.send_to(&t.address, ask(c.next_id()))
        })
        .await
    }

    /// A new session in the folder named `name`, so the session (and its
    /// one terminal, `name/1`) goes by the story's name.
    fn create(&self, id: u64, machine: &Machine, name: &str, program: Program) -> Result<ClientMsg> {
        Ok(ClientMsg::Create {
            id,
            name: None,
            command: program.argv(machine.home()),
            cwd: Some(machine.folder(name)?.display().to_string()),
            cols: COLS,
            rows: ROWS,
            keep: None,
            conversation: None,
        })
    }
}
