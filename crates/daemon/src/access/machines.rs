//! The machines this home dials: `Machines`, `MachineAdd`,
//! `MachineRemove`, `MachineName`, `MachineReached`, `ReachedMachine` and
//! `MachineSsh`, each written down in the trust store before it is
//! answered.

use crate::identity;
use crate::{Conn, Daemon, log};
use anyhow::{Result, bail};
use yori_net::PublicKey;
use yori_net::trust::{Gives, Trust};
use yori_proto::{self as proto, MachineInfo, MemberSession};

impl Daemon {
    /// `Machines`: the machines this home dials.
    pub(crate) fn machines(&self, conn: &Conn) -> Result<Vec<MachineInfo>> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can see the machines it dials");
        }
        let machines = self.store(|t| t.machines.clone())?;
        let now = identity::now();
        Ok(machines.iter().map(|m| self.machine_info(m, Some(now))).collect())
    }

    /// Machine `m` as `Machines` lists it: with how long ago it was last
    /// reached as of `now` by this daemon's clock, or (`None`) without it, as
    /// what is compared to tell whether the machines changed: that time alone
    /// moving tells nobody.
    pub(crate) fn machine_info(&self, m: &yori_net::trust::Machine, now: Option<u64>) -> MachineInfo {
        // What a later release kept that this one can't read gives
        // nothing it can show: no session, and no role in one.
        let gives = match m.gives.known() {
            Some(Gives::Owner) => proto::Gives::Owner,
            Some(Gives::Sessions(given)) => proto::Gives::Sessions(
                given
                    .iter()
                    .filter_map(|g| {
                        let role = (*g.role.known()?).into();
                        Some(MemberSession { session: g.session, name: Some(g.name.clone()), role })
                    })
                    .collect(),
            ),
            None => proto::Gives::Sessions(Vec::new()),
        };
        let is_sandbox = m.is_sandbox
            || self.sandbox_tracks_legacy_key(&m.key)
            || self.identity.is_in_memory_blocked_sandbox_key(&m.key);
        let mut effective;
        let m = if is_sandbox && !m.is_sandbox {
            effective = m.clone();
            effective.is_sandbox = true;
            &effective
        } else {
            m
        };
        MachineInfo {
            name: m.name.clone(),
            fingerprint: m.key.fingerprint(),
            key: *m.key.as_bytes(),
            addresses: m.dialed_at(),
            gives,
            since: m.since,
            refused: m.refused.as_ref().map(|r| proto::MachineRefused { why: r.why.clone(), since: r.since }),
            ssh: m.ssh.as_ref().map(|s| proto::SshAddress { address: s.address.clone(), port: s.port }),
            seen_ago: now.and_then(|now| m.last_seen.map(|at| now.saturating_sub(at))),
            relay: m.told_relay().map(|told| {
                told.map(|r| proto::relay::MachineRelay {
                    relay: r.at.to_string(),
                    on: r.on,
                    relay_only: m.reached_only_through_relay(),
                })
            }),
            let_in: m.let_in.iter().filter_map(|kept| kept.letter()).collect(),
            is_sandbox,
        }
    }

    /// `MachineSsh`: give machine `who` the SSH address this home opens its
    /// folders in an editor over, or take it away. Only on
    /// this machine's own socket, as `MachineAdd`; one that can't be an
    /// address is refused, changing nothing, and one that changes nothing
    /// isn't written.
    pub(crate) async fn machine_ssh(&self, conn: &Conn, who: &str, ssh: Option<proto::SshAddress>) -> Result<()> {
        may_change_machines_here(conn, "an SSH address is set only on this machine, never over the network")?;
        if let Some(why) = ssh.as_ref().and_then(proto::ssh_problem) {
            bail!("{why}");
        }
        let ssh = ssh.map(|s| yori_net::trust::Ssh { address: s.address, port: s.port, other: Default::default() });
        let _one = self.trust.changing.lock().await;
        let key = self.store(|t| t.find_machine(who))??;
        let (name, changes) = self.store(|t| {
            let name = t.machine(&key).map(|m| m.name.clone()).unwrap_or_default();
            (name, t.clone().set_machine_ssh(&key, ssh.clone()))
        })?;
        if !changes? {
            return Ok(());
        }
        let shown = ssh.as_ref().map(shown_ssh);
        self.write_trust(move |t| t.set_machine_ssh(&key, ssh).map(drop)).await?;
        let fp = key.fingerprint().short();
        match shown {
            Some(at) => log!(self.config.log, "yori: this home opens {name} ({fp}) in an editor over ssh as {at}"),
            None => log!(self.config.log, "yori: {name} ({fp}) has no SSH address here now"),
        }
        Ok(())
    }

    /// `MachineReached`: what a client of this home was told when it
    /// dialed machine `key`: it refused
    /// this home's key saying `refused`, or (`None`) it let this home in,
    /// which is kept as when it was last reached too. Only on this machine's
    /// own socket, as `MachineAdd`; written only when it changes what is kept,
    /// and the time at most once every [`proto::MACHINE_SEEN_EVERY`] seconds.
    pub(crate) async fn machine_reached(&self, conn: &Conn, key: [u8; 32], refused: Option<String>) -> Result<()> {
        may_change_machines_here(conn, KEPT_HERE_ONLY)?;
        let key = PublicKey::from_bytes(key)?;
        let _one = self.trust.changing.lock().await;
        let now = identity::now();
        // Written only when it changes what is kept: a client tells this
        // at every dial that ends so, and as it keeps a machine that
        // answers, and most change nothing.
        let reach = self.store(|t| Reach::of(t, &key, refused.as_deref(), now))?;
        if !reach.changes? {
            if reach.seen {
                self.note_machine_seen(key, now).await?;
            }
            return Ok(());
        }
        let told = refused.clone();
        self.write_trust(move |t| Reach::write(t, &key, told.as_deref(), now)).await?;
        let (name, fp) = (reach.name.unwrap_or_default(), key.fingerprint().short());
        match refused {
            Some(_) => {
                log!(self.config.log, "yori: {name} ({fp}) refused this home's key: not dialed until that changes")
            }
            None => log!(self.config.log, "yori: {name} ({fp}) let this home in again"),
        }
        Ok(())
    }

    /// `ReachedMachine`: what kind of reach of machine `key` a client of
    /// this home tells. One that got in
    /// now is `MachineReached` with no refusal: it forgets a refusal, and
    /// is kept as when it was last reached. A connection that got in
    /// earlier and still answers, or ended, is kept as a reach only while
    /// no refusal is kept: it may have got in before the refusal another
    /// client was told, and must never undo it. Only on this machine's own
    /// socket, by an Owner, as `MachineReached`.
    pub(crate) async fn reached_machine(&self, conn: &Conn, key: [u8; 32], kind: yori_proto::ReachKind) -> Result<()> {
        if kind == yori_proto::ReachKind::GotIn {
            return self.machine_reached(conn, key, None).await;
        }
        may_change_machines_here(conn, KEPT_HERE_ONLY)?;
        let key = PublicKey::from_bytes(key)?;
        let _one = self.trust.changing.lock().await;
        let now = identity::now();
        let seen = self.store(|t| seen_unless_refused(t, &key, now))??;
        if seen {
            self.note_machine_seen(key, now).await?;
        }
        Ok(())
    }

    /// Machine `key` was reached at `now`, and nothing else of it changed:
    /// written down as a device's last connection is, with no news to
    /// anyone (what `Machines` lists is compared without it, as `Trust`'s
    /// devices are without when each was last seen) and nothing else
    /// redone. Not while this daemon hands over (the next one reads the
    /// store as it starts, and is told the next reach). The caller holds
    /// `changing_trust`.
    async fn note_machine_seen(&self, key: PublicKey, now: u64) -> Result<()> {
        if self.handover.under_way.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        let identity = self.identity.clone();
        tokio::task::spawn_blocking(move || identity.change(|t| t.seen_machine(&key, now).map(drop))).await??;
        for note in self.identity.notes() {
            log!(self.config.log, "yori: {note}");
        }
        Ok(())
    }

    /// `MachineRemove`: dial `who` no more.
    pub(crate) async fn machine_remove(&self, conn: &Conn, who: &str) -> Result<()> {
        may_change_machines(conn)?;
        let _one = self.trust.changing.lock().await;
        let key = self.store(|t| t.find_machine(who))??;
        if self.store(|t| t.machine(&key).is_some_and(|m| self.is_managed_sandbox_entry(m)))?
            && self.sandbox_tracks_key(&key)
        {
            bail!("use `yori sandbox reset` to remove the managed sandbox machine");
        }
        let gone = self.write_trust(move |t| t.remove_machine(&key)).await?;
        self.invalidate_sandbox_auth_for_key(&key);
        log!(self.config.log, "yori: this home no longer dials {} ({})", gone.name, key.fingerprint().short());
        Ok(())
    }

    /// `MachineName`: call machine `who` something else here.
    pub(crate) async fn machine_name(&self, conn: &Conn, who: &str, name: &str) -> Result<()> {
        may_change_machines(conn)?;
        let _one = self.trust.changing.lock().await;
        let key = self.store(|t| t.find_machine(who))??;
        let name = name.to_string();
        self.write_trust(move |t| t.rename_machine(&key, &name)).await
    }

    /// The machines this home dials, as `Machines` would answer now
    /// (`None` while the trust store can't be read).
    pub(super) fn machines_dialed(&self) -> Option<Vec<MachineInfo>> {
        let machines = self.identity.read(|t| t.machines.clone())?;
        Some(machines.iter().map(|m| self.machine_info(m, None)).collect())
    }
}

