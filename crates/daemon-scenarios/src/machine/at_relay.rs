//! What a machine's daemon says, in its log, of its home relay: that it can't
//! listen there, lost it, is back, is held back by it, was never there, or
//! turned away a dialer at an address the relay gave; its log is where a daemon
//! says these, once each. What its `trust.json` keeps of relays: who reaches it
//! through its relay, and whom it dials through theirs. And whom it
//! holds connections from (`yori net`), whatever a relay does.

use anyhow::{Context as _, Result, bail};
use std::time::Duration;
use yori_net::PublicKey;
use yori_scenario::{CHECK_TIMEOUT, Machine, poll};

/// How long past a handshake's time a count is held: what a handshake's
/// last packets take to cross a relay on a busy machine.
const HOLD_MARGIN: Duration = Duration::from_secs(1);

/// How often a held count is looked at.
const HOLD_LOOK_EVERY: Duration = Duration::from_millis(200);

/// What a machine's daemon says and keeps of its home relay.
pub trait MachineAtRelay {
    /// Its daemon can't listen at its relay, and says why (`reason`, part
    /// of it), in its log: it goes on trying.
    fn cant_listen_at_its_relay(&self, reason: &str) -> impl Future<Output = Result<()>> + Send;

    /// Its daemon lost its relay and says so, once, in its log.
    fn says_it_lost_its_relay(&self) -> impl Future<Output = Result<()>> + Send;

    /// Its daemon is back at its relay and says so in its log.
    fn says_it_is_at_its_relay_again(&self) -> impl Future<Output = Result<()>> + Send;

    /// Its daemon says, in its log, that its relay holds its packets back.
    fn says_its_relay_limits_it(&self) -> impl Future<Output = Result<()>> + Send;

    /// Its daemon's log says a connection from another machine moved
    /// here `times` times in all, the last `how` ("to a direct path",
    /// "back to the relay"): each a new connection on that path, let in
    /// by its key, carrying on the other's stream.
    fn says_a_connection_moved(&self, times: usize, how: &str) -> impl Future<Output = Result<()>> + Send;

    /// Its daemon says, in its log, that it turned away a connection from
    /// `address` as its relay said the dialer was there: as many
    /// handshakes from there are in progress as one address may have.
    fn says_it_turned_away_a_dialer_at(&self, address: &str) -> impl Future<Output = Result<()>> + Send;

    /// Its daemon holds exactly `n` connections from `from`'s key (its
    /// `yori net`), in time.
    fn holds_connections_from(&self, from: &Machine, n: usize) -> impl Future<Output = Result<()>> + Send;

    /// It holds exactly `n` connections, all from `from`'s key, and still
    /// holds exactly those a whole handshake's time later, looked at all
    /// the while: a connection let in that shouldn't be, under any key,
    /// finishes its handshake within that time, and shows.
    fn keeps_holding_connections_from(&self, from: &Machine, n: usize) -> impl Future<Output = Result<()>> + Send;

    /// Its daemon's log says nothing of ever being at its relay. Read
    /// once: a daemon says it as it goes there, before it answers what
    /// took it there, so this is checked after something that would have.
    fn has_never_been_at_its_relay(&self) -> impl Future<Output = Result<()>> + Send;

    /// Its `trust.json` lets exactly `devices` (each by its key, as a
    /// device or a member) in through its relay.
    fn lets_in_through_its_relay_exactly(&self, devices: &[&Machine]) -> impl Future<Output = Result<()>> + Send;

    /// Its `trust.json` keeps `at` as an address `machine` told it of
    /// its own, inside a connection through its relay, and dials it there
    /// too.
    fn keeps_the_address_told_by(
        &self,
        machine: &Machine,
        at: std::net::SocketAddr,
    ) -> impl Future<Output = Result<()>> + Send;

    /// Its `trust.json` dials exactly `machines`, each through its relay.
    fn dials_through_their_relays_exactly(&self, machines: &[&Machine]) -> impl Future<Output = Result<()>> + Send;
}

