//! A person's app watching a machine's sessions (S-021): a connection of
//! its own, subscribed to them, which may drop and connect again, resuming
//! where it was. What it was told is in its [`Subscription`]: the snapshot
//! with every event applied in turn, and anything that came out of order.

mod resuming;

use super::{Person, Terminal};
use crate::Machine;
use crate::client::{self, Begun, Client, Reply, Subscription};
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Context as _, Result, anyhow, bail};
use std::sync::Arc;
use yori_proto::{AgentNeeds, AgentState, ClientMsg, Resume, SessionInfo, TerminalInfo};

// Steps.
impl Person {
    /// Their app watches `machine`'s sessions, on a connection of its own:
    /// a snapshot, then every change, in order.
    pub async fn subscribes(&self, machine: &Machine) -> Result<()> {
        self.step(format!("watches the sessions on {}", machine.name()), async {
            let (role, grants) = {
                let c = self.protocol()?;
                (c.role, c.grants.clone())
            };
            if machine.name() != self.0.machine.name() {
                bail!("{self} is on {}, not {}", self.0.machine.name(), machine.name());
            }
            // Across the network, a member's app subscribes on the one
            // connection it has to that machine.
            let c = match self.0.dialed {
                Some(_) => self.protocol()?,
                // The same grant as their other connection: one key.
                None => Arc::new(machine.connect_granted(&self.0.name, role, self.0.key, grants).await?),
            };
            subscribe(&c, None).await?;
            *self.0.events.lock().unwrap() = Some(c);
            Ok(())
        })
        .await
    }

    /// The connection their events come on drops, as a link that goes away
    /// does. What they were told stays with their app.
    pub async fn loses_connection(&self) -> Result<()> {
        self.step("loses the connection their events come on".into(), async {
            self.watching()?.close();
            Ok(())
        })
        .await
    }

    /// Their app connects again and asks for the events after the last one
    /// it had: it gets them, if the daemon still keeps them, or `Missed`
    /// and a fresh snapshot.
    pub async fn reconnects(&self) -> Result<()> {
        self.step("connects again and resumes after the last event they had".into(), async {
            let old = self.watching()?;
            old.close();
            let sub = old.subscription().with_context(|| format!("{self} never subscribed"))?;
            let after = sub.at;
            let c =
                Arc::new(self.0.machine.connect_granted(&self.0.name, old.role, self.0.key, old.grants.clone()).await?);
            c.carry_on_from(sub);
            subscribe(&c, after).await?;
            *self.0.events.lock().unwrap() = Some(c);
            Ok(())
        })
        .await
    }
}

