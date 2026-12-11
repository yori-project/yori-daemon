//! A checked end: ending a terminal only if nobody is on it but those
//! named, by the names its listing counts them by; whom a refusal names;
//! and who the list and each removal say ended and removed it. Protocol
//! people only.

use super::{Person, Terminal};
use crate::client::{self, Reply};
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Result, anyhow, bail};
use yori_proto::{ClientMsg, PersonId, Refusal, ServerMsg, SessionInfo, TerminalState, Watcher};

// Steps.
impl Person {
    /// They end `t` only if nobody is on it but them and those `named` (by
    /// the names their listing counts them by). Fails unless it ended.
    pub async fn ends_checked(&self, t: &Terminal, named: &[&str]) -> Result<()> {
        let what = format!("ends {t} if nobody but {} is on it", names(named));
        match self.end_checked(t, what, named).await? {
            ServerMsg::Done { .. } => Ok(()),
            other => bail!("{self}'s checked end of {t} was answered {other:?}"),
        }
    }

    /// Their checked end of `t`, naming `named`, is refused, naming
    /// exactly `on_it` (in the listing's order, which member ids set, so
    /// any order here) and exactly whom their listing counts on it, in its
    /// order: nothing ends.
    pub async fn is_refused_ending_checked(&self, t: &Terminal, named: &[&str], on_it: &[&str]) -> Result<()> {
        let what = format!("is refused ending {t} naming {}: {} on it", names(named), names(on_it));
        let answer = self.end_checked(t, what, named).await?;
        let ServerMsg::Refused { refusal: Refusal::Watched { people }, .. } = answer else {
            bail!("{self}'s checked end of {t} was answered {answer:?}, not refused naming {}", names(on_it))
        };
        let mut said: Vec<&str> = people.iter().map(|w| w.name.as_str()).collect();
        said.sort_unstable();
        let mut on_it = on_it.to_vec();
        on_it.sort_unstable();
        if said != on_it {
            bail!("{self}'s checked end of {t} was refused naming {said:?}, not {on_it:?}");
        }
        let listed = others(&self.client_for(t)?.listing(), &t.address);
        if people != listed {
            bail!("{self} was refused naming {people:?}, but their listing counts {listed:?} on {t}");
        }
        Ok(())
    }

    /// Their checked end of `t` is refused: it isn't theirs to end.
    pub async fn is_not_allowed_to_end_checked(&self, t: &Terminal) -> Result<()> {
        let answer = self.end_checked(t, format!("is not allowed to end {t}"), &[]).await?;
        match answer {
            ServerMsg::Refused { refusal: Refusal::NotAllowed, .. } => Ok(()),
            other => bail!("{self}'s checked end of {t} was answered {other:?}, not refused as not theirs"),
        }
    }

    /// `EndChecked` of `t`, naming those of `named` their listing counts
    /// on it (a name it doesn't count is named by no one): the answer.
    async fn end_checked(&self, t: &Terminal, what: String, named: &[&str]) -> Result<ServerMsg> {
        if self.0.cli.is_some() {
            bail!("{self} is at the command line: a checked end is for protocol people");
        }
        self.step(what, async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            // Named by the names their listing counts, once it has them all.
            let counted = |list: &[SessionInfo]| others(list, &t.address);
            let all_named = |list: &[SessionInfo]| named.iter().all(|n| counted(list).iter().any(|w| w.name == *n));
            let (list, _) = c.list_until(CHECK_TIMEOUT, all_named).await?;
            let ids: Vec<PersonId> =
                counted(&list).into_iter().filter(|w| named.contains(&w.name.as_str())).map(|w| w.id).collect();
            self.begin_step();
            let ask = |id| ClientMsg::EndChecked { id, terminal: t.address.clone(), others: ids };
            match c.request(ask, CHECK_TIMEOUT).await? {
                Some(Reply::Done) => Ok(ServerMsg::Done { id: 0 }),
                Some(Reply::Answer(answer)) => Ok(*answer),
                Some(other) => bail!("{self}'s checked end of {t} was answered {other:?}"),
                None => bail!("{self}'s checked end of {t} wasn't answered within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }
}

// Checks.
impl Person {
    /// Their list says `t` exited, ended by `by` (by the name it is shown
    /// to them: `None`, it ended by itself).
    pub fn sees_ended_by(&self, t: &Terminal, by: Option<&str>) -> Expect<'_> {
        let (t, by) = (t.clone(), by.map(str::to_string));
        let what = match &by {
            Some(by) => format!("sees {t} ended by {by}"),
            None => format!("sees {t} ended by itself"),
        };
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.client_for(&t)?;
            self.0.machine.grant(&c, &t.session)?;
            let ended_by = |list: &[SessionInfo]| match listed(list, &t.address).map(|i| &i.state) {
                Some(TerminalState::Exited { ended_by, .. }) => Some(ended_by.as_ref().map(|p| p.name.clone())),
                _ => None,
            };
            let (last, agreed) = c.list_until(within, |list| ended_by(list) == Some(by.clone())).await?;
            if agreed {
                return Ok(());
            }
            let says = ended_by(&last);
            bail!("expected: {self} {what}\nstill not so after {}; the list says {says:?}", client::secs(within))
        })
    }

    /// They were told `t` was removed by `by`, ended by `ended_by` (each
    /// by the name it is shown to them), and no longer list it.
    pub fn is_told_removed_by(&self, t: &Terminal, by: &str, ended_by: &str) -> Expect<'_> {
        let (address, by, ended_by) = (t.address.clone(), by.to_string(), ended_by.to_string());
        let what = format!("is told {by} removed {t}, ended by {ended_by}");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.protocol()?;
            let told = |v: &client::View| {
                let sub = v.subscription.as_ref()?;
                let named = |p: &Option<yori_proto::Person>, name: &str| p.as_ref().is_some_and(|p| p.name == name);
                let removed = sub
                    .removed
                    .iter()
                    .any(|r| r.address == address && named(&r.by, &by) && named(&r.ended_by, &ended_by));
                (removed && !client::listed(&sub.sessions, &address)).then_some(())
            };
            if c.wait_for(within, told).await.is_some() {
                return Ok(());
            }
            let removed = c.with(|v| v.subscription.as_ref().map(|s| format!("{:?}", s.removed)));
            Err(anyhow!(
                "expected: {self} {what}\nstill not so after {}; they were told {removed:?}",
                client::secs(within)
            ))
        })
    }
}

fn names(named: &[&str]) -> String {
    if named.is_empty() { "nobody".into() } else { named.join(" and ") }
}

/// The terminal at `address` in `list`.
fn listed<'a>(list: &'a [SessionInfo], address: &str) -> Option<&'a yori_proto::TerminalInfo> {
    let (session, number) = address.split_once('/')?;
    let s = list.iter().find(|s| s.name == session)?;
    s.terminals.iter().find(|t| t.number.to_string() == number || t.name.as_deref() == Some(number))
}

/// Everyone on the terminal at `address` but this connection, as `list`
/// counts them: each member's `counted_as`, once, in the listing's order.
fn others(list: &[SessionInfo], address: &str) -> Vec<Watcher> {
    let Some(t) = listed(list, address) else { return Vec::new() };
    let members = list.iter().flat_map(|s| &s.members);
    let mut counted: Vec<Watcher> = Vec::new();
    for w in members.filter(|m| m.watching.contains(&t.id) && !m.this_connection).filter_map(|m| m.counted_as.clone()) {
        if !counted.iter().any(|c| c.id == w.id) {
            counted.push(w);
        }
    }
    counted
}