/// Why what a machine told a client of this home is refused over the
/// network.
const KEPT_HERE_ONLY: &str = "what a machine said is kept only on this machine, never over the network";

/// Refused unless `conn` is an Owner of this machine.
fn may_change_machines(conn: &Conn) -> Result<()> {
    if !conn.grant.owns_machine() {
        bail!("only an owner of this machine can change the machines it dials");
    }
    Ok(())
}

/// [`may_change_machines`], and on this machine's own socket only:
/// `here_only` says what over the network is refused.
fn may_change_machines_here(conn: &Conn, here_only: &str) -> Result<()> {
    may_change_machines(conn)?;
    if conn.peer.is_network() {
        bail!("{here_only}");
    }
    Ok(())
}

/// An SSH address as the log shows it.
fn shown_ssh(ssh: &yori_net::trust::Ssh) -> String {
    match ssh.port {
        Some(port) => format!("{} (port {port})", ssh.address),
        None => ssh.address.clone(),
    }
}

/// What a dial of a machine that ended as `MachineReached` tells changes
/// in the trust store, worked out on a copy of it.
struct Reach {
    /// The machine's name here, if this home dials it.
    name: Option<String>,
    /// Whether what is kept changes, or why it can't.
    changes: Result<bool>,
    /// Whether, let in, when it was last reached is due to be written.
    seen: bool,
}