// Expectations.
impl Person {
    /// Their app lists `t`.
    pub fn is_told_of(&self, t: &Terminal) -> Expect<'_> {
        let address = t.address.clone();
        self.told(format!("is told {t} is listed"), move |list| listed(list, &address).is_some())
    }

    /// Their app no longer lists `t`.
    pub fn is_told_gone(&self, t: &Terminal) -> Expect<'_> {
        let address = t.address.clone();
        self.told(format!("is told {t} has gone"), move |list| listed(list, &address).is_none())
    }

    /// Their app shows `title` as `t`'s title.
    pub fn is_told_title(&self, t: &Terminal, title: &str) -> Expect<'_> {
        let (address, title) = (t.address.clone(), title.to_string());
        self.told(format!("is told {t}'s title is {title:?}"), move |list| {
            listed(list, &address).is_some_and(|t| t.title.as_deref() == Some(title.as_str()))
        })
    }

    /// Their app is told `t`'s agent status in the listing:
    /// its state (`None`: it has no record), what it needs, and its turns,
    /// with none of them attached.
    pub fn is_told_agent(
        &self,
        t: &Terminal,
        state: Option<AgentState>,
        needs: Option<AgentNeeds>,
        turn: u64,
    ) -> Expect<'_> {
        let address = t.address.clone();
        let what = match state {
            Some(s) => format!("is told in the listing that {t}'s agent is {s:?} (needs {needs:?}), turn {turn}"),
            None => format!("is told in the listing that {t} has no agent status"),
        };
        self.told(what, move |list| {
            let Some(t) = listed(list, &address) else { return false };
            match (&t.agent, state) {
                (None, None) => true,
                (Some(a), Some(s)) => a.state == s && a.needs == needs && a.turn == turn,
                _ => false,
            }
        })
    }

    /// Their app is told `t`'s agent's own words in the listing: its `title`
    /// and its `msg`, as the daemon keeps them.
    pub fn is_told_agent_says(&self, t: &Terminal, title: Option<&str>, msg: Option<&str>) -> Expect<'_> {
        let address = t.address.clone();
        let (title, msg) = (title.map(str::to_string), msg.map(str::to_string));
        let what = format!("is told {t}'s agent's title is {title:?} and its message {msg:?}");
        self.told(what, move |list| {
            listed(list, &address).and_then(|t| t.agent.as_ref()).is_some_and(|a| a.title == title && a.msg == msg)
        })
    }

    /// Their app is told `t`'s agent's state has held between `from` and
    /// `to` seconds (`since`, by the machine's clock as it
    /// sent the listing).
    pub fn is_told_agent_held(&self, t: &Terminal, from: u64, to: u64) -> Expect<'_> {
        let address = t.address.clone();
        let what = format!("is told {t}'s agent's state has held {from} to {to} s");
        self.told(what, move |list| {
            listed(list, &address).and_then(|t| t.agent.as_ref()).is_some_and(|a| (from..=to).contains(&a.since))
        })
    }

    /// Their app is told who started `t`: by name, and
    /// whether that is their own person (`you`).
    pub fn is_told_started_by(&self, t: &Terminal, name: &str, you: bool) -> Expect<'_> {
        let (address, name) = (t.address.clone(), name.to_string());
        let what = format!("is told {t} was started by {name}{}", if you { " (them)" } else { "" });
        self.told(what, move |list| {
            listed(list, &address).and_then(|t| t.started_by.as_ref()).is_some_and(|p| p.name == name && p.you == you)
        })
    }

    /// Their app is told `helper` is a helper of `parent`:
    /// its listing's parent is `parent`'s id.
    pub fn is_told_helper_of(&self, helper: &Terminal, parent: &Terminal) -> Expect<'_> {
        let (h, p) = (helper.address.clone(), parent.address.clone());
        self.told(format!("is told {helper} is a helper of {parent}"), move |list| {
            match (listed(list, &h), listed(list, &p)) {
                (Some(h), Some(p)) => h.parent == Some(p.id),
                _ => false,
            }
        })
    }

    /// Their app is told `t`'s program runs.
    pub fn is_told_running(&self, t: &Terminal) -> Expect<'_> {
        let address = t.address.clone();
        self.told(format!("is told {t} is running"), move |list| {
            listed(list, &address).is_some_and(|t| t.state == yori_proto::TerminalState::Running)
        })
    }

    /// Their app is told `t`'s program has ended (exited, or lost), and
    /// it is still listed.
    pub fn is_told_ended(&self, t: &Terminal) -> Expect<'_> {
        let address = t.address.clone();
        self.told(format!("is told {t} has ended"), move |list| {
            listed(list, &address).is_some_and(|t| {
                matches!(t.state, yori_proto::TerminalState::Exited { .. } | yori_proto::TerminalState::Lost)
            })
        })
    }

    /// Their app is told `t` is in no tab of its session's structure (a helper
    /// has none until someone opens it).
    pub fn is_told_in_no_tab(&self, t: &Terminal) -> Expect<'_> {
        let (session, address) = (t.session.clone(), t.address.clone());
        self.told(format!("is told {t} is in no tab"), move |list| {
            let (Some(s), Some(t)) = (list.iter().find(|s| s.name == session), listed(list, &address)) else {
                return false;
            };
            !s.structure
                .tabs
                .iter()
                .flat_map(|tab| &tab.parts)
                .any(|p| matches!(p, yori_proto::Part::Pane { terminal, .. } if *terminal == t.id))
        })
    }

    /// Their app was never told of `t`'s session at all: in no snapshot
    /// and no event, across every connection (D18). Checks
    /// at once: put it after a positive check.
    pub fn was_never_told_of(&self, t: &Terminal) -> Result<()> {
        let session = t.session.clone();
        let result = self.watching().and_then(|c| {
            let sub = c.subscription().with_context(|| format!("{self} never subscribed"))?;
            if sub.ever.contains(&session) {
                bail!("{self}'s app was told of {session}, a session they may not see");
            }
            Ok(())
        });
        self.0.steps.record_now(&self.0.name, format!("was never told of {t}"), result)
    }

    /// Their app is told it has seen `t`'s agent up to `turn` (its own person's
    /// seen turn, in the listing).
    pub fn is_told_seen(&self, t: &Terminal, turn: u64) -> Expect<'_> {
        let address = t.address.clone();
        self.told(format!("is told they have seen {t}'s agent up to turn {turn}"), move |list| {
            listed(list, &address).and_then(|t| t.agent.as_ref()).is_some_and(|a| a.seen == turn)
        })
    }

    /// Their app was never told a seen turn of `t`'s agent but 0, in any
    /// snapshot or event: what anyone else saw never reached it. Checks at
    /// once: put it after a positive check.
    pub fn was_never_told_it_seen(&self, t: &Terminal) -> Result<()> {
        let address = t.address.clone();
        let result = self.watching().and_then(|c| {
            let sub = c.subscription().with_context(|| format!("{self} never subscribed"))?;
            let id =
                listed(&sub.sessions, &address).map(|t| t.id).with_context(|| format!("{address} isn't listed"))?;
            let told: Vec<u64> = sub.seen_told.iter().filter(|(t, _)| *t == id).map(|(_, seen)| *seen).collect();
            if told.iter().any(|seen| *seen != 0) {
                bail!("{self}'s app was told seen turns {told:?} of {address}, which they never saw");
            }
            Ok(())
        });
        self.0.steps.record_now(&self.0.name, format!("was never told anyone saw {t}"), result)
    }
}

