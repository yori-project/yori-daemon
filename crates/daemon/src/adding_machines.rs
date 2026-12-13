//! Adding a machine this home dials: `MachineAdd`, for
//! one dialed at its addresses, and the relay's `MachineAdd`, for one
//! that was reached through its home relay. Only on this
//! machine's own socket, as `TrustAdd`: never over the network. Either keeps
//! the letter it is handed: the device that let this home in there.

use crate::{Conn, Daemon, identity, log};
use anyhow::{Result, bail};
use yori_net::PublicKey;
use yori_net::relay::RelayAddress;
use yori_net::trust::{GivenSession, Gives, Machine, NewMachine, Trust, TrustRole, needs_an_address};
use yori_proto::keeping::{OrUnknown, OtherKeys};
use yori_proto::letter::Covers;
use yori_proto::relay::JoinedAt;
use yori_proto::{self as proto, MachineInfo, Role, ServerMsg};

/// A machine a client asked this home to dial.
pub(crate) struct Asked {
    pub key: [u8; 32],
    pub name: String,
    pub addresses: Vec<String>,
    pub gives: proto::Gives,
    /// The device that let this home in there, as the join's answer named
    /// it: kept for the sessions `gives` names (every one, for an Owner).
    /// None erases no letter kept.
    pub let_in_by: Option<[u8; 32]>,
}

impl Daemon {
    /// `MachineAdd`: dial `asked` as a machine that trusts this home's
    /// key, at its addresses. The answer to request `id`.
    pub(crate) async fn machine_add(&self, conn: &Conn, id: u64, asked: Asked) -> Result<ServerMsg> {
        let (key, gives) = self.may_add(conn, asked.key, asked.gives)?;
        needs_an_address(&asked.addresses)?;
        let letters = letters_of(asked.let_in_by, &gives)?;
        let _one = self.trust.changing.lock().await;
        let Asked { name, addresses, .. } = asked;
        let machine = self
            .write_trust(move |t| {
                t.add_machine(key, &name, &addresses, gives, identity::now())?;
                keep_letters(t, &key, letters)
            })
            .await?;
        Ok(ServerMsg::MachineAdded { id, machine: self.added(&machine) })
    }

    /// The relay's `MachineAdd`: dial `asked`, whose home relay is
    /// `relay`, as where it was `joined_at` says ([`Trust::add_machine_at_relay`]):
    /// through that relay from now on, needing no address, or at its
    /// addresses with its relay kept off.
    pub(crate) async fn machine_add_at_relay(
        &self,
        conn: &Conn,
        asked: Asked,
        (relay, joined_at): (&str, JoinedAt),
    ) -> Result<MachineInfo> {
        let relay = RelayAddress::parse(relay)?;
        let (key, gives) = self.may_add(conn, asked.key, asked.gives)?;
        let letters = letters_of(asked.let_in_by, &gives)?;
        let _one = self.trust.changing.lock().await;
        let Asked { name, addresses, .. } = asked;
        let machine = self
            .write_trust(move |t| {
                let new = NewMachine { key, name: &name, addresses: &addresses, gives };
                t.add_machine_at_relay(new, relay, joined_at, identity::now())?;
                keep_letters(t, &key, letters)
            })
            .await?;
        Ok(self.added(&machine))
    }

    /// Whether `conn` may add the machine with `key`, and what it gives as
    /// this home keeps it.
    fn may_add(&self, conn: &Conn, key: [u8; 32], gives: proto::Gives) -> Result<(PublicKey, Gives)> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can change the machines it dials");
        }
        if conn.peer.is_network() {
            bail!("a machine is added only on this machine, never over the network");
        }
        let key = PublicKey::from_bytes(key)?;
        if self.identity.key_info().is_ok_and(|k| k.key == *key.as_bytes()) {
            bail!("that is this machine's own key");
        }
        Ok((key, given(gives)?))
    }

    fn added(&self, machine: &Machine) -> MachineInfo {
        let fingerprint = machine.key.fingerprint().short();
        let at = match (machine.known_relay(), machine.addresses.is_empty()) {
            (Some(relay), true) if relay.on => format!("through the relay {}", relay.at.host),
            (Some(relay), false) if relay.on => {
                format!("at {} and through the relay {}", machine.addresses.join(", "), relay.at.host)
            }
            _ => format!("at {}", machine.addresses.join(", ")),
        };
        log!(self.config.log, "yori: this home dials {} ({fingerprint}) {at}", machine.name);
        self.machine_info(machine, Some(identity::now()))
    }
}

/// What a machine gives, as this home keeps it: a label, never a role
/// here (D3), since that machine decides.
fn given(gives: proto::Gives) -> Result<Gives> {
    let proto::Gives::Sessions(given) = gives else { return Ok(Gives::Owner) };
    let sessions = given.into_iter().map(|session| {
        let role = match session.role {
            Role::Editor => TrustRole::Editor,
            Role::Viewer => TrustRole::Viewer,
            Role::Owner => bail!("a machine gives a viewer or an editor in a session, never an owner"),
        };
        let name = session.name.unwrap_or_else(|| proto::id_address(session.session));
        Ok(GivenSession { session: session.session, name, role: OrUnknown::Known(role), other: OtherKeys::default() })
    });
    Ok(Gives::Sessions(sessions.collect::<Result<Vec<_>>>()?))
}

/// The letter a machine's record is handed with, for each session it
/// covers: every one for an Owner, else each session it gives; none for
/// none.
fn letters_of(let_in_by: Option<[u8; 32]>, gives: &Gives) -> Result<Vec<(PublicKey, Covers)>> {
    let Some(by) = let_in_by else { return Ok(Vec::new()) };
    let by = PublicKey::from_bytes(by)?;
    let covers = match gives {
        Gives::Owner => vec![Covers::Every],
        Gives::Sessions(given) => given.iter().map(|g| Covers::Session(g.session)).collect(),
    };
    Ok(covers.into_iter().map(|covers| (by, covers)).collect())
}

/// Keep `letters` with the record of machine `key`, just added: the
/// machine as this home keeps it now.
fn keep_letters(t: &mut Trust, key: &PublicKey, letters: Vec<(PublicKey, Covers)>) -> Result<Machine> {
    for (by, covers) in letters {
        t.keep_letter(key, by, covers)?;
    }
    Ok(t.machine(key).cloned().expect("just added"))
}
