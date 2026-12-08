//! A session's chat at the command line: people chat
//! with `yori chat`, as the home of the machine they're at, on the
//! session's machine (`--on` when it is another). A window following the
//! chat (`--follow`) stands for their app open on it: while it runs,
//! their home's client works the chat (lets in whoever it invited,
//! passes them the chat). Each one-off command runs as their own script
//! would ([`Machine::yori`]'s way), so its exit code and `--json` are
//! read exactly.

use super::invites::{Invite, Waits};
use super::{Person, Terminal};
use crate::cli::{Cli, Purpose};
use crate::machine::Machine;
use crate::wait::PROCESS_TIMEOUT;
use anyhow::{Context as _, Result, anyhow, bail};
use serde_json::Value;

/// How long a chat command has: it opens the chat as this home, and an
/// MLS step in a debug build is slow.
const CHAT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// What `yori chat <session> --json` printed: an object per entry.
pub struct ChatRead {
    /// Its exit code (`None`: a signal ended it).
    pub code: Option<i32>,
    /// Each entry's object, in the order printed.
    pub entries: Vec<Value>,
    /// What it said on stderr: where this home stands, why it ended.
    pub stderr: String,
    /// Why it was refused, as `--json` names it (`None`: it wasn't).
    pub why: Option<String>,
}

impl ChatRead {
    /// The texts of the messages read, in order.
    pub fn texts(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e["kind"] == "message")
            .filter_map(|e| e["text"].as_str())
            .map(String::from)
            .collect()
    }
}

impl Person {
    /// They keep `yori chat <session> --follow` open, as their app open
    /// on the chat.
    pub async fn follows_the_chat(&self, t: &Terminal) -> Result<()> {
        self.step(format!("keeps {}'s chat open (`yori chat {} --follow`)", t.session, t.session), async {
            let cli = self.chat_cli()?;
            cli.begin_step();
            cli.open(&self.chat_args(t, &["--follow"]), Purpose::Asks(following(t))).await?;
            Ok(())
        })
        .await
    }

    /// Their window following `t`'s chat shows `text` (its rows joined:
    /// `yori chat` wraps a line at the window's 80 columns, indenting the
    /// rows after its first).
    pub async fn sees_in_the_chat(&self, t: &Terminal, text: &str) -> Result<()> {
        self.step(format!("sees {text:?} in {}'s chat", t.session), async {
            let cli = self.chat_cli()?;
            let label = following(t);
            let shown = |v: &crate::cli::View| v.windows.iter().rev().find(|w| w.asks(&label)).map(|w| w.printed());
            let seen = cli.wait_for(CHAT_TIMEOUT, |v| shown(v).filter(|p| joined(p).contains(text))).await;
            if seen.is_none() {
                let printed = cli.with(|v| shown(v)).unwrap_or_default();
                bail!("their chat window never showed {text:?}; it shows:\n{printed}");
            }
            Ok(())
        })
        .await
    }

    /// Their window following `t`'s chat never showed `text`.
    pub fn never_saw_in_the_chat(&self, t: &Terminal, text: &str) -> Result<()> {
        let cli = self.chat_cli()?;
        let label = following(t);
        let logged = cli.with(|v| {
            v.windows.iter().filter(|w| w.asks(&label)).any(|w| String::from_utf8_lossy(&w.log).contains(text))
        });
        if logged {
            bail!("{self}'s chat window showed {text:?}");
        }
        Ok(())
    }

    /// They close their window following `t`'s chat (Ctrl-C), as they
    /// would their app.
    pub async fn stops_following_the_chat(&self, t: &Terminal) -> Result<()> {
        self.step(format!("closes {}'s chat", t.session), async {
            let cli = self.chat_cli()?;
            let label = following(t);
            let index = cli.with(|v| v.windows.iter().rposition(|w| w.asks(&label) && w.running()));
            let index = index.ok_or_else(|| anyhow!("{self} doesn't follow {}'s chat", t.session))?;
            cli.press_window(index, "\u{3}")?;
            match cli.wait_for(PROCESS_TIMEOUT, |v| v.windows[index].exited.clone()).await {
                Some(_) => Ok(()),
                None => bail!("`yori chat --follow` didn't end on Ctrl-C"),
            }
        })
        .await
    }

