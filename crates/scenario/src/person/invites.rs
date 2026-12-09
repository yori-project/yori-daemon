//! Invites and joining with a key code: an
//! owner invites someone to a session and confirms who joins; someone at
//! another machine joins with the code across the run's network; an owner
//! removes a member, who is cut off at once.
//!
//! A protocol person invites with `Invite` and confirms on the invite's
//! channel; a CLI person runs `yori invite` in a window of its own and
//! answers there. Joining dials the inviting machine on `yori-pair`
//! through the run's link, with the joiner's machine's key, proves the
//! code, and both people compare the six digits their screens show: each
//! says yes only if they match (a protocol joiner as the client crate
//! does, a CLI joiner by `yori join`, which then attaches to the session).

mod joining;
mod members;

use super::{Person, Terminal, an};
use crate::cli::{Cli, Purpose};
use crate::client::{self, Reply};
use crate::machine::Machine;
use crate::wait::{CHECK_TIMEOUT, Expect, PROCESS_TIMEOUT};
use anyhow::{Context as _, Result, anyhow, bail};
use std::time::Duration;
use yori_net::code::KeyCode;
use yori_proto::{ClientMsg, JoinOutcome, Role};

/// An invite someone made: its key code, and where they confirm who joins
/// with it.
#[derive(Clone)]
pub struct Invite {
    code: String,
    /// Its verifier, as the inviting machine's `trust.json` kept it while
    /// the invite was live: as secret as the code.
    verifier: Option<String>,
    machine: Machine,
    by: Person,
    pub(super) session: String,
    role: Role,
    /// A protocol person's invite channel, or a CLI person's `yori
    /// invite` window.
    pub(super) at: Waits,
}

#[derive(Clone, Copy)]
pub(super) enum Waits {
    Channel(u16),
    Window(usize),
}

impl Invite {
    /// Its key code, as the person who invited was shown it.
    pub fn code(&self) -> &str {
        &self.code
    }
}

impl std::fmt::Display for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}'s invite to {}", self.by, self.session)
    }
}

/// The verifier `machine`'s `trust.json` keeps for the live invite of
/// `code`.
fn verifier_of(machine: &Machine, code: &str) -> Option<String> {
    kept_invite(machine, code).map(|i| i.code.expose().clone())
}

/// What `machine`'s `trust.json` keeps of the live invite of `code`, found
/// by the code's tag.
fn kept_invite(machine: &Machine, code: &str) -> Option<yori_net::trust::Invite> {
    let tag = KeyCode::parse(code).ok()?.tag();
    match yori_net::trust::load(machine.home()) {
        yori_net::trust::TrustLoad::Read(t) => t.invites.into_iter().find(|i| i.tag == tag),
        _ => None,
    }
}

/// The key code a `yori invite` window printed, on a line of its own.
fn code_in(printed: &str) -> Option<String> {
    printed
        .lines()
        .map(str::trim)
        .find(|l| KeyCode::parse(l).is_ok() && l.matches('-').count() == 3)
        .map(str::to_string)
}

/// `482 · 913` as the CLI shows it, in what `prompt` printed after `says`.
pub(super) fn digits_after(printed: &str, says: &str) -> Option<String> {
    let at = printed.rfind(says)?;
    let rest = &printed[at + says.len()..];
    // A line the window wrapped reads with a newline in it.
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || matches!(c, ' ' | '·' | '\n')).collect();
    let digits: String = digits.chars().filter(|c| c.is_ascii_digit()).collect();
    (digits.len() == 6).then_some(digits)
}

impl Person {
    /// Invite someone to `t`'s session as `role`, for the default 10
    /// minutes: `yori invite <session> --role <role>` at the command line,
    /// `Invite` over the protocol. Returns the invite with its key code.
    pub async fn invites(&self, t: &Terminal, role: Role) -> Result<Invite> {
        self.invites_for(t, role, Duration::from_secs(u64::from(yori_proto::INVITE_SECONDS))).await
    }