// Plumbing.
impl Person {
    /// The connection their app watches sessions on.
    fn watching(&self) -> Result<Arc<Client>> {
        self.0.events.lock().unwrap().clone().ok_or_else(|| anyhow!("{self} isn't watching any sessions"))
    }

    fn last_begun(&self) -> Result<Begun> {
        let sub = self.watching()?.subscription().with_context(|| format!("{self} never subscribed"))?;
        sub.begun.last().copied().with_context(|| format!("{self} was never answered"))
    }

    /// Wait until what their app lists satisfies `cond`.
    fn told(&self, what: String, cond: impl Fn(&[SessionInfo]) -> bool + Send + Sync + 'static) -> Expect<'_> {
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.watching()?;
            let ok = |v: &client::View| v.subscription.as_ref().is_some_and(|s| cond(&s.sessions)).then_some(());
            if c.wait_for(within, ok).await.is_some() {
                return Ok(());
            }
            let sessions = c.subscription().map(|s: Subscription| s.sessions).unwrap_or_default();
            Err(anyhow!(
                "expected: {self} {what}\nstill not so after {}; their app lists:\n{}",
                client::secs(within),
                describe(&sessions)
            ))
        })
    }
}

/// Subscribe on `c`, resuming after `after` if given, and wait for the answer.
async fn subscribe(c: &Client, after: Option<Resume>) -> Result<()> {
    match c.request(|id| ClientMsg::Subscribe { id, session: None, after }, CHECK_TIMEOUT).await? {
        Some(Reply::Snapshot(_) | Reply::Resumed) => Ok(()),
        Some(other) => bail!("subscribing was answered {other:?}"),
        None => bail!("subscribing wasn't answered within {}", client::secs(CHECK_TIMEOUT)),
    }
}

/// The terminal at `address` (`session/number`, or `session/name`) in `list`.
fn listed<'a>(list: &'a [SessionInfo], address: &str) -> Option<&'a TerminalInfo> {
    let (session, which) = address.split_once('/')?;
    let s = list.iter().find(|s| s.name == session)?;
    s.terminals.iter().find(|t| t.number.to_string() == which || t.name.as_deref() == Some(which))
}

/// A listing, for failure messages.
fn describe(list: &[SessionInfo]) -> String {
    if list.is_empty() {
        return "  no sessions\n".into();
    }
    let mut out = String::new();
    for s in list {
        let members: Vec<&str> = s.members.iter().map(|m| m.name.as_str()).collect();
        out.push_str(&format!("  {} (members: {})\n", s.name, members.join(", ")));
        for t in &s.terminals {
            out.push_str(&format!(
                "    {}: {:?}, title {:?}, {}x{}\n",
                t.address(&s.name),
                t.state,
                t.title,
                t.cols,
                t.rows
            ));
        }
    }
    out
}
