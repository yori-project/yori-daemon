//! This machine's key and who may connect: `Key`, `Net`,
//! `Trust`, `Untrust`, `TrustName` and `TrustAdd`, and how a change to the
//! trust store reaches the connections it let in **at once**; and the
//! machines this home dials: `Machines`, `MachineAdd`,
//! `MachineRemove`, `MachineName`, `MachineReached` and `MachineSsh`.
//!
//! A change is written down first, one at a time, and only then made in
//! memory and applied to every connection with that key, before the
//! request is answered: a session taken away has its channels closed as
//! `Leave` closes them, its member told why (`your access to pair was
//! removed`) and nothing more of it sent; a role lowered is taken by every
//! terminal the member watches at once (a driver who can no longer drive
//! stops); a key with nothing left has every connection closed with the
//! reason. "At once" means: no frame about what was taken reaches them
//! after the owner is told it's done.

mod apply;
mod machines;
mod untrust;

pub(crate) use untrust::Closing;

use crate::identity;
use crate::state::SessionsFile;
use crate::terminal::Terminal;
use crate::{Conn, Daemon, TrustedConn, log};
use anyhow::{Context as _, Result, bail};
use std::sync::Arc;
use yori_net::PublicKey;
use yori_net::trust::{Added, Trust, TrustRole};
use yori_proto::{
    self as proto, KeyInfo, MemberSession, NetConnection, NetStatus, Role, TrustInfo, TrustedDevice, TrustedMember,
};

