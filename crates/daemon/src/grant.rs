//! What a connection may do, and who it is: its **grant** and its
//! **peer**, handed to [`crate::Daemon::serve`] by the transport that
//! accepted it (D3, D18), never taken from anything the client says.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use yori_net::PublicKey;
use yori_proto::{Fingerprint, Role};

/// A connection's grant.
#[derive(Clone, Debug)]
pub enum Grant {
    /// Owner of this machine: Owner in every session, and may start new
    /// sessions, see the daemon's status and restart it. The local socket
    /// grants this (anyone who can open it is this machine's user), and so
    /// does a paired device's key, but for a restart.
    Machine,
    /// A role in each of these sessions, and nothing else: no other
    /// session is visible to it. A member's key grants this; the scenario
    /// harness's in-process mode does too.
    Sessions(SessionGrants),
}

impl Grant {
    /// A role in each of `sessions` (by id).
    pub fn sessions(sessions: impl IntoIterator<Item = (u64, Role)>) -> Grant {
        let grants = SessionGrants::default();
        for (id, role) in sessions {
            grants.give(id, role);
        }
        Grant::Sessions(grants)
    }

    /// Its role in session `id`, if it has one there.
    pub fn role_in(&self, id: u64) -> Option<Role> {
        match self {
            Grant::Machine => Some(Role::Owner),
            Grant::Sessions(g) => g.0.lock().unwrap().get(&id).copied(),
        }
    }

    /// It may see session `id`.
    pub fn sees(&self, id: u64) -> bool {
        self.role_in(id).is_some()
    }

    /// Owner of this machine.
    pub fn owns_machine(&self) -> bool {
        matches!(self, Grant::Machine)
    }

    /// The most it gives anywhere, for `Welcome` to say (a client shows
    /// it; the daemon never decides by it). A grant of no sessions yet
    /// says Viewer.
    pub fn most(&self) -> Role {
        match self {
            Grant::Machine => Role::Owner,
            Grant::Sessions(g) => g.0.lock().unwrap().values().copied().max().unwrap_or(Role::Viewer),
        }
    }

    /// The sessions it gives a role in, and the roles (`None`: every
    /// session, as Owner of the machine).
    pub(crate) fn roles(&self) -> Option<BTreeMap<u64, Role>> {
        match self {
            Grant::Machine => None,
            Grant::Sessions(g) => Some(g.0.lock().unwrap().clone()),
        }
    }
}

/// The sessions a [`Grant::Sessions`] gives a role in. The transport that
/// made it may give more while the connection is open (an invite accepted
/// later; the harness when a person joins another session), and the trust
/// store takes them away or lowers them at once; the daemon
/// reads it at every request.
#[derive(Clone, Debug, Default)]
pub struct SessionGrants(Arc<Mutex<BTreeMap<u64, Role>>>);

impl SessionGrants {
    /// Give `role` in session `id` (replacing any role given there before).
    pub fn give(&self, id: u64, role: Role) {
        self.0.lock().unwrap().insert(id, role);
    }

    /// No role in session `id` any more.
    pub(crate) fn take(&self, id: u64) {
        self.0.lock().unwrap().remove(&id);
    }
}

/// Who a connection is, as its transport proved it (D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Peer {
    /// This machine's own socket: its user.
    ThisMachine,
    /// The holder of a device key: proved by TLS over the network
    /// (`network`), or a key a transport in this process gave (the
    /// scenario harness's people, tests).
    Key { key: PublicKey, network: bool },
}

impl Peer {
    /// The fingerprint members are shown: none for this
    /// machine's own socket.
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        match self {
            Peer::ThisMachine => None,
            Peer::Key { key, .. } => Some(key.fingerprint()),
        }
    }

    /// Its device key: this machine's own (`own`) on its own socket.
    pub fn device_key(&self, own: PublicKey) -> PublicKey {
        match self {
            Peer::ThisMachine => own,
            Peer::Key { key, .. } => *key,
        }
    }

    /// The device a letter written for this connection names (the letter): from
    /// inside a terminal here, whoever started it, this machine's own (`own`),
    /// since the person there is at this machine, which holds no other device's
    /// chat key, and a newcomer is then offered the chat by the machine, as for
    /// any invite or pairing run here; otherwise the connection's own device.
    pub(crate) fn letter_device(&self, caller: MadeFrom, own: PublicKey) -> PublicKey {
        match caller {
            MadeFrom::Terminal(_) => own,
            MadeFrom::Outside => self.device_key(own),
        }
    }

    /// It came over the network.
    pub fn is_network(&self) -> bool {
        matches!(self, Peer::Key { network: true, .. })
    }

    /// Who a terminal it starts is started by.
    pub fn starter(&self) -> Starter {
        match self {
            Peer::ThisMachine => Starter::ThisMachine,
            Peer::Key { key, .. } => Starter::Key(*key.as_bytes()),
        }
    }
}

