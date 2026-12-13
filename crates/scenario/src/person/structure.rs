//! A person's app arranging a session's tabs and splits, and pinning a
//! machine's folders: each edit is a request the daemon
//! orders (`Arrange`, `EditPins`), and what they see is what their
//! subscription says, a snapshot and every event after it, as an app
//! keeps it.
//!
//! By the protocol for protocol people (an app person pins and drags
//! pins in the app): their app's first edit
//! (or first look at a layout) subscribes their connection, which then
//! follows every event, so another device's change reaches them as an
//! event, not as a fresh snapshot.
//!
//! A layout is written as the story reads it: each tab in brackets, a split
//! of two parts side by side as `a | b` and one above the other as
//! `a / b`, nested in parentheses, each pane by its terminal's address:
//! `[api/1 | (api/2 / api/3)] [api/4]`. Pins are paths under the
//! machine's home, a group as its name and its pins in brackets:
//! `src/api, Group [src/web, src/docs]`.

mod pins;

use super::{Person, Terminal};
use crate::client::{self, Client, Reply};
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Context as _, Result, anyhow, bail};
use std::sync::Arc;
use yori_proto::structure::{Node, fresh_id, tree};
use yori_proto::{Arrange, Axis, ClientMsg, SessionInfo};

/// A pane as one person saw it: what they may try to edit later, after
/// someone else has changed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pane {
    id: u64,
}

// Steps.
impl Person {
    /// Their app opens `t`'s session for the first time: it has no tabs
    /// yet (it was started at the command line), so it gets one, with its
    /// terminals side by side.
    pub async fn opens(&self, t: &Terminal) -> Result<()> {
        self.step(format!("opens {} in their app, which gives it its first tab", t.session), async {
            let c = self.watching_on(t).await?;
            self.terminal_id(&c, t).await?;
            let s = self.session_of(&c, t)?;
            let mut parts = Vec::new();
            let ids: Vec<u64> = s.terminals.iter().map(|t| t.id).collect();
            for (i, id) in ids.iter().enumerate() {
                if i + 1 < ids.len() {
                    parts.push(yori_proto::Part::Split { id: fresh_id(), axis: Axis::Right, ratio: 5000 });
                }
                parts.push(yori_proto::Part::Pane { id: fresh_id(), terminal: *id });
            }
            let tabs = vec![yori_proto::Tab { id: fresh_id(), parts }];
            self.arrange(&c, t, Arrange::Begin { tabs }).await
        })
        .await
    }

    /// A new tab at the end of `t`'s session's tabs, showing `t`.
    pub async fn opens_a_tab(&self, t: &Terminal) -> Result<()> {
        self.step(format!("opens {t} in a new tab"), async {
            let c = self.watching_on(t).await?;
            let terminal = self.terminal_id(&c, t).await?;
            let edit = Arrange::AddTab { tab: fresh_id(), pane: fresh_id(), terminal, before: None };
            self.arrange(&c, t, edit).await
        })
        .await
    }

    /// Split the pane showing `t`, the new pane beside it (right of it),
    /// showing `new` (⌘D).
    pub async fn splits_beside(&self, t: &Terminal, new: &Terminal) -> Result<()> {
        self.splits_toward(t, Axis::Right, new).await
    }

    /// Split the pane showing `t`, the new pane below it, showing `new`.
    pub async fn splits_below(&self, t: &Terminal, new: &Terminal) -> Result<()> {
        self.splits_toward(t, Axis::Down, new).await
    }

    async fn splits_toward(&self, t: &Terminal, axis: Axis, new: &Terminal) -> Result<()> {
        let way = if axis == Axis::Right { "beside" } else { "below" };
        self.step(format!("splits the pane of {t}, showing {new} {way} it"), async {
            let c = self.watching_on(t).await?;
            let pane = self.pane_showing(&c, t)?;
            let terminal = self.terminal_id(&c, new).await?;
            let edit = Arrange::Split { pane, axis, split: fresh_id(), new: fresh_id(), terminal };
            self.arrange(&c, t, edit).await
        })
        .await
    }

    /// Try to split `pane` (as they saw it earlier), showing `new` below it:
    /// follow with `is_refused` when someone has changed it since.
    pub async fn tries_to_split(&self, pane: &Pane, new: &Terminal) -> Result<()> {
        self.step(format!("tries to split the pane they saw, showing {new} below it"), async {
            let c = self.watching_on(new).await?;
            let terminal = self.terminal_id(&c, new).await?;
            let edit = Arrange::Split { pane: pane.id, axis: Axis::Down, split: fresh_id(), new: fresh_id(), terminal };
            self.begin_step();
            let session = new.session.clone();
            c.send(0, ClientMsg::Arrange { id: c.next_id(), session, edit })?;
            Ok(())
        })
        .await
    }

    /// Try to close the pane showing `t`, without expecting it to work:
    /// follow with `is_refused` (a Viewer's edit).
    pub async fn tries_to_close_the_pane_of(&self, t: &Terminal) -> Result<()> {
        self.step(format!("tries to close the pane of {t}"), async {
            let c = self.watching_on(t).await?;
            let pane = self.pane_showing(&c, t)?;
            self.begin_step();
            let edit = Arrange::ClosePane { pane };
            c.send(0, ClientMsg::Arrange { id: c.next_id(), session: t.session.clone(), edit })?;
            Ok(())
        })
        .await
    }

