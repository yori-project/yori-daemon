//! Protocol clients of a machine's daemon: connecting with a role, a key or
//! grants, granting a session, and asking for a snapshot or its status.

use super::runtime::Grants;
use super::{Kind, Machine};
use crate::client::{self, Client, Opened, Reply};
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Context as _, Result, bail};
use yori_proto::{ClientMsg, DaemonStatus, Role};

impl Machine {
    /// A new connection as `name`. Process machines only grant Owner of the
    /// machine: the local socket makes everyone an owner, and the binary
    /// has no way to claim anything else. An in-process machine grants an
    /// owner the same, and a viewer or editor `role` in each session they
    /// join from then on ([`Machine::grant`]): the role the scenario gives
    /// them, exactly.
    pub(crate) async fn connect(&self, name: &str, role: Role) -> Result<Client> {
        self.connect_as(name, role, yori_net::DeviceKey::generate()?.public()).await
    }

    /// As [`Machine::connect`], for someone whose key is `key`: on an
    /// in-process machine, the harness hands the daemon that key with the
    /// grant, so every connection of one person is the same someone (S-002's
    /// "the ones they started" holds across them). A process machine's socket
    /// makes everyone this machine's user.
    pub(crate) async fn connect_as(&self, name: &str, role: Role, key: yori_net::PublicKey) -> Result<Client> {
        self.connect_granted(name, role, key, None).await
    }

    /// As [`Machine::connect_as`], a viewer's or editor's connection sharing
    /// `grants` with another of theirs (their app's subscription: one key,
    /// one grant, as the trust store gives every connection of a member's
    /// key the same sessions). A fresh grant of its own when `None`.
    pub(crate) async fn connect_granted(
        &self,
        name: &str,
        role: Role,
        key: yori_net::PublicKey,
        shared: Option<Grants>,
    ) -> Result<Client> {
        let steps = self.0.steps.clone();
        match &self.0.kind {
            Kind::Process(..) => {
                if role != Role::Owner {
                    bail!(
                        "{} is a process machine: its socket makes everyone an owner. \
                         Start it with `.in_process()` to join as {role:?}",
                        self.0.name
                    );
                }
                let socket = self.socket();
                let connect = || async { Ok(tokio::net::UnixStream::connect(&socket).await?.into_split()) };
                let opened = Opened::settled(connect, CHECK_TIMEOUT)
                    .await
                    .with_context(|| format!("connecting to {}'s daemon", self.0.name))?;
                Client::connect(opened, name, (role, None), steps, CHECK_TIMEOUT).await
            }
            Kind::Added(added) => {
                let (stream, grants) = added.admit(role, key, shared)?;
                // A daemon in this process is this build, which answers the
                // preamble: there is no second connection to fall back on.
                let mut admitted = Some(tokio::io::split(stream));
                let connect = || {
                    let halves = admitted.take().ok_or_else(|| std::io::Error::other("it answered no preamble"));
                    async { halves }
                };
                let opened = Opened::settled(connect, CHECK_TIMEOUT).await?;
                Client::connect(opened, name, (role, grants), steps, CHECK_TIMEOUT).await
            }
        }
    }

    /// A viewer or editor on `client` joins the session called `session`:
    /// from now on their grant gives them their role there, as an invite
    /// for it would from M4. Nothing for the machine's owners.
    pub(crate) fn grant(&self, client: &Client, session: &str) -> Result<()> {
        if let (Some(grants), Kind::Added(added)) = (&client.grants, &self.0.kind) {
            added.grant(grants, client.role, session);
        }
        Ok(())
    }

    /// A fresh snapshot of the sessions, from a connection of the
    /// harness's own: the epoch, the seq it reflects, and the sessions.
    pub(crate) async fn snapshot(&self) -> Result<(u64, u64, Vec<yori_proto::SessionInfo>)> {
        let harness = self.connect("harness", Role::Owner).await?;
        let subscribe = |id| ClientMsg::Subscribe { id, session: None, after: None };
        let reply = harness.request(subscribe, CHECK_TIMEOUT).await?;
        let at = harness.subscription().and_then(|s| s.at);
        harness.close();
        match (reply, at) {
            (Some(Reply::Snapshot(sessions)), Some(at)) => Ok((at.epoch, at.seq, sessions)),
            _ => bail!("{} didn't answer a Subscribe within {}", self.0.name, client::secs(CHECK_TIMEOUT)),
        }
    }

    /// The daemon's status: its build, holders and terminals.
    pub(crate) async fn status(&self) -> Result<DaemonStatus> {
        let harness = self.connect("harness", Role::Owner).await?;
        let reply = harness.request(|id| ClientMsg::Status { id }, CHECK_TIMEOUT).await?;
        harness.close();
        match reply {
            Some(Reply::Status(s)) => Ok(*s),
            _ => bail!("{} didn't answer Status within {}", self.0.name, client::secs(CHECK_TIMEOUT)),
        }
    }
}
