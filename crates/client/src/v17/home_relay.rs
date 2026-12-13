//! A machine's home relay, and whether this home dials the machine
//! through it: [`Client::set_relay`].
//!
//! A machine's daemon tells each owner's client on another machine its
//! home relay as it welcomes it (`HomeRelay`). The client passes that on
//! to this home's daemon when it isn't what the home lists, so the home
//! keeps where the machine is reached current; from a machine this home
//! doesn't own it is ignored (only an
//! owner's home keeps it), and so are the addresses it tells inside a
//! connection through its relay. Turning the relay on or
//! off for a machine is said to both ends, this home's daemon first (D27:
//! the home decides): it dials the machine through the relay from then on,
//! or refuses, and only then is the machine asked to let this home's key in
//! through its relay (and be at its relay while it does). A machine that
//! refuses puts the home back as it was.

use super::home_socket::{self, tell_home_at};
use super::telling::TELL_WAIT;
use super::{Core, Remote, Way};
use crate::reach::Told;
use crate::{Client, Error, Runtime};
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::watch;
use yori_proto::relay::{HomeRelay, NoRelay, RelayAsk};
use yori_proto::{ClientMsg, ServerMsg, capability};

impl Client {
    /// Dial the machine this client is connected to through its home
    /// relay from now on (`on`), or only at its addresses: its owner's
    /// choice (`yori machines relay`). On a client of another machine
    /// this home is an Owner of ([`Client::connect_to`]). Refused, in its
    /// words, by a machine that uses no relay (for on) or that this
    /// client reaches through its relay now (for off). This home's daemon
    /// is told first, and may
    /// refuse first (it can't be reached, or only the relay reaches the
    /// machine, for off): the machine is then asked nothing; one that
    /// refuses leaves the home as it was. Off for a machine that uses no
    /// relay changes nothing. Every client of this home hears it
    /// ([`Client::machine_list`]), and each dials the machine so from its
    /// next dial on: the connection it has now goes on as it is.
    pub async fn set_relay(&self, on: bool) -> Result<(), Error> {
        let core = self.core.clone();
        self.runtime.run(async move { core.set_relay(on).await }).await?
    }

    /// The home relay of the machine this client is connected to, as it
    /// told it: where it is, and its `y1:` address there, or why it has
    /// none (its owner turned relays off,
    /// or none is set while Yori's hosted relay has no name). `None` when
    /// it hasn't told yet, or doesn't tell (a client that isn't an Owner
    /// of it). A client of this
    /// machine's own daemon is told it too, and tells
    /// this home nothing of it.
    pub fn home_relay(&self) -> Option<Result<HomeRelay, NoRelay>> {
        self.core.news.home_relay.borrow().clone()
    }

    /// Watch the home relay of the machine this client is connected to, as
    /// its daemon tells it and whenever it changes (including after
    /// [`Client::set_home_relay`] or automatic region selection).
    pub fn home_relay_watch(&self) -> HomeRelayTold {
        HomeRelayTold { told: self.core.news.home_relay.subscribe(), _runtime: self.runtime.clone() }
    }

    /// Change this machine's `network.relay` setting in `config.toml` live:
    /// `Some(address)` sets a custom relay (`host[:port][#pin]`) or `"off"`;
    /// `None` resets to Yori's default auto-routed hosted relays. Owner of
    /// the machine only (works on both this machine and owned remote machines).
    pub async fn set_home_relay(&self, relay: Option<&str>) -> Result<(), Error> {
        let core = self.core.clone();
        let relay = relay.map(str::to_string);
        self.runtime.run(async move { core.set_home_relay(relay).await }).await?
    }
}

/// The home relay of a machine, kept current as its daemon tells it:
/// [`Client::home_relay_watch`].
pub struct HomeRelayTold {
    told: watch::Receiver<Option<Result<HomeRelay, NoRelay>>>,
    _runtime: Arc<Runtime>,
}

impl HomeRelayTold {
    /// As told last (`None` before the daemon has told).
    pub fn now(&self) -> Option<Result<HomeRelay, NoRelay>> {
        self.told.borrow().clone()
    }

    /// Wait for the next change; `None` once the client has shut down.
    pub async fn next(&mut self) -> Option<Option<Result<HomeRelay, NoRelay>>> {
        self.told.changed().await.ok()?;
        Some(self.told.borrow_and_update().clone())
    }
}

