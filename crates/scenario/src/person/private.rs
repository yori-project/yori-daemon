//! A session's Owner taking a terminal of a shared session into a private
//! session of their own: the request, what the
//! other members' channels and subscriptions are told (nothing but the
//! terminal leaving), and the session history
//! keeping nothing of it. Protocol people only: the app's half is in
//! `at_app/private_panes.rs`.

use super::{Person, Terminal};
use crate::client::{self, Reply};
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Result, anyhow, bail};
use yori_proto::{ClientMsg, Happened, ServerMsg};

// Steps.
impl Person {
    /// They take `t` out of its shared session into a new session of
    /// their own (`MovePrivate`): the terminal there, which the story calls
    /// by its new session's name (`api-2`). Their own channel on it carries
    /// on, under that address. Fails if refused.
    pub async fn moves_to_a_private_session(&self, t: &Terminal) -> Result<Terminal> {
        self.step(format!("moves {t} to a private session"), async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            let ask = |id| ClientMsg::MovePrivate { id, terminal: t.address.clone() };
            match c.request(ask, CHECK_TIMEOUT).await? {
                Some(Reply::Answer(answer)) => match *answer {
                    ServerMsg::MovedPrivate { terminal: address, .. } => {
                        let session = address.split('/').next().unwrap_or_default().to_string();
                        c.readdress(&t.address, &address);
                        Ok(Terminal { machine: t.machine.clone(), session: session.clone(), name: session, address })
                    }
                    other => bail!("{self}'s move of {t} was answered {other:?}"),
                },
                Some(Reply::Error(e)) => bail!("{self} couldn't move {t} to a private session: {e}"),
                Some(other) => bail!("{self}'s move of {t} was answered {other:?}"),
                None => bail!("{self}'s move of {t} wasn't answered within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// They ask to take `t` into a private session without expecting it
    /// to work; follow with `is_refused`.
    pub async fn tries_to_move_to_a_private_session(&self, t: &Terminal) -> Result<()> {
        self.step(format!("tries to move {t} to a private session"), async {
            let c = self.client_for(t)?;
            self.0.machine.grant(&c, &t.session)?;
            self.begin_step();
            c.send_request(|id| ClientMsg::MovePrivate { id, terminal: t.address.clone() })?;
            Ok(())
        })
        .await
    }
}

// Expectations.
impl Person {
    /// Their pane on `t` closed, and nothing on its channel said why or
    /// who moved it (silent): the daemon
    /// closed the channel, no `TakenPrivate` and no words before it.
    pub fn sees_the_pane_close_untold(&self, t: &Terminal) -> Expect<'_> {
        let address = t.address.clone();
        self.expect(format!("sees the pane of {t} close, told nothing of why"), t.clone(), move |v, tv| {
            v.channel_of(&address).is_none() && tv.is_none_or(|tv| tv.taken_private.is_none())
        })
    }

    /// Their app's subscription no longer lists `t`, as a terminal removed:
    /// it was never told that anyone took it into a private session.
    pub fn sees_it_removed_untold(&self, t: &Terminal) -> Expect<'_> {
        let address = t.address.clone();
        let what = format!("sees {t} leave its session, told nothing of who moved it");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.watching_for_private()?;
            let gone = |v: &client::View| {
                let sub = v.subscription.as_ref()?;
                (!client::listed(&sub.sessions, &address)).then_some(())
            };
            if c.wait_for(within, gone).await.is_none() {
                bail!("expected: {self} {what}\nstill listed after {}", client::secs(within));
            }
            let told = c.with(|v| v.subscription.as_ref().map(|s| s.taken_private.clone()).unwrap_or_default());
            if !told.is_empty() {
                bail!("expected: {self} {what}\nbut they were told {told:?}");
            }
            Ok(())
        })
    }

    /// Their app's subscription (an Owner's, who may see it there) was
    /// told `by` took `t` into a private session and where, and no longer
    /// lists it in the session it left.
    pub fn is_told_moved_to_a_private_session_by(&self, t: &Terminal, by: &Person) -> Expect<'_> {
        let (by, address) = (by.name().to_string(), t.address.clone());
        let what = format!("is told {by} moved {t} to a private session");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.watching_for_private()?;
            let told = |v: &client::View| {
                let sub = v.subscription.as_ref()?;
                let gone = client::listed(&sub.sessions, &address);
                let taken = sub.taken_private.iter().any(|(a, p, to)| *a == address && p.name == by && to.is_some());
                (taken && !gone).then_some(())
            };
            if c.wait_for(within, told).await.is_some() {
                return Ok(());
            }
            let taken = c.with(|v| v.subscription.as_ref().map(|s| format!("{:?}", s.taken_private)));
            Err(anyhow!(
                "expected: {self} {what}\nstill not so after {}; they were told {taken:?}",
                client::secs(within)
            ))
        })
    }

    /// `session`'s history on its machine, read as an Owner of the machine
    /// reads it (`SessionHistory`), records nothing of a private move:
    /// neither the move nor control ending with it.
    pub fn reads_nothing_of_a_private_move_in_the_history_of(&self, t: &Terminal) -> Expect<'_> {
        let session = t.session.clone();
        let what = format!("reads nothing of a private move in {session}'s history");
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |_| async move {
            let c = self.protocol()?;
            let read = |id| ClientMsg::SessionHistory { id, session: session.clone(), before: None, limit: 200 };
            let entries = match c.request(read, CHECK_TIMEOUT).await? {
                Some(Reply::Answer(answer)) => match *answer {
                    ServerMsg::SessionHistory { entries, .. } => entries,
                    other => bail!("{self}'s read of {session}'s history was answered {other:?}"),
                },
                Some(other) => bail!("{self}'s read of {session}'s history was answered {other:?}"),
                None => bail!("{self}'s read of {session}'s history wasn't answered"),
            };
            let of_a_move = |what: &Happened| match what {
                Happened::TakenPrivate { .. } => true,
                Happened::Control { moved, .. } => matches!(moved.how, yori_proto::ControlHow::TakenPrivate { .. }),
                _ => false,
            };
            if let Some(e) = entries.iter().find(|e| of_a_move(&e.what)) {
                bail!("expected: {self} {what}\nits history says: {:?}", e.what);
            }
            Ok(())
        })
    }

    /// The connection their app watches sessions on.
    fn watching_for_private(&self) -> Result<std::sync::Arc<crate::client::Client>> {
        self.0.events.lock().unwrap().clone().ok_or_else(|| anyhow!("{self} isn't watching any sessions"))
    }
}