    /// Close the pane showing `t` (its terminal keeps running).
    pub async fn closes_the_pane_of(&self, t: &Terminal) -> Result<()> {
        self.step(format!("closes the pane of {t}"), async {
            let c = self.watching_on(t).await?;
            let pane = self.pane_showing(&c, t)?;
            self.arrange(&c, t, Arrange::ClosePane { pane }).await
        })
        .await
    }

    /// Send `edit`; once it is answered, wait until their app shows it (the
    /// answer and the event travel apart, as an app's do), so the next step
    /// sees what this one did.
    async fn arrange(&self, c: &Client, t: &Terminal, edit: Arrange) -> Result<()> {
        self.begin_step();
        let session = t.session.clone();
        let done = edit.clone();
        match c.request(|id| ClientMsg::Arrange { id, session, edit }, CHECK_TIMEOUT).await? {
            Some(Reply::Done) => {
                let shown = c
                    .wait_for(CHECK_TIMEOUT, |v| {
                        let s = v.subscription.as_ref()?.sessions.iter().find(|s| s.name == t.session)?;
                        shows(s, &done).then_some(())
                    })
                    .await;
                shown.with_context(|| format!("{self}'s edit to {}'s layout was done but never shown", t.session))
            }
            Some(Reply::Error(e)) => bail!("{self}'s edit to {}'s layout was refused: {e}", t.session),
            Some(other) => bail!("{self} was answered {other:?} to an edit of {}'s layout", t.session),
            None => bail!(
                "{self} got no answer to an edit of {}'s layout within {}",
                t.session,
                client::secs(CHECK_TIMEOUT)
            ),
        }
    }
}

// Expectations.
impl Person {
    /// Their app shows `t`'s session laid out as `layout` (see the module's
    /// docs), as its events have told it.
    pub fn sees_layout(&self, t: &Terminal, layout: &str) -> Expect<'_> {
        let (t, want) = (t.clone(), layout.to_string());
        let what = format!("sees {} laid out as {want}", t.session);
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.watching_on(&t).await?;
            let shown = c
                .wait_for(within, |v| {
                    let sub = v.subscription.as_ref()?;
                    let s = sub.sessions.iter().find(|s| s.name == t.session)?;
                    (layout_of(s) == want).then_some(())
                })
                .await;
            if shown.is_some() {
                return Ok(());
            }
            let now = c.listing().iter().find(|s| s.name == t.session).map(layout_of);
            bail!(
                "expected: {self} {what}\nstill not so after {}; they see {}",
                client::secs(within),
                now.unwrap_or_else(|| format!("no session {}", t.session))
            )
        })
    }

    /// Their app shows `t` in a pane of its session: returns that pane, as
    /// they see it now.
    pub fn sees_pane_of(&self, t: &Terminal) -> Expect<'_, Pane> {
        let t = t.clone();
        let what = format!("sees {t} in a pane");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.watching_on(&t).await?;
            let found = c
                .wait_for(within, |v| {
                    let sub = v.subscription.as_ref()?;
                    let s = sub.sessions.iter().find(|s| s.name == t.session)?;
                    pane_of(s, &t.address)
                })
                .await;
            found
                .map(|id| Pane { id })
                .ok_or_else(|| anyhow!("expected: {self} {what}\nstill not so after {}", client::secs(within)))
        })
    }

    /// Their app shows `t` in no pane (it was closed, or never placed).
    pub fn sees_no_pane_of(&self, t: &Terminal) -> Expect<'_> {
        let t = t.clone();
        let what = format!("sees {t} in no pane");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.watching_on(&t).await?;
            let gone = c
                .wait_for(within, |v| {
                    let sub = v.subscription.as_ref()?;
                    let s = sub.sessions.iter().find(|s| s.name == t.session)?;
                    pane_of(s, &t.address).is_none().then_some(())
                })
                .await;
            gone.ok_or_else(|| anyhow!("expected: {self} {what}\nstill not so after {}", client::secs(within)))
        })
    }

    /// Their app shows exactly the same tabs and splits of `t`'s session as
    /// `other`'s, pane for pane (the same ids).
    pub fn sees_the_same_layout_as(&self, other: &Person, t: &Terminal) -> Expect<'_> {
        let (t, other) = (t.clone(), other.clone());
        let what = format!("sees {}'s layout exactly as {other} does", t.session);
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let (mine, theirs) = (self.watching_on(&t).await?, other.watching_on(&t).await?);
            let deadline = tokio::time::Instant::now() + within;
            loop {
                let structure = |c: &Client| {
                    c.listing().into_iter().find(|s| s.name == t.session).map(|s| (layout_of(&s), s.structure))
                };
                let (a, b) = (structure(&mine), structure(&theirs));
                if a.is_some() && a == b {
                    return Ok(());
                }
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() {
                    let show = |s: Option<(String, yori_proto::Structure)>| s.map_or("nothing".into(), |s| s.0);
                    bail!("expected: {self} {what}\n{self} sees {}, and {other} sees {}", show(a), show(b));
                }
                // Something more from either: look again.
                let seen = mine.with(|v| v.subscription.as_ref().map_or(0, |s| s.events));
                mine.wait_for(left.min(std::time::Duration::from_millis(200)), |v| {
                    (v.subscription.as_ref().map_or(0, |s| s.events) != seen).then_some(())
                })
                .await;
            }
        })
    }
}