impl MachineAtRelay for Machine {
    async fn cant_listen_at_its_relay(&self, reason: &str) -> Result<()> {
        let what = format!("says in its log it can't listen at its relay: {reason}");
        let checking = async {
            logs(self, "can't listen at the relay").await?;
            logs(self, reason).await.context("it says why")
        };
        self.steps().record(self.name(), what, checking).await
    }

    async fn says_it_lost_its_relay(&self) -> Result<()> {
        let what = "says in its log it lost its relay, and tries again until it is back".to_string();
        self.steps().record(self.name(), what, logs(self, "lost the relay")).await
    }

    async fn says_it_is_at_its_relay_again(&self) -> Result<()> {
        let what = "says in its log it listens at its relay again".to_string();
        self.steps().record(self.name(), what, logs(self, "listening at the relay")).await
    }

    async fn says_its_relay_limits_it(&self) -> Result<()> {
        let what = "says in its log that its relay holds its packets back".to_string();
        self.steps().record(self.name(), what, logs(self, "holding this machine's packets back")).await
    }

    async fn says_a_connection_moved(&self, times: usize, how: &str) -> Result<()> {
        let what = format!("says in its log a connection moved {how} (move {times})");
        let checking = async {
            let file = self.home().join("daemon.log");
            let moved = || async {
                let log = tokio::fs::read_to_string(&file).await.unwrap_or_default();
                let moves: Vec<&str> = log.lines().filter(|line| line.contains(" moved ")).collect();
                let last_is = moves.last().is_some_and(|line| line.contains(how));
                if moves.len() >= times && last_is { Ok(()) } else { Err(log) }
            };
            poll(CHECK_TIMEOUT, moved).await.map_err(|log| anyhow::anyhow!("{} didn't say so:\n{log}", self.name()))
        };
        self.steps().record(self.name(), what, checking).await
    }

    async fn says_it_turned_away_a_dialer_at(&self, address: &str) -> Result<()> {
        let said = format!("refused a connection from {address} (as its relay says)");
        let what = format!("says in its log it {said}: as many handshakes from there are in progress as it takes");
        self.steps().record(self.name(), what, logs(self, &said)).await
    }

    async fn holds_connections_from(&self, from: &Machine, n: usize) -> Result<()> {
        let what = format!("holds exactly {n} connection(s) from {}'s key (`yori net`)", from.name());
        let checking = async {
            let fingerprint = from.device_key()?.public().fingerprint();
            let held = || async {
                let net = self.net_status().await.map_err(|e| format!("{e:#}"))?;
                let from_it = net.connections.iter().filter(|c| c.fingerprint == fingerprint).count();
                if from_it == n { Ok(()) } else { Err(format!("{from_it}, of {:?}", net.connections)) }
            };
            let last = poll(CHECK_TIMEOUT, held).await;
            last.map_err(|last| anyhow::anyhow!("{} holds {last}", self.name()))
        };
        self.steps().record(self.name(), what, checking).await
    }

    async fn keeps_holding_connections_from(&self, from: &Machine, n: usize) -> Result<()> {
        let what = format!("holds exactly {n} connection(s), all from {}'s key, for a handshake's time", from.name());
        let checking = async {
            let fingerprint = from.device_key()?.public().fingerprint();
            let counts = || async {
                let net = self.net_status().await?;
                let theirs = net.connections.iter().filter(|c| c.fingerprint == fingerprint).count();
                anyhow::Ok((theirs, net.connections.len()))
            };
            let until = tokio::time::Instant::now() + yori_net::quic::handshake_time() + HOLD_MARGIN;
            while tokio::time::Instant::now() < until {
                let (theirs, all) = counts().await?;
                if (theirs, all) != (n, n) {
                    let (name, from) = (self.name(), from.name());
                    bail!(
                        "{name} holds {all} connection(s), {theirs} of them from {from}'s key, not {n} and all from it"
                    );
                }
                tokio::time::sleep(HOLD_LOOK_EVERY).await;
            }
            Ok(())
        };
        self.steps().record(self.name(), what, checking).await
    }