    /// As [`Person::invites`], the key code working for `expires` (whole
    /// seconds, 1 to 3600).
    pub async fn invites_for(&self, t: &Terminal, role: Role, expires: Duration) -> Result<Invite> {
        let secs = u32::try_from(expires.as_secs()).unwrap_or(u32::MAX);
        let what = format!("invites someone to {} as {}, for {secs} s", t.session, an(role));
        self.step(what, async {
            self.on_machine_of(t)?;
            if let Some(cli) = &self.0.cli {
                let mut args = vec!["invite".to_string(), t.session.clone(), "--role".into()];
                args.push(super::role_word(role).into());
                args.extend(["--expires".to_string(), format!("{secs}s")]);
                cli.begin_step();
                let window = cli.open(&args, Purpose::Command).await?;
                // A new process's first words.
                let code = cli.wait_for(PROCESS_TIMEOUT, |v| code_in(&v.windows[window].printed())).await;
                let Some(code) = code else {
                    bail!("{self}'s `yori invite` printed no key code\n{}", cli.with(|v| v.windows[window].printed()))
                };
                return Ok(Invite {
                    verifier: verifier_of(&self.0.machine, &code),
                    code,
                    machine: self.0.machine.clone(),
                    by: self.clone(),
                    session: t.session.clone(),
                    role,
                    at: Waits::Window(window),
                });
            }
            let c = self.protocol()?;
            self.begin_step();
            let ask = |id| ClientMsg::Invite { id, session: t.session.clone(), role, expires: secs };
            let channel = match c.request(ask, CHECK_TIMEOUT).await? {
                Some(Reply::Inviting(channel)) => channel,
                Some(Reply::Error(e)) => bail!("{self} couldn't invite anyone to {}: {e}", t.session),
                Some(other) => bail!("{self} was answered {other:?} on inviting someone to {}", t.session),
                None => bail!("{self} got no answer to inviting someone within {}", client::secs(CHECK_TIMEOUT)),
            };
            let code = c.with(|v| v.invites.get(&channel).and_then(|i| i.code.clone()));
            let code = code.context("the invite came without its key code")?;
            Ok(Invite {
                verifier: verifier_of(&self.0.machine, &code),
                code,
                machine: self.0.machine.clone(),
                by: self.clone(),
                session: t.session.clone(),
                role,
                at: Waits::Channel(channel),
            })
        })
        .await
    }

    /// They confirm who joins with `invite` from now on (`InviteWait`), as
    /// an owner of its machine does once the connection that invited has
    /// gone (a daemon restart): the invite, waited on by them. Fails if it
    /// isn't live there any more.
    pub async fn waits_on(&self, invite: &Invite) -> Result<Invite> {
        self.step(format!("waits on {invite} to confirm who joins with it"), async {
            let kept = kept_invite(&invite.machine, &invite.code);
            let id = kept.with_context(|| format!("{} keeps no live {invite}", invite.machine.name()))?.id;
            let c = self.protocol()?;
            self.begin_step();
            let channel = match c.request(|ask| ClientMsg::InviteWait { id: ask, invite: id }, CHECK_TIMEOUT).await? {
                Some(Reply::Inviting(channel)) => channel,
                Some(Reply::Error(e)) => bail!("{self} couldn't wait on {invite}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} on waiting on {invite}"),
                None => bail!("{self} got no answer to waiting on {invite} within {}", client::secs(CHECK_TIMEOUT)),
            };
            Ok(Invite { by: self.clone(), at: Waits::Channel(channel), ..invite.clone() })
        })
        .await
    }