    /// Their `yori invite` (`invite`, at the command line), `joiner` let
    /// in, says it waits for them to open the session's chat to let them
    /// into it, and that Ctrl-C leaves letting them in to this home's next
    /// client.
    pub async fn is_told_the_invite_waits_to_let_into_the_chat(&self, invite: &Invite, joiner: &str) -> Result<()> {
        self.step(format!("is told the invite waits for {joiner} to open {}'s chat", invite.session), async {
            let Waits::Window(window) = invite.at else { bail!("{self} invited at the command line") };
            let cli = self.chat_cli()?;
            let waits = format!("waiting for {joiner} (");
            let said =
                format!("to open {}'s chat, to let them into it (Ctrl-C leaves letting {joiner} (", invite.session);
            let left = "in to this home's next client)";
            let told = cli.wait_for(CHAT_TIMEOUT, |v| {
                let printed = v.windows[window].printed().replace('\n', "");
                (printed.contains(&waits) && printed.contains(&said) && printed.contains(left)).then_some(())
            });
            match told.await {
                Some(()) => Ok(()),
                None => bail!(
                    "{self}'s `yori invite` didn't say it waits for {joiner}\n{}",
                    cli.with(|v| v.windows[window].printed())
                ),
            }
        })
        .await
    }

    /// Their `yori invite` (`invite`, at the command line) let `joiner`
    /// into the session's chat itself, once they waited there, and passed
    /// them the chat this home keeps: it says so, and ends (exit 0).
    pub async fn is_told_they_let_into_the_chat(&self, invite: &Invite, joiner: &str) -> Result<()> {
        self.step(format!("is told {joiner} was let into {}'s chat by the invite", invite.session), async {
            let Waits::Window(window) = invite.at else { bail!("{self} invited at the command line") };
            let cli = self.chat_cli()?;
            let said = format!("into {}'s chat, and passed it the chat this home keeps", invite.session);
            let let_in = format!("let {joiner} (");
            let ended = cli.wait_for(CHAT_TIMEOUT, |v| {
                let w = &v.windows[window];
                // As printed, before the window wrapped it.
                let printed = w.printed().replace('\n', "");
                (printed.contains(&let_in) && printed.contains(&said)).then(|| w.exited.clone()).flatten()
            });
            match ended.await.as_deref() {
                Some("exit code 0") => Ok(()),
                _ => bail!(
                    "{self}'s `yori invite` didn't say it let {joiner} in\n{}",
                    cli.with(|v| v.windows[window].printed())
                ),
            }
        })
        .await
    }

    /// `machine`, `t`'s session's, offers their home its chat by its own
    /// device (the machine's own welcome is never joined by
    /// itself), and nothing of the chat reads here before a person accepts
    /// it: their window following the chat shows the offer, apart, with
    /// that device's fingerprint and how to accept it; `yori chat --json`
    /// is refused `offered`, reading no message; and none of `said` (said
    /// in the chat already) is in that window or anything their home keeps.
    pub async fn is_offered_the_chat_by_its_machine(
        &self,
        t: &Terminal,
        machine: &Machine,
        said: &[&str],
    ) -> Result<()> {
        let fingerprint = machine.device_key()?.public().fingerprint();
        let session = &t.session;
        let offer = format!(
            "the machine that relays {session}'s chat ({}) wants to let this home in: accepting lets it read; \
             accept it with yori chat {session} --accept {}",
            fingerprint.short(),
            &fingerprint.hex()[..8]
        );
        self.sees_in_the_chat(t, &offer).await?;
        self.step(format!("reads nothing of {session}'s chat before accepting {}'s offer", machine.name()), async {
            let read = read(self.runs_chat(t, &["--json"]).await?)?;
            if read.code != Some(1) || read.why.as_deref() != Some("offered") || !read.texts().is_empty() {
                bail!(
                    "read before accepting (exit {:?}, {:?}): {:?}\n{}",
                    read.code,
                    read.why,
                    read.texts(),
                    read.stderr
                );
            }
            for text in said {
                self.never_saw_in_the_chat(t, text)?;
            }
            self.0.at.keeps_none_of_the_chat(said)
        })
        .await
    }