impl Core {
    /// Pass on to this home's daemon each change of the addresses `told`
    /// that a machine this home is an owner of tells, inside a connection
    /// through its relay, so the home
    /// dials it at them too, as while its relay is down. Only an owner's
    /// home keeps them.
    pub(super) fn tell_told_addresses(self: &Arc<Self>, told: Option<watch::Receiver<Vec<SocketAddr>>>) {
        let (Way::Remote(remote), Some(told)) = (&self.way, told) else { return };
        if !remote.transport.owns_machine {
            return;
        }
        let core = Arc::downgrade(self);
        tokio::spawn(each_told(told, move |addresses| {
            let Some(core) = core.upgrade() else { return false };
            core.tell(Told::Addresses(addresses), None);
            true
        }));
    }

    /// Keep the home relay `msg` tells of, if it tells of one, and pass
    /// it on to this home's daemon when the machine is another one and
    /// the home listed something else.
    pub(super) fn told_its_home_relay(self: &Arc<Self>, msg: &ServerMsg) {
        let ServerMsg::HomeRelay { relay } = msg else { return };
        let Way::Remote(remote) = &self.way else {
            // This machine's own, to be shown: its home
            // keeps nothing of it.
            let next = Some(relay.clone());
            self.news.home_relay.send_if_modified(|now| std::mem::replace(now, next.clone()) != next);
            return;
        };
        let listed = remote.listed.lock().unwrap().home_relay.clone();
        let told = relay.as_ref().map(|home| home.relay.clone()).map_err(|why| *why);
        let Heard::Kept { tell_home } = heard(remote.transport.owns_machine, &told, &listed) else { return };
        let next = Some(relay.clone());
        self.news.home_relay.send_if_modified(|now| std::mem::replace(now, next.clone()) != next);
        if tell_home {
            remote.listed.lock().unwrap().home_relay = Some(told.clone());
            self.tell(Told::HomeRelay(told), None);
        }
    }

    async fn set_home_relay(self: &Arc<Self>, relay: Option<String>) -> Result<(), Error> {
        let supported = self.capabilities.lock().unwrap().iter().any(|c| c == capability::HOME_RELAY_SETTING);
        if !supported {
            return Err(Error::NotAnswered(
                "that machine's daemon is too old to change its relay from here: update it first".into(),
            ));
        }
        match self.ask(|id| ClientMsg::Relay(RelayAsk::SetHomeRelay { id, relay: relay.clone() })).await? {
            ServerMsg::Done { .. } => Ok(()),
            other => Err(Error::NotAnswered(format!("unexpected answer {other:?}"))),
        }
    }

    /// The home decides and acts first (D27): it keeps what the machine
    /// told of its relay and takes the change, or refuses it, before the
    /// machine is asked anything; a machine that then refuses puts the
    /// home back as it was, so neither end is left changed alone.
    async fn set_relay(self: &Arc<Self>, on: bool) -> Result<(), Error> {
        let Way::Remote(remote) = &self.way else {
            return Err(Error::NotAnswered(
                "a relay is turned on for a machine this home dials: ask on a client of that machine".into(),
            ));
        };
        let name = &remote.name;
        let Some(told) = self.news.home_relay.borrow().clone() else {
            return Err(Error::NotAnswered(format!(
                "{name} didn't say which relay it uses: this home isn't an owner of it, or its relay setting can't \
                 be read (its log says why)"
            )));
        };
        let was = self.dials_through_relay(remote).await?;
        // Where the machine is goes before dialing it there: one after the
        // other, each answered.
        self.tell_home_now(remote, Told::HomeRelay(told.map(|home| home.relay))).await?;
        self.tell_home_now(remote, Told::DialThroughRelay(on)).await?;
        let Err(refused) = self.ask(|id| ClientMsg::Relay(RelayAsk::ReachMe { id, on })).await else { return Ok(()) };
        if was != on {
            // The machine's refusal is what its owner is told; putting the
            // home back can fail only as the change before it would have.
            let _ = self.tell_home_now(remote, Told::DialThroughRelay(was)).await;
        }
        Err(refused)
    }

    /// Whether this home dials `remote` through its relay now, as it lists
    /// it: refused when the home can't say.
    async fn dials_through_relay(&self, remote: &Remote) -> Result<bool, Error> {
        let socket = self.daemon.socket();
        let listing = home_socket::listed_at(&socket, &self.name, &remote.key);
        let listed = match tokio::time::timeout(TELL_WAIT, listing).await {
            Ok(listed) => listed?,
            Err(_) => return Err(Error::NotAnswered("this home's daemon didn't answer".into())),
        };
        let Some(machine) = listed else {
            return Err(Error::NotAnswered(format!("this home no longer dials {}", remote.name)));
        };
        Ok(machine.relay_at().is_some_and(|relay| relay.on))
    }