/// Who started a terminal: a key, so every connection with
/// it counts (another window of the same device, a reconnect, after a
/// restart), or this machine's own socket. Kept in `sessions.state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Starter {
    ThisMachine,
    /// The device key's 32 bytes: decided by the key itself, never by its
    /// fingerprint, which is only a label.
    Key([u8; 32]),
}

/// Who started a terminal, as the daemon knows it: kept with it in
/// memory, in its record (`terminals.state`) and in its entry in
/// `sessions.state`. It decides whose authority a call from inside the
/// terminal has, and whether a member counts as its starter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordedStarter {
    /// Who started it.
    Named(Starter),
    /// Nobody named: a terminal of a build before M4, which only this
    /// machine's own socket could start, so this machine's owner's; or a
    /// record of legacy, given its starter as its terminal is adopted.
    Unnamed,
    /// Nothing says who started it: its record was made again from its
    /// holder's word as its terminal was taken over, with no entry in the
    /// sessions file to name its starter. A call from inside it is
    /// refused, and no member counts as its starter, so a member's
    /// terminal is never taken for the owner's.
    Unknown,
}

impl RecordedStarter {
    /// Who started it, if it names anyone.
    pub fn starter(self) -> Option<Starter> {
        match self {
            RecordedStarter::Named(starter) => Some(starter),
            RecordedStarter::Unnamed | RecordedStarter::Unknown => None,
        }
    }

    /// Whether `me` is named its starter: never for one that names nobody.
    pub fn is(self, me: Starter) -> bool {
        self == RecordedStarter::Named(me)
    }
}

/// Who ended a terminal's program, as the daemon keeps it: the device
/// their end came from and the name they had here then. Kept in the
/// terminal's record while its program runs, and in its entry in
/// `sessions.state` once it exited; who it shows is decided from it as
/// a starter's is ([`crate::Daemon::starter_shown`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ender {
    pub device: Starter,
    pub name: String,
}

impl Ender {
    /// Who ended a terminal, as a file keeps them: their device, read as a
    /// starter is, and the name they had here then. Nobody unless a device
    /// is named (one this build can't name ended it, as far as anyone is
    /// told, by itself).
    pub(crate) fn kept(device: Option<RecordedStarter>, name: Option<String>) -> Option<Ender> {
        let device = device.and_then(RecordedStarter::starter)?;
        Some(Ender { device, name: name.unwrap_or_default() })
    }
}

/// Where a connection was made from: a fact of its own, since a call from
/// a terminal that is gone is still a call from inside a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MadeFrom {
    /// Outside every terminal of this daemon.
    Outside,
    /// A process in one of this daemon's terminals, by id; `None` for one
    /// removed since its program ended.
    Terminal(Option<u64>),
}

impl MadeFrom {
    /// The terminal it was made from, if that is still listed.
    pub(crate) fn terminal(self) -> Option<u64> {
        match self {
            MadeFrom::Outside => None,
            MadeFrom::Terminal(terminal) => terminal,
        }
    }
}

/// What a transport hands the daemon for one connection: its grant, who it
/// is, and the name it is known by here if its trust entry gives one
/// (otherwise its `Hello`'s name, a label only).
#[derive(Clone)]
pub struct Admission {
    pub(crate) grant: Grant,
    pub(crate) peer: Peer,
    /// Its trust entry's name: used instead of `Hello`'s.
    pub(crate) name: Option<String>,
    /// Admitted by the trust store: changes to it reach this connection
    /// at once.
    pub(crate) by_trust: bool,
    /// Where a network connection is, and its round trip (`yori net`).
    pub(crate) path: Option<yori_net::quic::Path>,
    /// Where it was made from, as the daemon found it from the connecting
    /// process: from inside a terminal, its grant and who
    /// it is are that terminal's starter's.
    pub(crate) caller: MadeFrom,
}