    /// They accept the offer of `t`'s chat from `machine`'s own device (the
    /// session's machine), by its fingerprint (`yori chat <session> --accept`), as a
    /// person does: it ends once their home is in the chat (exit 0).
    pub async fn accepts_the_machines_offer(&self, t: &Terminal, machine: &Machine) -> Result<()> {
        self.step(format!("accepts {}'s offer of {}'s chat", machine.name(), t.session), async {
            let print = machine.device_key()?.public().fingerprint().hex();
            let accepted = self.runs_chat(t, &["--accept", &print[..8], "--json"]).await?.exited(0)?.json()?;
            if accepted["accepted"] != true || accepted["device"]["fingerprint"] != print.as_str() {
                bail!("accepted otherwise: {accepted}");
            }
            Ok(())
        })
        .await
    }

    /// They run `yori chat <session> <text>`, and it is sent (exit 0).
    pub async fn says_in_the_chat(&self, t: &Terminal, text: &str) -> Result<()> {
        self.step(format!("says {text:?} in {}'s chat", t.session), async {
            let said = self.runs_chat(t, &[text, "--json"]).await?;
            said.exited(0)?;
            Ok(())
        })
        .await
    }

    /// They run `yori chat <session> <text>` and are refused: exit 1,
    /// `--json`'s `why` as given. What they were told.
    pub async fn is_refused_in_the_chat(&self, t: &Terminal, text: &str, why: &str) -> Result<String> {
        self.step(format!("says {text:?} in {}'s chat and is refused ({why})", t.session), async {
            let said = self.runs_chat(t, &[text, "--json"]).await?;
            let object = said.exited(1)?.json()?;
            if object["why"] != why {
                bail!("refused otherwise: {object}");
            }
            Ok(object["message"].as_str().unwrap_or_default().to_string())
        })
        .await
    }

    /// They run `yori chat <session> --json`: what it printed, whatever
    /// its exit code.
    pub async fn reads_the_chat(&self, t: &Terminal) -> Result<ChatRead> {
        self.step(format!("reads {}'s chat (`yori chat {} --json`)", t.session, t.session), async {
            read(self.runs_chat_of(&t.machine, &t.session, &["--json"]).await?)
        })
        .await
    }

    /// They run `yori chat <id> --json` for `t`'s session by its id (`#…`),
    /// as one that ended is named: what it printed, whatever its exit code.
    pub async fn reads_the_chat_by_id(&self, t: &Terminal, id: &str) -> Result<ChatRead> {
        self.step(format!("reads {}'s chat by its id (`yori chat '{id}' --json`)", t.session), async {
            read(self.runs_chat_of(&t.machine, id, &["--json"]).await?)
        })
        .await
    }

    /// They run `yori chat <session> --devices --json`: its object.
    pub async fn lists_the_chat_devices(&self, t: &Terminal) -> Result<Value> {
        self.step(format!("lists who is in {}'s chat and who waits", t.session), async {
            self.runs_chat(t, &["--devices", "--json"]).await?.exited(0)?.json()
        })
        .await
    }

    /// They run `yori chat <session> --add <who> --yes`: let in (exit 0),
    /// once it is in the chat and passed the chat their home keeps.
    pub async fn lets_into_the_chat(&self, t: &Terminal, who: &str) -> Result<()> {
        self.step(format!("lets {who} into {}'s chat by hand", t.session), async {
            self.runs_chat(t, &["--add", who, "--yes", "--json"]).await?.exited(0)?;
            Ok(())
        })
        .await
    }

