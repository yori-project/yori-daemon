//! Checks of what a watch that dropped and connected again was sent: the
//! events it missed or a fresh snapshot, a new epoch, every event once and in
//! order, and agreement with a fresh snapshot.

use super::describe;
use crate::client::{self, Begun};
use crate::person::Person;
use crate::wait::Expect;
use anyhow::{Context as _, Result, bail};
use yori_proto::{Resume, SessionInfo};

impl Person {
    /// What their app lists is what a fresh snapshot says, at the same seq:
    /// every change since it subscribed reached it, once each, in order.
    pub fn agrees_with_a_fresh_snapshot(&self) -> Expect<'_> {
        let what = "lists exactly what a fresh snapshot of the machine says".to_string();
        crate::wait::Expect::new(self.0.steps.clone(), &self.0.name, what, move |within| async move {
            let c = self.watching()?;
            let deadline = tokio::time::Instant::now() + within;
            loop {
                let (epoch, seq, fresh) = self.0.machine.snapshot().await?;
                let left = deadline.saturating_duration_since(tokio::time::Instant::now());
                // Wait until their app has got as far as the fresh one.
                let reached = c
                    .wait_for(left, |v| {
                        let sub = v.subscription.as_ref()?;
                        sub.at.filter(|at| at.epoch == epoch && at.seq >= seq).map(|at| (at, sub.sessions.clone()))
                    })
                    .await;
                match reached {
                    Some((at, theirs)) if at.seq == seq => {
                        // In the order each was told, which for a session
                        // listed again can differ: compared by id.
                        let by_id = |mut l: Vec<SessionInfo>| {
                            l.sort_by_key(|s| s.id);
                            l
                        };
                        let (theirs, fresh) = (by_id(theirs), by_id(fresh));
                        if theirs == fresh {
                            return Ok(());
                        }
                        bail!(
                            "{self}'s app lists, at seq {seq}:\n{}\nand a fresh snapshot at that seq says:\n{}",
                            describe(&theirs),
                            describe(&fresh)
                        );
                    }
                    // Something changed meanwhile: look again.
                    Some(_) => {}
                    None => {
                        let at = c.subscription().and_then(|s| s.at);
                        bail!(
                            "{self}'s app didn't get to epoch {epoch:x} seq {seq} within {}: it is at {at:?}",
                            client::secs(within)
                        )
                    }
                }
            }
        })
    }

    /// The last time their app subscribed, it resumed: the daemon still had
    /// every event after the one it had. Checks at once.
    pub fn was_resumed(&self) -> Result<()> {
        let result = self.last_begun().and_then(|b| match b {
            Begun::Resumed { .. } => Ok(()),
            other => bail!("{self}'s app wasn't resumed: {other:?}"),
        });
        self.0.steps.record_now(&self.0.name, "was sent the events they missed".into(), result)
    }

    /// The last time their app subscribed, it was told it had missed
    /// events, and sent a fresh snapshot of the same epoch, at a later seq:
    /// the daemon no longer had what it missed (a planned restart keeps the
    /// epoch and carries the seq on). Checks at once.
    pub fn missed_events_in_the_same_epoch(&self) -> Result<()> {
        let result = self.last_begun().and_then(|b| match b {
            Begun::Snapshot { missed: true, epoch, seq, before: Some(Resume { epoch: was, seq: had }) }
                if epoch == was && seq > had =>
            {
                Ok(())
            }
            other => bail!("{self}'s app wasn't told it missed events, in the same epoch at a later seq: {other:?}"),
        });
        self.0.steps.record_now(&self.0.name, "is told they missed events, with a fresh snapshot".into(), result)
    }

    /// The last time their app subscribed, it was sent a snapshot of a new
    /// epoch (the daemon had crashed), which replaced what it had. Checks
    /// at once.
    pub fn sees_a_new_epoch(&self) -> Result<()> {
        let result = self.last_begun().and_then(|b| match b {
            Begun::Snapshot { epoch, before: Some(Resume { epoch: was, .. }), .. } if epoch != was => Ok(()),
            other => bail!("{self}'s app wasn't sent a snapshot of a new epoch: {other:?}"),
        });
        self.0.steps.record_now(&self.0.name, "is sent a snapshot of a new epoch".into(), result)
    }

    /// Every event their app was sent came once, in order, none missing,
    /// across every connection. Checks at once.
    pub fn was_told_every_event_in_order(&self) -> Result<()> {
        let result = self.watching().and_then(|c| {
            let sub = c.subscription().with_context(|| format!("{self} never subscribed"))?;
            match (sub.problems.as_slice(), sub.events) {
                ([], 0) => bail!("{self}'s app was sent no events, so their order proves nothing"),
                ([], _) => Ok(()),
                (problems, _) => bail!("{self}'s app was sent events out of order: {}", problems.join("; ")),
            }
        });
        self.0.steps.record_now(&self.0.name, "was told every event once, in order".into(), result)
    }
}
