//! A person running a command, reading, writing and editing files, and
//! putting a file next to a terminal on a machine, without a terminal of
//! their own (S-026 to S-028). Protocol people only:
//! the daemon decides each by their grant, so a viewer or editor is
//! refused what an owner may do.

mod files;

pub use files::FileRead;

use super::Person;
use crate::Machine;
use crate::client::{self, Reply, Transfer, TransferEnd};
use crate::wait::{Expect, PROCESS_TIMEOUT};
use anyhow::{Context as _, Result, anyhow, bail};
use bytes::Bytes;
use yori_proto::{ClientMsg, ExecEnd, MAX_EXEC_OUTPUT};

/// A command a person ran on a machine: what it showed them is in their
/// view, by the request that began it.
#[derive(Debug, Clone)]
pub struct Run {
    machine: String,
    id: u64,
    /// How the story calls it: its command line.
    what: String,
}

impl std::fmt::Display for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "`{}`", self.what)
    }
}

/// Every command a person runs gets a clean, known environment: the
/// machine's scratch home and selected login shell, so nothing
/// depends on whose machine runs the scenario.
fn clean_env(machine: &Machine) -> Result<Vec<(String, String)>> {
    let home = machine.home().display().to_string();
    let shell = machine.shell().to_str().context("remote exec needs a UTF-8 fixture shell path")?;
    Ok(vec![
        ("HOME".into(), home),
        ("SHELL".into(), shell.into()),
        ("PATH".into(), crate::machine::path_for(machine.home())),
    ])
}

// Steps.
impl Person {
    /// Start running `argv` on `machine` (through its user's login shell)
    /// and carry on while it runs. Fails if refused.
    pub async fn starts_running(&self, machine: &Machine, argv: &[&str]) -> Result<Run> {
        self.starts_running_with(machine, argv, None, None).await
    }

    /// As [`Person::starts_running`], ended after `timeout` seconds, with
    /// `stdin` as its input.
    pub async fn starts_running_with(
        &self,
        machine: &Machine,
        argv: &[&str],
        timeout: Option<u32>,
        stdin: Option<&str>,
    ) -> Result<Run> {
        let what = argv.join(" ");
        let mut said = format!("runs `{what}` on {}", machine.name());
        if let Some(t) = timeout {
            said.push_str(&format!(", ended after {t} s"));
        }
        if let Some(input) = stdin {
            said.push_str(&format!(", given {input:?}"));
        }
        self.step(said, async {
            let c = self.client_on(machine)?;
            self.begin_step();
            let environment = clean_env(machine)?;
            let exec = |id| ClientMsg::Exec {
                id,
                argv: argv.iter().map(|a| a.to_string()).collect(),
                cwd: None,
                env: environment,
                stdin: stdin.map(|s| Bytes::copy_from_slice(s.as_bytes())),
                timeout,
            };
            let id = c.send_request(exec)?;
            // It is answered once its process has started.
            match c.answer(id, PROCESS_TIMEOUT).await {
                Some(Reply::Opened) => Ok(Run { machine: machine.name().into(), id, what: what.clone() }),
                Some(Reply::Error(e)) => bail!("{self} couldn't run `{what}`: {e}"),
                Some(other) => bail!("{self} was answered {other:?} to running `{what}`"),
                None => bail!("{self} got no answer to running `{what}` within {}", client::secs(PROCESS_TIMEOUT)),
            }
        })
        .await
    }

    /// Run `argv` on `machine` and wait for it to end. Fails if refused.
    pub async fn runs(&self, machine: &Machine, argv: &[&str]) -> Result<Run> {
        let run = self.starts_running(machine, argv).await?;
        self.sees_it_end(&run).await?;
        Ok(run)
    }

    /// Ask to run `argv` without expecting it to work; follow with `is_refused`.
    pub async fn tries_to_run(&self, machine: &Machine, argv: &[&str]) -> Result<()> {
        self.step(format!("tries to run `{}` on {}", argv.join(" "), machine.name()), async {
            let c = self.protocol()?;
            self.begin_step();
            let argv = argv.iter().map(|a| a.to_string()).collect();
            let environment = clean_env(machine)?;
            c.send_request(|id| ClientMsg::Exec { id, argv, cwd: None, env: environment, stdin: None, timeout: None })?;
            Ok(())
        })
        .await
    }

    /// Their app goes away (its connection closes) with whatever it runs.
    pub async fn hangs_up(&self) -> Result<()> {
        self.step("closes their app (its connection to the daemon goes)".into(), async {
            self.protocol()?.close();
            Ok(())
        })
        .await
    }
}