impl Reach {
    /// What `refused` (or, `None`, let in) at `now` changes of machine
    /// `key` in `trust`.
    fn of(trust: &Trust, key: &PublicKey, refused: Option<&str>, now: u64) -> Reach {
        let name = trust.machine(key).map(|m| m.name.clone());
        let mut after = trust.clone();
        let changes = after.reached_machine(key, refused, now);
        let seen = refused.is_none() && after.seen_machine(key, now).unwrap_or(false);
        Reach { name, changes, seen }
    }

    /// Write it in `trust`: whether it changed.
    fn write(trust: &mut Trust, key: &PublicKey, refused: Option<&str>, now: u64) -> Result<bool> {
        let changed = trust.reached_machine(key, refused, now)?;
        if refused.is_none() {
            trust.seen_machine(key, now)?;
        }
        Ok(changed)
    }
}

/// Whether a reach of machine `key` at `now` by a connection that got in
/// earlier is written as when it was last reached: never while a refusal
/// is kept, its last reach the refusal, kept as it is.
fn seen_unless_refused(trust: &Trust, key: &PublicKey, now: u64) -> Result<bool> {
    match trust.machine(key) {
        None => bail!("this home doesn't dial {}", key.fingerprint().short()),
        Some(m) if m.refused.is_some() => Ok(false),
        Some(_) => trust.clone().seen_machine(key, now),
    }
}