    /// As [`Person::lets_into_the_chat`], with their client's connection
    /// cut once as it begins to pass the chat on (`YORI_TEST_CHAT_CUT_PASS`,
    /// a test hook): it waits for the machine, and ends once all of it is
    /// passed.
    pub async fn lets_into_the_chat_with_the_pass_cut(&self, t: &Terminal, who: &str) -> Result<()> {
        self.step(
            format!("lets {who} into {}'s chat by hand, the connection cut as it passes the chat", t.session),
            async {
                let args = self.chat_args(t, &["--add", who, "--yes", "--json"]);
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let cut = [("YORI_TEST_CHAT_CUT_PASS", "1")];
                let said = self
                    .0
                    .at
                    .yori_with_in_background(&args, &cut, CHAT_TIMEOUT)
                    .await
                    .context("running yori chat")??;
                let words = said.stderr.replace('\n', " ");
                let waited = words.contains("isn't answering: waiting for it");
                let passed = words.contains("and passed it the chat this home keeps");
                if !(waited && passed && words.contains("cut its connection")) {
                    bail!(
                        "{self}'s `yori chat --add` didn't wait out the cut and pass the chat (exit {:?}): {}",
                        said.code,
                        said.stderr
                    );
                }
                said.exited(0)?;
                Ok(())
            },
        )
        .await
    }

    /// `yori chat <session> <rest>` for `t`'s session.
    async fn runs_chat(&self, t: &Terminal, rest: &[&str]) -> Result<crate::machine::Said> {
        self.runs_chat_of(&t.machine, &t.session, rest).await
    }

    /// `yori chat <session> <rest>` for `session` on `machine`, as their
    /// own script would run it, at the machine they're at.
    async fn runs_chat_of(&self, machine: &str, session: &str, rest: &[&str]) -> Result<crate::machine::Said> {
        let args = self.chat_args_of(machine, session, rest);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.0.at.yori_in_background(&args, CHAT_TIMEOUT).await.context("running yori chat")?
    }

    fn chat_args(&self, t: &Terminal, rest: &[&str]) -> Vec<String> {
        self.chat_args_of(&t.machine, &t.session, rest)
    }

    /// `chat <session> <rest>`, with `--on` when the session's machine
    /// isn't the one they're at.
    fn chat_args_of(&self, machine: &str, session: &str, rest: &[&str]) -> Vec<String> {
        let mut args = vec!["chat".to_string(), session.to_string()];
        args.extend(rest.iter().map(|arg| arg.to_string()));
        if machine != self.0.at.name() {
            args.extend(["--on".to_string(), machine.to_string()]);
        }
        args
    }

    fn chat_cli(&self) -> Result<&Cli> {
        self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} isn't at the yori command line"))
    }
}

/// What `yori chat --json` printed, as read.
fn read(said: crate::machine::Said) -> Result<ChatRead> {
    let lines = said.stdout.lines().filter(|line| line.starts_with('{'));
    let objects: Vec<Value> = lines.map(serde_json::from_str).collect::<Result<_, _>>().context("--json")?;
    let why = objects.iter().find(|o| o["outcome"] == "refused").and_then(|o| o["why"].as_str()).map(String::from);
    let entries = objects.into_iter().filter(|o| o.get("kind").is_some()).collect();
    Ok(ChatRead { code: said.code, entries, stderr: said.stderr, why })
}

/// What a chat window printed, its rows joined again: a row after a
/// line's first is indented.
fn joined(printed: &str) -> String {
    printed.replace("\n    ", "").replace('\n', "")
}

/// What their window following `t`'s chat is called.
fn following(t: &Terminal) -> String {
    format!("chat {}", t.session)
}
