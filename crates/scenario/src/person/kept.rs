//! Exited and kept terminals: removing one that
//! exited, marking one kept, and what the list says of them. Protocol
//! people only, for now.

use super::{Person, Terminal};
use crate::client::{self, Reply};
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, SessionInfo, TerminalInfo, TerminalState};

impl Person {
    /// Remove `t`, which has exited, from the list (`yori rm`). Fails if
    /// refused.
    pub async fn removes(&self, t: &Terminal) -> Result<()> {
        if let Some(cli) = &self.0.cli {
            return self.cli_removes(cli, t).await;
        }
        let ask = |id| ClientMsg::Remove { id, terminal: t.address.clone() };
        self.done(t, format!("removes {t} from the list"), "remove", ask).await
    }

    /// Mark `t` kept (`yori keep`): if its program is gone without ending
    /// by itself, it comes back as a fresh shell. Fails if refused.
    pub async fn keeps(&self, t: &Terminal) -> Result<()> {
        let ask = |id| ClientMsg::Keep { id, terminal: t.address.clone(), keep: true };
        self.done(t, format!("keeps {t}"), "keep", ask).await
    }

    /// A request about `t` answered `Done`.
    async fn done(&self, t: &Terminal, what: String, verb: &str, ask: impl FnOnce(u64) -> ClientMsg) -> Result<()> {
        if self.0.cli.is_some() {
            bail!("{self} is at the command line: to {verb} a terminal there isn't a step yet");
        }
        self.step(what, async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            match c.request(ask, CHECK_TIMEOUT).await? {
                Some(Reply::Done) => Ok(()),
                Some(Reply::Error(e)) => bail!("{self} couldn't {verb} {t}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} on asking to {verb} {t}"),
                None => bail!("{self} got no answer from the daemon within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// `t` is listed as exited (with exit code `code`, if given).
    pub fn sees_listed_exited(&self, t: &Terminal) -> Expect<'_> {
        self.listed_as(format!("sees {t} listed as exited"), t, |i| matches!(i.state, TerminalState::Exited { .. }))
    }

    /// `t` is listed as running and kept.
    pub fn sees_listed_kept(&self, t: &Terminal) -> Expect<'_> {
        self.listed_as(format!("sees {t} listed as running and kept"), t, |i| {
            i.keep && i.state == TerminalState::Running
        })
    }

    /// `t` is listed as running and not kept.
    pub fn sees_listed_not_kept(&self, t: &Terminal) -> Expect<'_> {
        self.listed_as(format!("sees {t} listed as running, not kept"), t, |i| {
            !i.keep && i.state == TerminalState::Running
        })
    }

    /// `t`'s session's id and its own, as the list says them.
    pub async fn ids_of(&self, t: &Terminal) -> Result<(u64, u64)> {
        self.step(format!("looks up the ids of {t} and its session"), async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            let (list, found) = c.list_until(CHECK_TIMEOUT, |list| find(list, &t.address).is_some()).await?;
            match find(&list, &t.address) {
                Some((session, info)) if found => Ok((session, info.id)),
                _ => bail!("{t} isn't listed: the list was {}", client::names(&list).join(", ")),
            }
        })
        .await
    }

    fn listed_as(&self, what: String, t: &Terminal, is: fn(&TerminalInfo) -> bool) -> Expect<'_> {
        let t = t.clone();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            if self.0.cli.is_some() {
                bail!("{self} is at the command line: this check is for protocol people");
            }
            let c = self.client_for(&t)?;
            self.0.machine.grant(&c, &t.session)?;
            let says = |list: &[SessionInfo]| find(list, &t.address).is_some_and(|(_, i)| is(i));
            let (last, agreed) = c.list_until(within, says).await?;
            if agreed {
                return Ok(());
            }
            let seen = match find(&last, &t.address) {
                Some((_, i)) => format!("{:?}{}", i.state, if i.keep { ", kept" } else { "" }),
                None => "not listed".into(),
            };
            bail!("expected: {self} {what}\nstill not so after {}; the list says it is {seen}", client::secs(within))
        })
    }
}

/// The terminal at `address` (`session/number`) in `list`, with its
/// session's id.
fn find<'a>(list: &'a [SessionInfo], address: &str) -> Option<(u64, &'a TerminalInfo)> {
    list.iter()
        .find_map(|s| s.terminals.iter().find(|t| format!("{}/{}", s.name, t.number) == address).map(|t| (s.id, t)))
}