    /// Tell this home's daemon `tell` of `remote`, and wait for its answer.
    async fn tell_home_now(&self, remote: &Remote, tell: Told) -> Result<(), Error> {
        let socket = self.daemon.socket();
        let telling = tell_home_at(&socket, &self.name, *remote.key.as_bytes(), tell);
        match tokio::time::timeout(TELL_WAIT, telling).await {
            Ok(told) => told,
            Err(_) => Err(Error::NotAnswered("this home's daemon didn't answer".into())),
        }
    }
}

/// What a client does with the home relay a machine told it.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    /// From a machine this home doesn't own: kept nowhere.
    Ignored,
    /// Kept as what the machine told, and told to this home's daemon
    /// when the home lists another.
    Kept { tell_home: bool },
}

/// What a client of a machine does with the home relay it told, or why
/// it has none (`told`), when this home owns it (`owns`) and lists
/// `listed` for it (`None`: nothing told yet).
fn heard(owns: bool, told: &Result<String, NoRelay>, listed: &Option<Result<String, NoRelay>>) -> Heard {
    match owns {
        true => Heard::Kept { tell_home: listed.as_ref() != Some(told) },
        false => Heard::Ignored,
    }
}

/// Hand `tell` each list `told` holds: the one it holds already first,
/// unless it holds none yet, then each change. Until `tell` says nobody
/// listens (`false`), or the connection is gone.
async fn each_told(mut told: watch::Receiver<Vec<SocketAddr>>, mut tell: impl FnMut(Vec<String>) -> bool) {
    let held: Vec<String> = told.borrow_and_update().iter().map(SocketAddr::to_string).collect();
    if !held.is_empty() && !tell(held) {
        return;
    }
    while told.changed().await.is_ok() {
        if !tell(told.borrow_and_update().iter().map(SocketAddr::to_string).collect()) {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_home_relay_is_heard_only_from_a_machine_this_home_owns_and_passed_on_when_it_changed() {
        let told = |relay: &str| Ok(relay.to_string());
        let listed = |relay: &str| Some(Ok(relay.to_string()));
        let kept = |tell_home| Heard::Kept { tell_home };
        assert_eq!(heard(true, &told("other.example.org"), &listed("relay.example.org")), kept(true), "it moved");
        assert_eq!(heard(true, &Err(NoRelay::Off), &listed("relay.example.org")), kept(true), "it uses none now");
        assert_eq!(heard(true, &told("relay.example.org"), &listed("relay.example.org")), kept(false), "as listed");
        assert_eq!(heard(true, &told("relay.example.org"), &None), kept(true), "nothing told before");
        // Why it has none is kept too, and told again when it changes.
        let unnamed = Err(NoRelay::Unnamed);
        assert_eq!(heard(true, &unnamed, &Some(Err(NoRelay::Off))), kept(true), "another reason");
        assert_eq!(heard(true, &unnamed, &Some(unnamed.clone())), kept(false));
        // A machine this home only joined as a member never moves where
        // the home dials it, nor turns its relay off.
        assert_eq!(heard(false, &told("elsewhere.example.org"), &listed("relay.example.org")), Heard::Ignored);
        assert_eq!(heard(false, &Err(NoRelay::Off), &listed("relay.example.org")), Heard::Ignored);
    }

    #[tokio::test]
    async fn what_a_machine_told_before_anyone_listened_is_told_first_then_each_change() {
        let (telling, told) = watch::channel(vec!["192.0.2.7:4710".parse().unwrap()]);
        let (tell, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let passing = tokio::spawn(each_told(told, move |addresses| tell.send(addresses).is_ok()));
        let within = std::time::Duration::from_secs(5);
        assert_eq!(tokio::time::timeout(within, heard.recv()).await.unwrap().unwrap(), ["192.0.2.7:4710"]);
        telling.send_replace(vec!["198.51.100.3:61000".parse().unwrap()]);
        assert_eq!(tokio::time::timeout(within, heard.recv()).await.unwrap().unwrap(), ["198.51.100.3:61000"]);
        drop(telling);
        passing.await.unwrap();
    }
}