    /// The invite they made lets nobody in any more, saying `why` (part of
    /// what they're told: "it expired").
    pub fn sees_the_invite_end<'a>(&'a self, invite: &'a Invite, why: &str) -> Expect<'a> {
        let what = format!("sees {invite} end: {why}");
        let why = why.to_string();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            match invite.at {
                Waits::Channel(channel) => {
                    let c = self.protocol()?;
                    let over = c.wait_for(within, |v| v.invites.get(&channel).and_then(|i| i.over.clone())).await;
                    match over {
                        Some(said) if said.contains(&why) => Ok(()),
                        Some(said) => bail!("expected: {self} {what}\nit ended saying {said:?}"),
                        None => bail!("expected: {self} {what}\nstill live after {}", client::secs(within)),
                    }
                }
                Waits::Window(window) => {
                    let cli = self.cli()?;
                    let says = cli.wait_for(within, |v| {
                        let printed = v.windows[window].printed();
                        (printed.contains("lets nobody in any more") && printed.contains(&why)).then_some(())
                    });
                    match says.await {
                        Some(()) => Ok(()),
                        None => bail!("expected: {self} {what}\n{}", cli.with(|v| v.windows[window].printed())),
                    }
                }
            }
        })
    }

    /// No machine's daemon log ever held `invite`'s key code or its
    /// verifier. Checks at once.
    pub fn sees_no_secret_logged(&self, invite: &Invite, machines: &[&Machine]) -> Result<()> {
        let what = format!("finds neither {invite}'s key code nor its verifier in any daemon's log");
        let result = (|| {
            let verifier = invite.verifier.as_ref().context("the invite's verifier was never read")?;
            for m in machines {
                let log = std::fs::read_to_string(m.home().join("daemon.log")).unwrap_or_default();
                if log.is_empty() {
                    bail!("{}'s daemon logged nothing at all", m.name());
                }
                for (secret, which) in [(&invite.code, "key code"), (verifier, "verifier")] {
                    if log.contains(secret.as_str()) {
                        bail!("{}'s daemon log holds the {which}", m.name());
                    }
                }
            }
            Ok(())
        })();
        self.0.steps.record_now(&self.0.name, what, result)
    }

    fn cli(&self) -> Result<&Cli> {
        self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} isn't at the yori command line"))
    }

    /// Confirm the join `invite` is asked about by `joiner`, who sees
    /// `digits`: yes only if this person's screen shows the same.
    async fn confirms_join(
        &self,
        invite: &Invite,
        joiner: &str,
        key: Option<yori_net::PublicKey>,
        digits: &str,
    ) -> Result<()> {
        match invite.at {
            Waits::Channel(channel) => {
                let c = self.protocol()?;
                let asked = c
                    .wait_for(CHECK_TIMEOUT, |v| {
                        v.invites.get(&channel)?.asked.iter().rev().find(|a| a.name == joiner).cloned()
                    })
                    .await;
                let asked = asked.with_context(|| format!("{self} wasn't asked to let {joiner} in"))?;
                // Told by the key they proved, never only by the name they offer.
                if let Some(key) = key
                    && asked.fingerprint != key.fingerprint()
                {
                    bail!("{self} was asked about a {joiner} with another key ({})", asked.fingerprint.short());
                }
                let yes = asked.code == digits;
                c.send(channel, ClientMsg::ConfirmJoin { id: c.next_id(), join: asked.join, yes })?;
                if !yes {
                    bail!("{self}'s screen showed {} and {joiner}'s {digits}: {self} said no", asked.code);
                }
                Ok(())
            }
            Waits::Window(window) => {
                let cli = self.cli()?;
                let says = format!("{joiner} (");
                let shown = cli
                    .wait_for(CHECK_TIMEOUT, |v| {
                        let printed = v.windows[window].printed();
                        printed.contains(&says).then(|| digits_after(&printed, "does their screen show ")).flatten()
                    })
                    .await;
                let shown = shown.with_context(|| {
                    format!(
                        "{self}'s `yori invite` didn't ask about {joiner}\n{}",
                        cli.with(|v| v.windows[window].printed())
                    )
                })?;
                let yes = shown == digits;
                cli.press_window(window, if yes { "y\r" } else { "n\r" })?;
                if !yes {
                    bail!("{self}'s screen showed {shown} and {joiner}'s {digits}: {self} said no");
                }
                Ok(())
            }
        }
    }

    /// The person who invited was told `joiner` joined.
    async fn is_told_joined(&self, invite: &Invite, joiner: &str) -> Result<()> {
        match invite.at {
            Waits::Channel(channel) => {
                let c = self.protocol()?;
                let ended = c
                    .wait_for(CHECK_TIMEOUT, |v| {
                        let i = v.invites.get(&channel)?;
                        let asked = i.asked.iter().rev().find(|a| a.name == joiner)?;
                        i.ended.iter().find(|(j, _)| *j == asked.join).map(|(_, o)| o.clone())
                    })
                    .await;
                match ended {
                    Some(JoinOutcome::LetIn) => Ok(()),
                    Some(JoinOutcome::Refused(why)) => bail!("{joiner} wasn't let in: {why}"),
                    None => bail!("{self} wasn't told how {joiner}'s join ended"),
                }
            }
            Waits::Window(window) => {
                let cli = self.cli()?;
                let says = format!("joined {} as", invite.session);
                match cli.wait_for(CHECK_TIMEOUT, |v| v.windows[window].printed().contains(&says).then_some(())).await {
                    Some(()) => Ok(()),
                    None => bail!("{self} wasn't told {joiner} joined\n{}", cli.with(|v| v.windows[window].printed())),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
