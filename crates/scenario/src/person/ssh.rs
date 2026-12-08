//! The SSH bootstrap at the command line (S-036): `yori
//! connect alice@studio` in a window of its own, ssh's host-key question
//! and the plan it is asked about, each answer, what it says it did, and
//! terminals on the server it installed; with `--events`, the JSON lines it
//! wrote as it went.

mod plan;

use super::{Person, Terminal};
use crate::Server;
use crate::cli::{Cli, Purpose};
use crate::client::secs;
use crate::wait::{Expect, PROCESS_TIMEOUT};
use anyhow::{Result, anyhow, bail};
use std::time::Duration;

/// What a `yori connect` window is called.
const CONNECT: &str = "connect";

/// The question ssh asks at first contact.
const HOST_KEY: &str = "Are you sure you want to continue connecting";

/// The question `yori connect` ends its plan with.
const PLAN: &str = "Go on? [y/N]";

/// How long a step of `yori connect` may take: copying a build and
/// restarting a daemon are slower than a check.
const CONNECT_WAIT: Duration = Duration::from_secs(30);

/// Where `yori connect --events` writes, in the home of the machine they're at.
const EVENTS: &str = "connect-events.jsonl";

impl Person {
    fn connect_cli(&self) -> Result<&Cli> {
        self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} connects at the yori command line: `w.person(..).cli()`"))
    }

    /// Wait until their latest `yori connect` window has printed `text`
    /// (read as one line, as wrapped at the window's edge) after `from`
    /// (the start of the window, or the text after which to look), or has
    /// ended without.
    async fn connect_says(&self, text: &str, after: Option<&str>, within: Duration) -> Result<String> {
        let cli = self.connect_cli()?;
        let found = cli
            .wait_for(within, |v| {
                let w = v.windows.iter().rev().find(|w| w.asks(CONNECT))?;
                let printed = w.printed().replace('\n', "");
                let from = after.and_then(|a| printed.rfind(a).map(|i| i + a.len())).unwrap_or(0);
                let said = printed[from..].contains(text);
                (said || !w.running()).then_some((said, w.printed()))
            })
            .await;
        match found {
            Some((true, printed)) => Ok(printed),
            Some((false, printed)) => {
                bail!("{self}'s `yori connect` ended without saying {text:?}; it printed:\n{printed}")
            }
            None => {
                let printed = cli.asked(CONNECT).map(|(p, _)| p).unwrap_or_default();
                bail!("{self}'s `yori connect` didn't say {text:?} within {}; it printed:\n{printed}", secs(within))
            }
        }
    }

    /// `yori connect <args>` in a new window.
    async fn opens_connect(&self, args: &[String]) -> Result<()> {
        let cli = self.connect_cli()?;
        cli.begin_step();
        cli.open(args, Purpose::Asks(CONNECT.into())).await.map(drop)
    }

    /// `yori connect alice@studio` at their machine.
    pub async fn connects_over_ssh(&self, server: &Server) -> Result<()> {
        let dest = server.destination();
        self.step(format!("connects to {} over SSH (`yori connect {dest}`)", server.name()), async {
            self.opens_connect(&["connect".to_string(), dest.clone()]).await
        })
        .await
    }

    /// `yori connect alice@studio --events <file>`: what it
    /// does is also written to a file, a JSON line each, as it goes (one
    /// that's empty first, so it holds only this run's).
    pub async fn connects_over_ssh_following_its_events(&self, server: &Server) -> Result<()> {
        let dest = server.destination();
        let file = self.connect_cli()?.home().join(EVENTS);
        self.step(
            format!("connects to {} over SSH, following its events (`yori connect {dest} --events …`)", server.name()),
            async {
                match std::fs::remove_file(&file) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                    _ => {}
                }
                let args = ["connect".to_string(), dest.clone(), "--events".into(), file.display().to_string()];
                self.opens_connect(&args).await
            },
        )
        .await
    }

    /// Their latest `yori connect --events` ended, and its events were
    /// `expected`, in order: each by its name (`reaching`, `looked`,
    /// `plan`); a question or answer with its id (`question go-on`); a step
    /// with its name and state (`step copy begin`); `done` with its result
    /// (`done installed`); and `failed`, with what it took back if it said
    /// (`failed (undone: nothing of Yori was left on alice@studio)`).
    pub async fn sees_its_events(&self, expected: &[&str]) -> Result<()> {
        let what = format!("sees that `yori connect` wrote, as it went: {}", expected.join(", "));
        self.step(what, async {
            let file = self.connect_cli()?.home().join(EVENTS);
            let read = || async {
                match connect_events(&file) {
                    Ok(said) if said.iter().any(|e| e.starts_with("done") || e.starts_with("failed")) => Ok(Ok(said)),
                    Ok(said) => Err(said),
                    Err(e) => Ok(Err(e)),
                }
            };
            // Once it ended, or as it stands after the wait.
            let said = match crate::wait::poll(CONNECT_WAIT, read).await {
                Ok(said) => said?,
                Err(said) => said,
            };
            if said != expected {
                bail!("its events were:\n  {}", said.join("\n  "));
            }
            Ok(())
        })
        .await
    }

    /// `yori connect alice@studio --port <its ssh port>`: the port given,
    /// as ssh's config would have it anyway, so the SSH address recorded
    /// has one.
    pub async fn connects_over_ssh_giving_the_port(&self, server: &Server) -> Result<()> {
        let (dest, port) = (server.destination(), server.ssh_address().port().to_string());
        self.step(format!("connects to {} over SSH (`yori connect {dest} --port {port}`)", server.name()), async {
            self.opens_connect(&["connect".to_string(), dest.clone(), "--port".into(), port.clone()]).await
        })
        .await
    }

    /// It says the server is opened in an editor over ssh as `as_` from now
    /// on.
    pub fn is_told_it_opens_in_an_editor_over_ssh_as(&self, server: &Server, as_: &str) -> Expect<'_> {
        let text = format!("this home dials {} at ", server.name());
        let then = format!(" from now on, and opens it in an editor over ssh as {as_}");
        let what = format!("is told this home opens {} in an editor over ssh as {as_}", server.name());
        Expect::new(self.0.steps.clone(), &self.0.name, what, move |within| async move {
            let printed = self.connect_says(&text, Some(PLAN), within.max(CONNECT_WAIT)).await?.replace('\n', "");
            let line = &printed[printed.rfind(&text).unwrap_or(0)..];
            if !line.contains(&then) {
                bail!("it didn't say{then}: {line}");
            }
            Ok(())
        })
    }

    /// `yori connect alice@studio --uninstall`.
    pub async fn removes_yori_from(&self, server: &Server) -> Result<()> {
        let dest = server.destination();
        self.step(format!("removes Yori from {} (`yori connect {dest} --uninstall`)", server.name()), async {
            self.opens_connect(&["connect".to_string(), dest.clone(), "--uninstall".into()]).await
        })
        .await
    }

    /// ssh asks whether to go on connecting to a host it doesn't know,
    /// showing `server`'s host key's fingerprint (they compare it with the
    /// one they were given).
    pub async fn is_asked_about_the_host_key_of(&self, server: &Server) -> Result<()> {
        let what = format!("is asked by ssh whether {}'s host key is the one they expect, and it is", server.name());
        self.step(what, async {
            // `yori connect`'s ssh, a new process, asks first.
            let printed = self.connect_says(HOST_KEY, None, PROCESS_TIMEOUT).await?.replace('\n', "");
            if !printed.contains(server.host_key()) {
                bail!("ssh asked about a host key other than {}'s ({}):\n{printed}", server.name(), server.host_key());
            }
            Ok(())
        })
        .await
    }

    /// They answer ssh `yes`.
    pub async fn trusts_the_host_key(&self) -> Result<()> {
        self.step("answers ssh that it is (yes)".into(), async {
            self.connect_cli()?.answer(CONNECT, "yes\r").map(drop)
        })
        .await
    }

    /// They answer the question their latest `yori connect` asks with
    /// `keys` (and Enter).
    pub async fn answers(&self, keys: &str) -> Result<()> {
        self.step(format!("answers {keys:?}"), self.types_an_answer(keys)).await
    }

    /// Once their latest `yori connect` shows a question waiting for its
    /// answer (its window ends with `[y/N]`), type `keys` and Enter, as a
    /// person answers what they see: what's typed before a question is
    /// shown is thrown away, as it should be.
    async fn types_an_answer(&self, keys: &str) -> Result<()> {
        let cli = self.connect_cli()?;
        let asked = cli
            .wait_for(CONNECT_WAIT, |v| {
                let w = v.windows.iter().rev().find(|w| w.asks(CONNECT))?;
                let printed = w.printed().replace('\n', "");
                (printed.trim_end().ends_with("[y/N]") || !w.running()).then_some(w.running())
            })
            .await;
        match asked {
            Some(true) => cli.answer(CONNECT, &format!("{keys}\r")).map(drop),
            Some(false) => bail!("{self}'s `yori connect` ended before asking anything"),
            None => bail!("{self}'s `yori connect` asked nothing within {}", secs(CONNECT_WAIT)),
        }
    }

    /// Their latest `yori connect` says `text`, anywhere in its window (the
    /// plan, before they answer it).
    pub fn is_told_before_answering(&self, text: &str) -> Expect<'_> {
        let text = text.to_string();
        let what = format!("is told {text:?}");
        Expect::new(self.0.steps.clone(), &self.0.name, what, move |within| async move {
            self.connect_says(&text, None, within.max(CONNECT_WAIT)).await.map(drop)
        })
    }

    /// Their latest `yori connect` says `text`, after the last question
    /// they answered.
    pub fn is_told(&self, text: &str) -> Expect<'_> {
        let text = text.to_string();
        let what = format!("is told {text:?}");
        Expect::new(self.0.steps.clone(), &self.0.name, what, move |within| async move {
            self.connect_says(&text, Some(PLAN), within.max(CONNECT_WAIT)).await.map(drop)
        })
    }

    /// It says it installed, and connected to `server` over QUIC, direct.
    pub fn is_told_it_installed_and_connected_to(&self, server: &Server) -> Expect<'_> {
        self.is_told_it_connected("installed", server)
    }

    /// It says it updated, and connected to `server` over QUIC, direct.
    pub fn is_told_it_updated_and_connected_to(&self, server: &Server) -> Expect<'_> {
        self.is_told_it_connected("updated", server)
    }

    fn is_told_it_connected(&self, word: &'static str, server: &Server) -> Expect<'_> {
        let text = format!("{word} and connected: {} (", server.name());
        let what = format!("is told it {word} and connected to {} over QUIC, direct", server.name());
        Expect::new(self.0.steps.clone(), &self.0.name, what, move |within| async move {
            let printed = self.connect_says(&text, Some(PLAN), within.max(CONNECT_WAIT)).await?.replace('\n', "");
            let line = &printed[printed.rfind(&text).unwrap_or(0)..];
            if !line.contains("), direct, ") {
                bail!("it didn't say it connected directly: {line}");
            }
            Ok(())
        })
    }

    /// At the command line, a terminal on `server` (`yori new --on studio`),
    /// running its user's shell, which attaches them to it. It is in the
    /// session named after their home there.
    pub async fn starts_on_the_server(&self, server: &Server) -> Result<Terminal> {
        let what = format!(
            "starts a terminal on {} running its default shell (`yori new --on {}`)",
            server.name(),
            server.name()
        );
        self.step(what, async {
            let cli = self.connect_cli()?;
            let session = server.home_session().to_string();
            let t = Terminal {
                machine: server.name().into(),
                session: session.clone(),
                name: format!("{session} on {}", server.name()),
                address: format!("{session}/1"),
            };
            let args = vec!["new".to_string(), "--on".into(), server.name().into()];
            cli.begin_step();
            self.open_attached(cli, &t, &args, None).await?;
            Ok(t)
        })
        .await
    }

    /// `yori attach --on studio <t>` in a new window.
    pub async fn attaches_on_the_server(&self, server: &Server, t: &Terminal) -> Result<()> {
        let what = format!("attaches to {t} (`yori attach --on {} {}`)", server.name(), t.session);
        self.step(what, async {
            let cli = self.connect_cli()?;
            if cli.with(|v| v.running(&t.name).is_some()) {
                bail!("{self} already has a window attached to {t}");
            }
            let args = vec!["attach".to_string(), "--on".into(), server.name().into(), t.session.clone()];
            cli.begin_step();
            self.open_attached(cli, t, &args, None).await
        })
        .await
    }
}

/// The events in a `yori connect --events` file, each as
/// [`Person::sees_its_events`] names it.
fn connect_events(file: &std::path::Path) -> Result<Vec<String>> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let field = |e: &serde_json::Value, k: &str| e[k].as_str().unwrap_or_default().to_string();
    text.lines()
        .map(|line| {
            let e: serde_json::Value =
                serde_json::from_str(line).map_err(|why| anyhow!("{line:?} isn't a JSON object: {why}"))?;
            Ok(match field(&e, "event").as_str() {
                "question" | "answer" => format!("{} {}", field(&e, "event"), field(&e, "id")),
                "step" => format!("step {} {}", field(&e, "step"), field(&e, "state")),
                "done" => format!("done {}", field(&e, "result")),
                "failed" => match e["undone"].as_str() {
                    Some(undone) => format!("failed (undone: {undone})"),
                    None => "failed".into(),
                },
                other => other.to_string(),
            })
        })
        .collect()
}