    async fn has_never_been_at_its_relay(&self) -> Result<()> {
        let checking = async {
            let log = tokio::fs::read_to_string(self.home().join("daemon.log")).await?;
            if log.contains(AT_THE_RELAY) {
                bail!("{} was at its relay; its log says:\n{log}", self.name());
            }
            Ok(())
        };
        self.steps().record(self.name(), "has never been at its relay (its log)".to_string(), checking).await
    }

    async fn lets_in_through_its_relay_exactly(&self, devices: &[&Machine]) -> Result<()> {
        let what = format!("lets in through its relay exactly {} (its trust.json)", names(devices));
        let result = (|| {
            let t = self.trust_store()?;
            let devices_through = t.devices.iter().filter(|d| d.through_relay).map(|d| d.key);
            let have: Vec<PublicKey> =
                devices_through.chain(t.members.iter().filter(|m| m.through_relay).map(|m| m.key)).collect();
            same_keys(&have, devices, "lets in through its relay")
        })();
        self.steps().record_now(self.name(), what, result)
    }

    async fn keeps_the_address_told_by(&self, machine: &Machine, at: std::net::SocketAddr) -> Result<()> {
        let what =
            format!("keeps {at}, which {} told it, as an address to dial it at (its trust.json)", machine.name());
        let checking = async {
            let key = machine.device_key()?.public();
            let kept = || async {
                let t = self.trust_store().map_err(|e| format!("{e:#}"))?;
                let told = t.machine(&key).map(|m| m.told.clone()).unwrap_or_default();
                if told.contains(&at.to_string()) { Ok(()) } else { Err(format!("it keeps [{}]", told.join(", "))) }
            };
            poll(CHECK_TIMEOUT, kept).await.map_err(|why| anyhow::anyhow!("{why}"))
        };
        self.steps().record(self.name(), what, checking).await
    }

    async fn dials_through_their_relays_exactly(&self, machines: &[&Machine]) -> Result<()> {
        let what = format!("dials exactly {}, each through its relay (its trust.json)", names(machines));
        let result = (|| {
            let t = self.trust_store()?;
            let dialed: Vec<PublicKey> = t.machines.iter().map(|m| m.key).collect();
            same_keys(&dialed, machines, "dials")?;
            match t.machines.iter().find(|m| !m.relay.as_ref().is_some_and(|relay| relay.on)) {
                Some(m) => bail!("it dials {} without its relay: {:?}", m.name, m.relay),
                None => Ok(()),
            }
        })();
        self.steps().record_now(self.name(), what, result)
    }
}

/// `machine`'s daemon's log says `text`, in time.
async fn logs(machine: &Machine, text: &str) -> Result<()> {
    let file = machine.home().join("daemon.log");
    let said = || async {
        let log = tokio::fs::read_to_string(&file).await.unwrap_or_default();
        if log.contains(text) { Ok(()) } else { Err(log) }
    };
    let seen = poll(CHECK_TIMEOUT, said).await;
    seen.map_err(|log| anyhow::anyhow!("{}'s log doesn't say {text:?}:\n{log}", machine.name()))
}

/// What a daemon's log says as it goes to its relay.
const AT_THE_RELAY: &str = "reachable through the relay";

fn names(machines: &[&Machine]) -> String {
    let names: Vec<&str> = machines.iter().map(|m| m.name()).collect();
    if names.is_empty() { "nobody".to_string() } else { names.join(", ") }
}

/// `have` are exactly the keys of `machines`, or why not.
fn same_keys(have: &[PublicKey], machines: &[&Machine], what: &str) -> Result<()> {
    let mut want = Vec::new();
    for m in machines {
        want.push(m.device_key()?.public());
    }
    if have.len() != want.len() || want.iter().any(|k| !have.contains(k)) {
        let shown: Vec<String> = have.iter().map(|k| k.fingerprint().short()).collect();
        bail!("it {what} [{}], not {}", shown.join(", "), names(machines));
    }
    Ok(())
}
