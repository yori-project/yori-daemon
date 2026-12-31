//! The machines this home dials, as its daemon keeps them: asked for,
//! changed, and kept current for every list of them ([`keep_machines`]).

use super::{Core, role};
use crate::{Error, Fingerprint, SessionId};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::watch;
use yori_proto::{self as proto, ClientMsg, ServerMsg};

impl Core {
    /// The machines this home dials, as its daemon keeps them.
    pub async fn machines(&self) -> Result<Vec<crate::Machine>, Error> {
        if let Some(home) = self.home_way() {
            return Ok(home.machines());
        }
        match self.ask(|id| ClientMsg::Machines { id }).await? {
            ServerMsg::Machines { machines, .. } => Ok(machines.iter().map(machine).collect()),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// The machines this home dials, as the daemon's own types.
    pub async fn machines_as_kept(&self) -> Result<Vec<proto::MachineInfo>, Error> {
        if let Some(home) = self.home_way() {
            return Ok(home.machines_info());
        }
        match self.ask(|id| ClientMsg::Machines { id }).await? {
            ServerMsg::Machines { machines, .. } => Ok(machines),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// Dial the machine with `key` as `name` at `addresses` from now on,
    /// as an owner of it (`MachineAdd`, `yori machines add`).
    pub async fn add_machine(&self, key: [u8; 32], name: &str, addresses: &[String]) -> Result<crate::Machine, Error> {
        if let Some(home) = self.home_way() {
            return home.add_machine(key, name, addresses).await;
        }
        let (name, addresses) = (name.to_string(), addresses.to_vec());
        let ask =
            move |id| ClientMsg::MachineAdd { id, key, name, addresses, gives: proto::Gives::Owner, let_in_by: None };
        match self.ask(ask).await? {
            ServerMsg::MachineAdded { machine: m, .. } => Ok(machine(&m)),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// Give machine `who` the SSH address `ssh`, or take it away (`MachineSsh`).
    pub async fn set_ssh(&self, who: &str, ssh: Option<crate::SshAddress>) -> Result<(), Error> {
        if let Some(home) = self.home_way() {
            return home.set_ssh(who, ssh).await;
        }
        let ssh = ssh.map(|s| proto::SshAddress { address: s.address, port: s.port });
        self.ask(|id| ClientMsg::MachineSsh { id, who: who.into(), ssh }).await.map(|_| ())
    }

    /// Call machine `who` `name` here (`MachineName`).
    pub async fn name_machine(&self, who: &str, name: &str) -> Result<(), Error> {
        if let Some(home) = self.home_way() {
            return home.name_machine(who, name).await;
        }
        self.ask(|id| ClientMsg::MachineName { id, who: who.into(), name: name.into() }).await.map(|_| ())
    }

    /// Dial machine `who` no more (`MachineRemove`).
    pub async fn forget(&self, who: &str) -> Result<(), Error> {
        if let Some(home) = self.home_way() {
            return home.forget(who).await;
        }
        self.ask(|id| ClientMsg::MachineRemove { id, who: who.into() }).await.map(|_| ())
    }

    /// The machines this home dials, kept current from now on: `true` the
    /// first time, when the caller starts [`keep_machines`] on the
    /// client's runtime.
    pub fn subscribe_machines(&self) -> (watch::Receiver<Option<Vec<crate::Machine>>>, bool) {
        let first = !self.reading.swap(true, Ordering::AcqRel);
        (self.machines.subscribe(), first)
    }

    /// What [`keep_machines`] waits on.
    pub fn reread(&self) -> Arc<tokio::sync::Notify> {
        self.reread.clone()
    }
}

/// Keep `core`'s machines current: read them now, then
/// again each time its daemon says they changed, or sends a fresh
/// snapshot, which says nothing of them. Several wakes while one read is
/// under way make one more read, so the last list kept is never older than
/// the last change heard. A read refused (a daemon that doesn't let this
/// client see them), or answered with something else, keeps the last list
/// until the next wake; one with no
/// connection to go on (an event replayed on a connection not yet the
/// client's, or one that ended meanwhile) is made again on the next
/// connection. Ends with the client.
pub(crate) async fn keep_machines(core: std::sync::Weak<Core>, reread: Arc<tokio::sync::Notify>) {
    reread.notify_one();
    loop {
        reread.notified().await;
        loop {
            let Some(c) = core.upgrade() else { return };
            match c.machines().await {
                Ok(mut list) => {
                    c.machines.send_if_modified(|now| {
                        if let Some(old) = now.as_ref() {
                            steady_seen(old, &mut list);
                        }
                        let changed = now.as_ref() != Some(&list);
                        if changed {
                            *now = Some(list);
                        }
                        changed
                    });
                    break;
                }
                Err(Error::Refused(_) | Error::NotAnswered(_)) => break,
                Err(_) => {
                    let old = c.link.borrow().clone();
                    match old {
                        // It is there, and failed otherwise: again shortly.
                        Some(l) if !l.is_gone() => tokio::time::sleep(Duration::from_millis(100)).await,
                        // The next connection; none once the client is gone.
                        old => {
                            if c.next_link(old.as_ref()).await.is_none() {
                                return;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Keep each machine's [`crate::Machine::last_seen`] in `new` as it was
/// in `old` where the two are within 2 s: the daemon says how long ago in
/// whole seconds, counted here from when each list came, so a list read
/// again that says the same differs by a fraction of a second, which is
/// no change.
fn steady_seen(old: &[crate::Machine], new: &mut [crate::Machine]) {
    for m in new.iter_mut() {
        let was = old.iter().find(|o| o.fingerprint == m.fingerprint).and_then(|o| o.last_seen);
        if let (Some(was), Some(now)) = (was, m.last_seen) {
            let apart = now.duration_since(was).unwrap_or_else(|e| e.duration());
            if apart < Duration::from_secs(2) {
                m.last_seen = Some(was);
            }
        }
    }
}

#[cfg(test)]
#[test]
fn a_machines_last_reach_read_again_a_moment_later_is_no_change() {
    let at = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
    let one = |last_seen| crate::Machine {
        name: "build".into(),
        fingerprint: Fingerprint([3; 8]),
        addresses: Vec::new(),
        gives: crate::Gives::Owner,
        ssh: None,
        last_seen,
        let_in: vec![],
        relay: None,
        is_sandbox: false,
    };
    let old = vec![one(Some(at))];
    let mut again = vec![one(Some(at + Duration::from_millis(1_400)))];
    steady_seen(&old, &mut again);
    assert_eq!(again, old, "the same, read a moment later");
    let mut earlier = vec![one(Some(at - Duration::from_millis(900)))];
    steady_seen(&old, &mut earlier);
    assert_eq!(earlier, old);
    // Written again since (30 s on, or more): a change.
    let mut later = vec![one(Some(at + Duration::from_secs(30)))];
    steady_seen(&old, &mut later);
    assert_eq!(later[0].last_seen, Some(at + Duration::from_secs(30)));
    let mut none = vec![one(None)];
    steady_seen(&old, &mut none);
    assert_eq!(none[0].last_seen, None, "forgotten stays forgotten");
}

/// A machine as the app's types.
pub(crate) fn machine(m: &proto::MachineInfo) -> crate::Machine {
    let gives = match &m.gives {
        proto::Gives::Owner => crate::Gives::Owner,
        proto::Gives::Sessions(given) => crate::Gives::Sessions(
            given
                .iter()
                .map(|g| crate::GivenSession {
                    session: SessionId::new(proto::id_address(g.session)),
                    name: g.name.clone(),
                    role: role(g.role),
                })
                .collect(),
        ),
    };
    crate::Machine {
        name: m.name.clone(),
        fingerprint: Fingerprint(m.fingerprint.0),
        addresses: m.addresses.clone(),
        gives,
        ssh: m.ssh.as_ref().map(|s| crate::SshAddress { address: s.address.clone(), port: s.port }),
        // Its age by the daemon's clock, counted from now by this one's.
        last_seen: m.seen_ago.and_then(|ago| std::time::SystemTime::now().checked_sub(Duration::from_secs(ago))),
        let_in: m.let_in.clone(),
        relay: m.relay.as_ref().map(|told| {
            told.as_ref().map_err(|why| *why).map(|r| crate::MachineRelay {
                // As it is written, should it not read as a relay.
                shown: yori_net::relay::RelayAddress::parse(&r.relay).map_or_else(|_| r.relay.clone(), |at| at.shown()),
                on: r.on,
                relay_only: r.relay_only,
            })
        }),
        is_sandbox: m.is_sandbox,
    }
}
