//! Members after they joined: an owner removes one or changes their role, the
//! members a machine trusts, and a removed member refused when they connect
//! again.

use crate::across;
use crate::client::{self, Client, Reply};
use crate::machine::Machine;
use crate::person::{Person, Terminal, an};
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Context as _, Result, bail};
use yori_proto::{ClientMsg, Role, ServerMsg, TrustedMember};

impl Person {
    /// Stop trusting `who` here (`Untrust` by their name, as `yori trust rm
    /// <who> --yes` sends it): they are cut off at once. Fails if refused.
    pub async fn removes_member(&self, who: &Person) -> Result<()> {
        self.step(format!("removes {who} from {} (`yori trust rm {who}`)", self.0.machine.name()), async {
            let c = self.protocol()?;
            self.begin_step();
            let ask = |id| ClientMsg::Untrust { id, who: who.0.name.clone(), session: None, check: false };
            match c.request(ask, CHECK_TIMEOUT).await? {
                Some(Reply::Answer(a)) if matches!(*a, ServerMsg::Untrusted { .. }) => Ok(()),
                Some(Reply::Error(e)) => bail!("{self} couldn't remove {who}: {e}"),
                Some(other) => bail!("{self} was answered {other:?} on removing {who}"),
                None => bail!("{self} got no answer to removing {who} within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// Give `who` (a member, by name) `role` in `t`'s session here
    /// (`MemberRole`, as `yori trust role <who> --session <s> <role>`
    /// sends it). Fails if refused.
    pub async fn changes_the_role_of(&self, who: &str, t: &Terminal, role: Role) -> Result<()> {
        let what = format!("makes {who} {} in {} (`yori trust role`)", an(role), t.session);
        self.step(what, async {
            let c = self.protocol()?;
            self.begin_step();
            let ask = |id| ClientMsg::MemberRole { id, who: who.to_string(), session: t.session.clone(), role };
            match c.request(ask, CHECK_TIMEOUT).await? {
                Some(Reply::Done) => Ok(()),
                Some(Reply::Error(e)) => bail!("{self} couldn't change {who}'s role: {e}"),
                Some(other) => bail!("{self} was answered {other:?} on changing {who}'s role"),
                None => bail!("{self} got no answer to changing {who}'s role within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// The machine they own trusts exactly these members, by name (`yori
    /// trust ls`): nothing else was recorded.
    pub fn sees_members_trusted(&self, names: &[&str]) -> Expect<'_> {
        let what = format!("sees exactly these members trusted: {names:?}");
        let want: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.protocol()?;
            let trusted = || async {
                let members = match trusted_members(&c).await {
                    Ok(members) => members,
                    Err(e) => return Ok(Err(e)),
                };
                let mut names: Vec<String> = members.iter().map(|m| m.name.clone()).collect();
                names.sort();
                let mut wanted = want.clone();
                wanted.sort();
                if names == wanted {
                    return Ok(Ok(()));
                }
                Err(names)
            };
            match crate::wait::poll(within, trusted).await {
                Ok(trusted) => trusted,
                Err(last) => bail!("expected: {self} {what}\nthe members trusted: {last:?}"),
            }
        })
    }

    /// The machine they own trusts `who` as `role` in `t`'s session (`yori
    /// trust ls`).
    pub fn sees_member_trusted_as(&self, who: &Person, t: &Terminal, role: Role) -> Expect<'_> {
        let what = format!("sees {who} trusted as {} in {}", an(role), t.session);
        let (name, session) = (who.0.name.clone(), t.session.clone());
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.protocol()?;
            let trusted = || async {
                let members = match trusted_members(&c).await {
                    Ok(members) => members,
                    Err(e) => return Ok(Err(e)),
                };
                let roles: Vec<_> = members.iter().filter(|m| m.name == name).flat_map(|m| &m.sessions).collect();
                if roles.iter().any(|s| s.name.as_deref() == Some(session.as_str()) && s.role == role) {
                    return Ok(Ok(()));
                }
                Err(format!("{roles:?}"))
            };
            match crate::wait::poll(within, trusted).await {
                Ok(trusted) => trusted,
                Err(last) => bail!("expected: {self} {what}\n{name}'s roles: {last}"),
            }
        })
    }

    /// Their connection is gone and dialing again is refused, told why
    /// (`reason`, part of it): their key is no longer trusted.
    pub async fn is_refused_reconnecting_to(&self, machine: &Machine, reason: &str) -> Result<()> {
        let what = format!("tries to connect to {} again, and is refused: {reason:?}", machine.name());
        self.step(what, async {
            let address = self.0.dialed.context("they never connected across the network")?;
            // Where it listens now: the run's link passes what reaches it there.
            if machine.learns_its_endpoint().await?.is_none() {
                bail!("{} no longer listens for other machines", machine.name());
            }
            // The refusal may come as the connection is opened, or as it
            // says hello: either way it is the machine's reason.
            let stream = match across::dial(&self.0.at, machine, address).await {
                Ok(stream) => stream,
                Err(e) if format!("{e:#}").contains(reason) => return Ok(()),
                Err(e) => bail!("{self} couldn't reach {} again: {e:#}", machine.name()),
            };
            match Client::connect(stream, &self.0.name, (Role::Viewer, None), self.0.steps.clone(), CHECK_TIMEOUT).await
            {
                Ok(c) => {
                    c.close();
                    bail!("{self} was let in to {} again", machine.name())
                }
                Err(e) if format!("{e:#}").contains(reason) => Ok(()),
                Err(e) => bail!("{self} was refused, but not saying {reason:?}: {e:#}"),
            }
        })
        .await
    }
}

/// The members the machine `c` is connected to trusts (`Trust`).
async fn trusted_members(c: &Client) -> Result<Vec<TrustedMember>> {
    match c.request(|id| ClientMsg::Trust { id }, CHECK_TIMEOUT).await? {
        Some(Reply::Answer(answer)) => match *answer {
            ServerMsg::Trust { trust, .. } => Ok(trust.members),
            other => bail!("`Trust` was answered {other:?}"),
        },
        Some(other) => bail!("`Trust` was answered {other:?}"),
        None => bail!("`Trust` wasn't answered within {}", client::secs(CHECK_TIMEOUT)),
    }
}