// Expectations.
impl Person {
    /// `run` has ended.
    pub fn sees_it_end(&self, run: &Run) -> Expect<'_, ExecEnd> {
        self.about(run, format!("sees {run} end"), |t| match &t.end {
            Some(TransferEnd::Exec(end)) => Some(Ok(*end)),
            Some(other) => Some(Err(anyhow!("it ended {other:?}"))),
            None => None,
        })
    }

    /// `run` ended with exit code `code`.
    pub fn sees_it_exit_with(&self, run: &Run, code: u32) -> Expect<'_, ExecEnd> {
        self.about(run, format!("sees {run} exit with code {code}"), move |t| match &t.end {
            Some(TransferEnd::Exec(end)) if end.code == Some(code) => Some(Ok(*end)),
            Some(other) => Some(Err(anyhow!("it ended {other:?}"))),
            None => None,
        })
    }

    /// `run` ran past its timeout and was ended.
    pub fn sees_it_time_out(&self, run: &Run) -> Expect<'_, ExecEnd> {
        self.about(run, format!("sees {run} ended at its timeout"), |t| match &t.end {
            Some(TransferEnd::Exec(end)) if end.timed_out && end.code.is_none() => Some(Ok(*end)),
            Some(other) => Some(Err(anyhow!("it ended {other:?}"))),
            None => None,
        })
    }

    /// `run` has written `text` to its stdout, so far.
    pub fn was_shown(&self, run: &Run, text: &str) -> Expect<'_, String> {
        let text = text.to_string();
        self.about(run, format!("is shown {text:?} from {run}"), move |t| {
            let out = String::from_utf8_lossy(&t.stdout).into_owned();
            out.contains(&text).then_some(Ok(out))
        })
    }

    /// `run` has written `text` to its stderr, so far.
    pub fn was_shown_on_stderr(&self, run: &Run, text: &str) -> Expect<'_, String> {
        let text = text.to_string();
        self.about(run, format!("is shown {text:?} on stderr from {run}"), move |t| {
            let err = String::from_utf8_lossy(&t.stderr).into_owned();
            err.contains(&text).then_some(Ok(err))
        })
    }

    /// `run` wrote more than an exec's bound to stdout: exactly the bound
    /// reached them, and its end says the rest was cut.
    pub fn sees_its_output_cut(&self, run: &Run) -> Expect<'_> {
        self.about(run, format!("sees {run}'s output cut at {}", size(MAX_EXEC_OUTPUT)), |t| match &t.end {
            Some(TransferEnd::Exec(end)) if end.stdout_cut && t.stdout.len() == MAX_EXEC_OUTPUT => Some(Ok(())),
            Some(other) => Some(Err(anyhow!("it ended {other:?} with {} of stdout", size(t.stdout.len())))),
            None => None,
        })
    }

    /// The daemon they reached said, as they connected, that it can do
    /// `what` (a capability: `exec`, `files`, `put`). Checks at once.
    pub fn is_told_the_daemon_can(&self, what: &str) -> Result<()> {
        let result = self.protocol().and_then(|c| match c.capabilities.iter().any(|w| w == what) {
            true => Ok(()),
            false => Err(anyhow!("{self}'s daemon says it can only {:?}", c.capabilities)),
        });
        self.0.steps.record_now(&self.0.name, format!("is told the daemon can {what:?}"), result)
    }

    /// The process id `run` printed as its first line (`echo $$`).
    pub fn pid_of(&self, run: &Run) -> Result<u32> {
        let result = self.protocol().and_then(|c| {
            let first = c.with(|v| v.transfers.get(&run.id).map(|t| String::from_utf8_lossy(&t.stdout).into_owned()));
            let first = first.ok_or_else(|| anyhow!("{self} never ran {run}"))?;
            let line = first.lines().next().unwrap_or_default().trim().to_string();
            line.parse().map_err(|_| anyhow!("{run}'s first line is {line:?}, not a process id"))
        });
        self.0.steps.record_now(&self.0.name, format!("reads the pid {run} printed"), result)
    }

    /// Wait for `check` of what `run` showed them to say yes (`Some(Ok)`)
    /// or no (`Some(Err)`).
    fn about<T: Send + 'static>(
        &self,
        run: &Run,
        what: String,
        mut check: impl FnMut(&Transfer) -> Option<Result<T>> + Send + 'static,
    ) -> Expect<'_, T> {
        let run = run.clone();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            if run.machine != self.0.machine.name() {
                bail!("{run} ran on {}, and {self} is on {}", run.machine, self.0.machine.name());
            }
            let c = self.protocol()?;
            let found = c.wait_for(within, |v| v.transfers.get(&run.id).and_then(&mut check)).await;
            match found {
                Some(result) => result.map_err(|e| anyhow!("expected: {self} {what}\n{e}")),
                None => {
                    let seen = c.with(|v| {
                        v.transfers.get(&run.id).map(|t| {
                            format!(
                                "stdout {:?}, stderr {:?}, end {:?}",
                                String::from_utf8_lossy(&t.stdout[..t.stdout.len().min(200)]),
                                String::from_utf8_lossy(&t.stderr[..t.stderr.len().min(200)]),
                                t.end
                            )
                        })
                    });
                    Err(anyhow!(
                        "expected: {self} {what}\nstill not so after {}; {}",
                        client::secs(within),
                        seen.unwrap_or_else(|| "nothing was shown of it".into())
                    ))
                }
            }
        })
    }
}

/// `12 bytes`, `3 MiB`.
fn size(n: usize) -> String {
    if n >= 1 << 20 && n.is_multiple_of(1 << 20) { format!("{} MiB", n >> 20) } else { format!("{n} bytes") }
}