impl Daemon {
    fn machine_owner_only(&self, conn: &Conn) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can see or change who may connect to it");
        }
        Ok(())
    }

    /// `Key`: this machine's name, fingerprint and key, after making a new
    /// one if asked (an Owner of the machine only).
    pub(crate) async fn key(&self, conn: &Conn, new: bool) -> Result<KeyInfo> {
        if !new {
            return self.identity.key_info();
        }
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can give it a new key");
        }
        // It would cut every pairing off, the asker's own too: only at the
        // machine, as adding trust is.
        if conn.peer.is_network() {
            bail!("a new key is made only on this machine, never over the network");
        }
        let _one = self.trust.changing.lock().await;
        let identity = self.identity.clone();
        let key = tokio::task::spawn_blocking(move || identity.new_key()).await??;
        self.invalidate_all_sandbox_auth();
        let info = self.identity.info(&key.public());
        self.chat_rebound(&key).await;
        // Listened on again, proving the new key.
        self.trust_changed().await;
        log!(
            self.config.log,
            "yori: this machine has a new key ({}): every machine that trusted the old one must pair again",
            info.fingerprint
        );
        Ok(info)
    }

    /// `Net`: whether it listens, why not, what it couldn't use, the
    /// network connections, and whether it goes direct.
    pub(crate) fn net(&self, conn: &Conn) -> Result<NetStatus> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can see its network");
        }
        let (listening, why) = {
            let l = self.listening.lock().unwrap();
            (l.addresses.iter().map(|a| a.to_string()).collect::<Vec<_>>(), l.why_not.clone())
        };
        let why = match (listening.is_empty(), why) {
            (_, Some(why)) => Some(why),
            (true, None) => Some(self.not_listening_why()),
            (false, None) => None,
        };
        let connections = self
            .trust
            .let_in
            .lock()
            .unwrap()
            .values()
            // Over the network only: a member's agent on this machine's
            // socket is registered for trust changes too.
            .filter(|c| c.conn.peer.is_network())
            .map(|c| NetConnection {
                member: c.conn.id,
                address: c.path.as_ref().map(|p| p.remote().address_text()).unwrap_or_default(),
                rtt_us: c.path.as_ref().map_or(0, |p| u64::try_from(p.rtt().as_micros()).unwrap_or(u64::MAX)),
                name: c.conn.name.clone(),
                fingerprint: c.key.fingerprint(),
                owner: c.conn.grant.owns_machine(),
                sessions: self.member_sessions(c.conn.grant.roles().unwrap_or_default()),
            })
            .collect();
        let mut problems = self.identity.problems();
        if self.config.any_port {
            problems.push(crate::ANY_PORT_NOTE.into());
        }
        Ok(NetStatus { listening, not_listening: why, problems, connections, direct_paths: self.direct_paths() })
    }

    /// Why nothing is listened on when no bind failed: what the settings
    /// and the trust store say, or that this daemon doesn't listen at all.
    pub(crate) fn not_listening_why(&self) -> String {
        use crate::settings::Listen;
        match (self.identity.networking_off(), &self.identity.settings().network.listen) {
            (Some(off), _) => off,
            (None, Listen::Nowhere) => "`listen = false` in config.toml".into(),
            (None, Listen::Unreadable(why)) => format!("{why}: nothing is listened on until it is fixed"),
            (None, _) if !self.someone_to_let_in() => crate::network::NOTHING_TO_LET_IN.into(),
            (None, _) => "this daemon doesn't listen on the network (it runs inside another program)".into(),
        }
    }

    /// Each session with its name (while it has terminals listed) and role.
    fn member_sessions(&self, roles: impl IntoIterator<Item = (u64, Role)>) -> Vec<MemberSession> {
        let sessions = self.sessions.lock().unwrap();
        roles
            .into_iter()
            .map(|(session, role)| MemberSession {
                session,
                name: sessions.get(session).map(|s| s.name().into()),
                role,
            })
            .collect()
    }

    /// The trust store, or why this build can't read it.
    pub(crate) fn store<R>(&self, look: impl FnOnce(&Trust) -> R) -> Result<R> {
        match self.identity.read(look) {
            Some(r) => Ok(r),
            None => {
                bail!("{}", self.identity.networking_off().unwrap_or_else(|| "the trust store can't be read".into()))
            }
        }
    }

    /// `Trust`: who may connect here.
    pub(crate) fn trust_info(&self, conn: &Conn) -> Result<TrustInfo> {
        self.machine_owner_only(conn)?;
        let (devices, members) = self.store(|t| (t.devices.clone(), t.members.clone()))?;
        let devices = devices.iter().filter_map(device_info).collect();
        let members = members
            .into_iter()
            .map(|m| TrustedMember {
                sessions: self.member_sessions(m.roles().map(|(session, role)| (session, Role::from(role)))),
                name: m.name,
                fingerprint: m.key.fingerprint(),
                key: *m.key.as_bytes(),
                since: m.since,
            })
            .collect();
        Ok(TrustInfo { devices, members })
    }

    /// `TrustAdd`: trust a key as a device. Only on this machine's own
    /// socket, or a transport in this process: never over the network.
    pub(crate) async fn trust_add(&self, conn: &Conn, key: [u8; 32], name: &str) -> Result<TrustedDevice> {
        self.machine_owner_only(conn)?;
        if conn.peer.is_network() {
            bail!("trust is added only on this machine, never over the network");
        }
        let key = PublicKey::from_bytes(key)?;
        let _one = self.trust.changing.lock().await;
        let name = name.to_string();
        let device =
            self.write_trust(move |t| Ok(t.add_device(key, &name, Added::Ssh, identity::now())?.clone())).await?;
        log!(self.config.log, "yori: {} ({}) is trusted as a device", device.name, key.fingerprint().short());
        device_info(&device).context("the device just trusted lets nobody in")
    }

    /// `TrustName`: call a device or member something else here.
    pub(crate) async fn trust_name(&self, conn: &Conn, who: &str, name: &str) -> Result<()> {
        self.machine_owner_only(conn)?;
        let _one = self.trust.changing.lock().await;
        let key = self.store(|t| t.find(who))??;
        let name = name.to_string();
        self.write_trust(move |t| t.rename(&key, &name)).await
    }

    /// The session `name` names (by name or `#id`), listed or not: a
    /// member may have a role in one that has no terminals now.
    fn session_named(&self, name: &str) -> Result<u64> {
        if let Ok(s) = self.sessions.lock().unwrap().find(name, |_| true) {
            return Ok(s.id);
        }
        proto::parse_id(name).with_context(|| format!("no session called {name:?}"))
    }

    /// How a session is named to people: its name, else its id.
    fn session_label(&self, session: u64) -> String {
        match self.sessions.lock().unwrap().get(session) {
            Some(s) => s.name().to_string(),
            None => proto::id_address(session),
        }
    }

    /// Change the trust store: written down first (off the async threads),
    /// refused with nothing changed if it can't be. The caller holds
    /// `changing_trust`.
    pub(crate) async fn write_trust<R: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Trust) -> Result<R> + Send + 'static,
    ) -> Result<R> {
        let identity = self.identity.clone();
        let before = self.machines_dialed();
        let had = self.who_has_access();
        let changed = tokio::task::spawn_blocking(move || identity.change(change)).await?;
        for note in self.identity.notes() {
            log!(self.config.log, "yori: {note}");
        }
        // Nothing more of this machine's ports is reached by a key that is
        // an owner no more, nor a machine's by this home once it is gone.
        self.forwards_follow_trust();
        // The machines this home dials, as `Machines` answers: every
        // client of an Owner of the machine is told when they change, and
        // asks again.
        if self.machines_dialed() != before {
            self.events.machines();
        }
        // Who has access, as `Trust` and `Invites` answer: likewise.
        if self.who_has_access() != had {
            self.events.access();
        }
        // Someone no longer trusted is forgotten in what each person has
        // seen.
        self.forget_seen_of_the_untrusted();
        // Which sessions are shared may have changed with it.
        self.reshare();
        // A device whose role went is held no more chat, and asked out of
        // it.
        self.chat_roles_changed().await;
        // Whether to listen may have changed with it.
        self.trust_changed().await;
        changed
    }

    /// Decide again which sessions are **shared** (D27): those
    /// a person other than this machine's owners has a role in. That is a
    /// member's key the trust store gives one, whether this release can
    /// read it or not (a key that is also one of this machine's devices is
    /// its owners', and doesn't count), or a key a transport in this
    /// process gave a grant of sessions (the scenario harness's people,
    /// tests). An invite not used yet gives nobody a role, so it shares
    /// nothing. Told to the sessions, which drop a structure that went
    /// solo. While the trust store can't be read, which sessions are
    /// shared isn't known, and nothing is told.
    pub(crate) fn reshare(&self) {
        let Some(mut shared) = self.identity.read(Trust::sessions_with_members) else { return };
        for grant in self.trust.keyed.lock().unwrap().values() {
            shared.extend(grant.roles().unwrap_or_default().into_keys());
        }
        self.sessions.lock().unwrap().set_shared(shared);
    }

    /// A transport in this process gave a connection's grant more sessions
    /// (the scenario harness, as a person joins another): which sessions
    /// are shared is decided again ([`Daemon::reshare`]).
    pub fn grants_changed(&self) {
        self.reshare();
    }

    /// Who has access here, as `Trust` and `Invites` would answer now
    /// (`None` while the trust store can't be read): its devices (but when
    /// each was last seen, which changes with every connection), members
    /// and invites. A change to it is told to every Owner's client.
    fn who_has_access(&self) -> Option<Access> {
        self.identity.read(|t| Access {
            devices: t.devices.iter().map(|d| (d.key, d.name.clone())).collect(),
            members: t.members.clone(),
            // An invite's failures count too: three revoke it.
            invites: t.invites.iter().map(|i| (i.id, i.uses, i.failures)).collect(),
        })
    }

    /// Give `key` (called `name` if it is new here) `role` in `session`,
    /// written down and applied at once to its connections: what an
    /// invite's join will do. For tests until then; not in
    /// any protocol.
    #[doc(hidden)]
    pub async fn trust_member(&self, key: &PublicKey, name: &str, session: u64, role: Role) -> Result<()> {
        let role = match role {
            Role::Viewer => TrustRole::Viewer,
            Role::Editor => TrustRole::Editor,
            Role::Owner => bail!("a member is a viewer or an editor"),
        };
        let _one = self.trust.changing.lock().await;
        let _changing = self.changing_key(key);
        let (key, name) = (*key, name.to_string());
        self.write_trust(move |t| t.give(key, &name, session, role, None, identity::now())).await?;
        let now = self.identity.trusted(&key);
        let live: Vec<TrustedConn> =
            self.trust.let_in.lock().unwrap().values().filter(|c| c.key == key).cloned().collect();
        futures_util::future::join_all(live.into_iter().map(|c| self.apply_trust(c, now.as_ref()))).await;
        Ok(())
    }

    /// A kept terminal that was lost, no longer kept by `by`: taken off
    /// the list (its removal naming them) and out of the sessions file,
    /// written down first.
    pub(crate) async fn remove_lost_kept(
        &self,
        t: &Arc<Terminal>,
        recorded: proto::Happened,
        by: proto::Person,
    ) -> Result<()> {
        let (session, gone) = (t.session(), t.id());
        let patch = move |file: &mut SessionsFile| {
            for s in file.sessions.iter_mut().filter(|s| s.id == session) {
                s.terminals.retain(|e| e.id != gone);
            }
            file.sessions.retain(|s| s.id != session || !s.terminals.is_empty());
        };
        let me = self.me.clone();
        let removed = t.clone();
        self.persist(patch, move || {
            if let Some(d) = me.upgrade() {
                // Its history says so before it goes: its session may end
                // with it.
                d.history.record(removed.session(), &removed.session_name(), recorded);
                d.sessions.lock().unwrap().remove_by(&removed, by);
            }
            Ok(())
        })
        .await
    }
}

/// Device `d` as `Trust` lists it: none for one that lets nobody in (how
/// it was added is a later release's that this one can't read).
fn device_info(d: &yori_net::trust::Device) -> Option<TrustedDevice> {
    Some(TrustedDevice {
        name: d.name.clone(),
        fingerprint: d.key.fingerprint(),
        key: *d.key.as_bytes(),
        added: (*d.added.known()?).into(),
        since: d.since,
        last_seen: d.last_seen,
    })
}

/// Who has access to this machine, as `Trust` and `Invites` answer it, for
/// telling when it changes ([`Daemon::write_trust`]).
#[derive(PartialEq, Eq)]
struct Access {
    devices: Vec<(PublicKey, String)>,
    members: Vec<yori_net::trust::Member>,
    invites: Vec<(u64, u32, u32)>,
}