impl std::fmt::Debug for Admission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Admission")
            .field("grant", &self.grant)
            .field("peer", &self.peer)
            .field("name", &self.name)
            .field("by_trust", &self.by_trust)
            .field("path", &self.path)
            .field("caller", &self.caller)
            .finish()
    }
}

impl Admission {
    /// This machine's own socket, or a transport that proves no key: as
    /// [`crate::Daemon::serve`] takes it.
    pub(crate) fn local(grant: Grant) -> Admission {
        Admission { grant, peer: Peer::ThisMachine, name: None, by_trust: false, path: None, caller: MadeFrom::Outside }
    }

    /// A transport in this process that gives each connection a key of its
    /// own choosing (the scenario harness: one per person) along with its
    /// grant. Not a network connection, and not the trust store's: with
    /// Owner of the machine it may do what the local socket may, so it is
    /// built only with the `harness` feature (the scenario crate's and the
    /// tests'): a network transport has only [`crate::Daemon::admit`].
    #[cfg(feature = "harness")]
    pub fn keyed(grant: Grant, key: PublicKey) -> Admission {
        Admission::with_key(grant, key)
    }

    /// As `keyed`, for [`crate::Daemon::serve`]'s grants of some sessions.
    pub(crate) fn with_key(grant: Grant, key: PublicKey) -> Admission {
        Admission {
            grant,
            peer: Peer::Key { key, network: false },
            name: None,
            by_trust: false,
            path: None,
            caller: MadeFrom::Outside,
        }
    }

    /// The network connection it is on, for `yori net` to say where it is
    /// and its round trip.
    pub fn over(mut self, path: yori_net::quic::Path) -> Admission {
        self.path = Some(path);
        self
    }

    /// What the connection may do.
    pub fn grant(&self) -> &Grant {
        &self.grant
    }

    /// Who it is.
    pub fn peer(&self) -> Peer {
        self.peer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_gives_roles_only_where_it_says() {
        assert_eq!(Grant::Machine.role_in(42), Some(Role::Owner));
        assert!(Grant::Machine.owns_machine());
        let g = Grant::sessions([(1, Role::Editor)]);
        assert_eq!(g.role_in(1), Some(Role::Editor));
        assert_eq!(g.role_in(2), None);
        assert!(!g.owns_machine() && !g.sees(2));
        let Grant::Sessions(more) = &g else { unreachable!() };
        more.give(2, Role::Viewer);
        assert_eq!(g.role_in(2), Some(Role::Viewer), "the transport may give more while it is open");
        assert_eq!(g.most(), Role::Editor);
        more.take(1);
        assert_eq!(g.role_in(1), None, "and the trust store takes away");
        assert_eq!(Grant::sessions([]).most(), Role::Viewer);
    }

    #[test]
    fn a_peer_is_shown_by_fingerprint_and_starts_terminals_as_its_key() {
        let key = yori_net::DeviceKey::generate().unwrap().public();
        let peer = Peer::Key { key, network: true };
        assert_eq!(peer.fingerprint(), Some(key.fingerprint()));
        assert!(peer.is_network());
        assert_eq!(peer.starter(), Starter::Key(*key.as_bytes()));
        assert_eq!(Peer::ThisMachine.fingerprint(), None);
        assert!(!Peer::ThisMachine.is_network());
        assert_eq!(Peer::ThisMachine.starter(), Starter::ThisMachine);
        assert!(!Peer::Key { key, network: false }.is_network());
    }

    #[test]
    fn a_letter_from_inside_a_terminal_names_this_machine_whoever_started_it() {
        let (own, owners) = (key(), key());
        let another_owners = Peer::Key { key: owners, network: true };
        assert_eq!(another_owners.letter_device(MadeFrom::Terminal(Some(7)), own), own, "their terminal here");
        assert_eq!(another_owners.letter_device(MadeFrom::Terminal(None), own), own, "one removed since");
        assert_eq!(Peer::ThisMachine.letter_device(MadeFrom::Terminal(Some(7)), own), own);
        assert_eq!(another_owners.letter_device(MadeFrom::Outside, own), owners, "their own device");
        assert_eq!(Peer::ThisMachine.letter_device(MadeFrom::Outside, own), own);
    }

    fn key() -> PublicKey {
        yori_net::DeviceKey::generate().unwrap().public()
    }
}