// Their app's connection, subscribed.
impl Person {
    /// Their connection to `t`'s machine, subscribed (once: from then on it
    /// follows every event, as an app does).
    pub(super) async fn watching_on(&self, t: &Terminal) -> Result<Arc<Client>> {
        let c = self.client_for(t)?;
        self.0.machine.grant(&c, &t.session)?;
        self.subscribed(c).await
    }

    async fn subscribed(&self, c: Arc<Client>) -> Result<Arc<Client>> {
        if c.with(|v| v.subscription.is_some()) {
            return Ok(c);
        }
        let subscribe = |id| ClientMsg::Subscribe { id, session: None, after: None };
        match c.request(subscribe, CHECK_TIMEOUT).await? {
            Some(Reply::Snapshot(_)) => Ok(c),
            Some(Reply::Error(e)) => bail!("{self} couldn't subscribe: {e}"),
            other => bail!("{self} was answered {other:?} to subscribing"),
        }
    }

    fn session_of(&self, c: &Client, t: &Terminal) -> Result<SessionInfo> {
        c.listing()
            .into_iter()
            .find(|s| s.name == t.session)
            .with_context(|| format!("{self} doesn't see {}", t.session))
    }

    /// `t`'s id, once their app lists it (a terminal just started is
    /// listed by an event that may come after the answer to its start).
    async fn terminal_id(&self, c: &Client, t: &Terminal) -> Result<u64> {
        let found = c
            .wait_for(CHECK_TIMEOUT, |v| {
                let s = v.subscription.as_ref()?.sessions.iter().find(|s| s.name == t.session)?;
                s.terminals
                    .iter()
                    .find(|i| i.address(&s.name) == t.address || i.address(&s.name) == t.name)
                    .map(|i| i.id)
            })
            .await;
        found.with_context(|| format!("{self} doesn't see {t} listed"))
    }

    fn pane_showing(&self, c: &Client, t: &Terminal) -> Result<u64> {
        let s = self.session_of(c, t)?;
        pane_of(&s, &t.address).with_context(|| format!("{self} doesn't see {t} in a pane: {}", layout_of(&s)))
    }
}

/// Whether `s` shows `edit` done, for the edits the steps make.
fn shows(s: &SessionInfo, edit: &Arrange) -> bool {
    let ids = || {
        s.structure.tabs.iter().flat_map(|t| {
            std::iter::once(t.id).chain(t.parts.iter().map(|p| match *p {
                yori_proto::Part::Pane { id, .. } | yori_proto::Part::Split { id, .. } => id,
            }))
        })
    };
    match edit {
        Arrange::Begin { .. } => !s.structure.tabs.is_empty(),
        Arrange::AddTab { tab, .. } => ids().any(|i| i == *tab),
        Arrange::Split { new, .. } => ids().any(|i| i == *new),
        Arrange::CloseTab { tab: gone } | Arrange::ClosePane { pane: gone } => !ids().any(|i| i == *gone),
        _ => true,
    }
}

/// The pane showing the terminal at `address` in `s`, if one does.
fn pane_of(s: &SessionInfo, address: &str) -> Option<u64> {
    let id = s.terminals.iter().find(|t| t.address(&s.name) == address)?.id;
    s.structure.tabs.iter().flat_map(|t| &t.parts).find_map(|p| match *p {
        yori_proto::Part::Pane { id: pane, terminal } if terminal == id => Some(pane),
        _ => None,
    })
}

/// `s`'s tabs as the story writes them: `[api/1 | (api/2 / api/3)] [api/4]`.
pub(crate) fn layout_of(s: &SessionInfo) -> String {
    fn show(s: &SessionInfo, node: &Node, top: bool) -> String {
        match node {
            Node::Pane { terminal, .. } => match s.terminals.iter().find(|t| t.id == *terminal) {
                Some(t) => t.address(&s.name),
                None => yori_proto::id_address(*terminal),
            },
            Node::Split { axis, first, second, .. } => {
                let sep = if *axis == Axis::Right { "|" } else { "/" };
                let inner = format!("{} {sep} {}", show(s, first, false), show(s, second, false));
                if top { inner } else { format!("({inner})") }
            }
        }
    }
    if s.structure.tabs.is_empty() {
        return "no tabs".into();
    }
    let tabs: Vec<String> = s
        .structure
        .tabs
        .iter()
        .map(|t| match tree(&t.parts) {
            Ok(root) => format!("[{}]", show(s, &root, true)),
            Err(e) => format!("[unreadable: {e}]"),
        })
        .collect();
    tabs.join(" ")
}

#[cfg(test)]
mod tests;
