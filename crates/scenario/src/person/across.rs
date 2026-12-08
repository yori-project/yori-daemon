//! People across the run's network: someone at one
//! machine connected to another machine's daemon, through the run's
//! network only (`crate::net`, `crate::across`), and what they notice of
//! the connection itself.
//!
//! Once connected, every step and expectation is the same as for someone
//! at the machine: their protocol client speaks over the network's
//! stream exactly as over the local socket.

mod connections;

use super::{Inner, Person, PersonBuilder, Swap, valid_name};
use crate::client::{self, COLS, Client, ROWS, Reply};
use crate::machine::Machine;
use crate::wait::{CHECK_TIMEOUT, Expect};
use crate::{Terminal, across};
use anyhow::{Result, anyhow, bail};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};
use yori_proto::{ClientMsg, Role};

impl<'w> PersonBuilder<'w> {
    /// They're at `machine`: their clients use its home and its device
    /// key. Then `.connects_to(&other)` reaches another machine from there.
    pub fn on(mut self, machine: &Machine) -> Self {
        self.at = Some(machine.clone());
        self
    }

    /// From the machine they're at (`on`), connect to `machine`'s daemon
    /// across the run's network, as one of its owners: the machine
    /// they're at must be trusted there as a device
    /// (`bob.trusts_the_machine(&laptop)`). The connection is dialed with
    /// that machine's device key at the one address the run's network
    /// gives for `machine` (`w.net().between(&laptop, &studio)?`), so the
    /// link's latency, loss and partitions are its own.
    ///
    /// Someone already in the story (`alice`) connecting from another
    /// machine of theirs is the same person on another device, called
    /// after it there (`alice at desktop`), with that device's key.
    ///
    /// Until the transport exists, the run ends here as pending.
    pub async fn connects_to(self, machine: &Machine) -> Result<Person> {
        let PersonBuilder { world, name, cli, at, .. } = self;
        // Before any step, so a run that can't do this yet is pending,
        // not failed.
        across::transport_exists()?;
        let given = name.clone();
        let name = match &at {
            Some(at) if valid_name(&name) && world.has_person(&name) => format!("{name} at {}", at.name()),
            _ => name,
        };
        let steps = world.steps();
        let net = world.net().clone();
        let what = match &at {
            // Their name says where they are already.
            Some(_) if name != given => format!("connects to {} across the network, as an owner", machine.name()),
            Some(at) => format!("at {}, connects to {} across the network, as an owner", at.name(), machine.name()),
            None => format!("connects to {} across the network", machine.name()),
        };
        let person = steps
            .record(&name, what, async {
                let Some(at) = at else {
                    bail!("say where {name} is first: `.on(&laptop).connects_to(&{})`", machine.name());
                };
                if !valid_name(&given) {
                    bail!("a person's name is lower case letters, not {given:?}");
                }
                if world.has_person(&name) {
                    bail!("there is already a person called {name}");
                }
                if cli {
                    bail!("at the command line, another machine is reached with `yori ... --on`, not this");
                }
                if at.name() == machine.name() {
                    bail!("{name} is at {} already: `owner_on` connects there", at.name());
                }
                let link = net.between(&at, machine)?;
                if machine.learns_its_endpoint().await?.is_none() {
                    bail!("{} doesn't listen for other machines (its `yori net` says so)", machine.name());
                }
                let address = link.address_of(machine)?;
                let key = at.device_key()?.public();
                let (stream, from) = across::dial_from(&at, machine, address).await?;
                let client = Client::connect(stream, &name, (Role::Owner, None), steps.clone(), CHECK_TIMEOUT).await?;
                client.sends_from(from);
                Ok(Person(Arc::new(Inner {
                    name: name.clone(),
                    machine: machine.clone(),
                    at,
                    key,
                    dialed: Some(address),
                    client: Some(Swap::new(client)),
                    cli: None,
                    added: None,
                    events: std::sync::Mutex::new(None),
                    steps: steps.clone(),
                    last_step: AtomicUsize::new(0),
                })))
            })
            .await?;
        world.add_person(person.clone());
        Ok(person)
    }
}

impl<'w> PersonBuilder<'w> {
    /// From the machine they're at (`on`), try to connect to `machine`'s
    /// daemon across the run's network, and be refused before anything is
    /// served, told why (`reason`, part of what they're told): a machine
    /// that doesn't trust their key. They aren't in the
    /// world afterwards.
    pub async fn is_refused_by(self, machine: &Machine, reason: &str) -> Result<()> {
        let PersonBuilder { world, name, at, .. } = self;
        across::transport_exists()?;
        let steps = world.steps();
        let net = world.net().clone();
        let what = format!("tries to connect to {} across the network, and is refused: {reason:?}", machine.name());
        steps
            .record(&name, what, async {
                let Some(at) = at else { bail!("say where {name} is first: `.on(&desk)`") };
                let link = net.between(&at, machine)?;
                if machine.learns_its_endpoint().await?.is_none() {
                    bail!("{} doesn't listen for other machines (its `yori net` says so)", machine.name());
                }
                // The refusal may come as the connection's stream is opened
                // (the daemon closes it the moment the handshake ends), or
                // as it says hello: either way it is the machine's reason,
                // as `is_refused_reconnecting_to` takes it.
                let stream = match across::dial(&at, machine, link.address_of(machine)?).await {
                    Ok(stream) => stream,
                    Err(e) if format!("{e:#}").contains(reason) => return Ok(()),
                    Err(e) => bail!("{name} couldn't reach {}: {e:#}", machine.name()),
                };
                match Client::connect(stream, &name, (Role::Owner, None), steps.clone(), CHECK_TIMEOUT).await {
                    Ok(c) => {
                        c.close();
                        bail!("{name} was let in to {}", machine.name())
                    }
                    Err(e) if format!("{e:#}").contains(reason) => Ok(()),
                    Err(e) => bail!("{name} was refused, but not saying {reason:?}: {e:#}"),
                }
            })
            .await
    }
}

impl Person {
    /// The machine they're at: the one they joined, or the one they
    /// connected from across the network.
    pub fn at(&self) -> &Machine {
        &self.0.at
    }

    /// Their connection is the one they made: it never ended, so a link
    /// that healed carried it through. Checks at once: put it after a
    /// positive check.
    pub fn is_on_the_same_connection(&self) -> Result<()> {
        let result = self.protocol().and_then(|c| match c.with(|v| v.closed.clone()) {
            None => Ok(()),
            Some(why) => bail!("{self}'s connection to {} ended: {why}", self.0.machine.name()),
        });
        self.0.steps.record_now(&self.0.name, format!("is on the same connection to {}", self.0.machine.name()), result)
    }

    /// They never asked for control (sent `TakeControl`) on the connection
    /// they have now: whatever they drive came to them on its own. Checks
    /// at once: put it after a positive check.
    pub fn never_asked_for_control(&self) -> Result<()> {
        let result = self.protocol().and_then(|c| match c.asked_for_control() {
            0 => Ok(()),
            n => bail!("{self} asked for control {n} times on their connection to {}", self.0.machine.name()),
        });
        let what = format!("never asked for control on their connection to {}", self.0.machine.name());
        self.0.steps.record_now(&self.0.name, what, result)
    }

    /// The loopback address their connection to the other machine goes out
    /// from now: its own path through the run's link.
    pub fn sends_from(&self) -> Result<std::net::SocketAddr> {
        let c = self.protocol()?;
        c.sent_from().ok_or_else(|| anyhow!("{self} isn't connected across the run's network"))
    }

    /// Their connection's member id now (a new one each time they connect).
    pub fn connection_id(&self) -> Result<u64> {
        Ok(self.protocol()?.id)
    }

    /// In what they were shown of `t` on their connection now, somebody
    /// always drove it: it never went to nobody (D26: the owner's windows
    /// all drive, so a window of theirs coming and going never leaves it
    /// undriven). Checks at once: put it after a positive check.
    pub fn never_saw_nobody_drive(&self, t: &Terminal) -> Result<()> {
        let what = format!("never saw nobody drive {t}");
        let result = (|| {
            let c = self.protocol()?;
            let drivers: Vec<Option<u64>> = c
                .with(|v| {
                    let tv = v.terminals.iter().find(|(a, _)| *a == t.address).map(|(_, tv)| tv);
                    tv.map(|tv| tv.presence_history.iter().map(|(_, p)| p.driver).collect())
                })
                .unwrap_or_default();
            if drivers.is_empty() {
                bail!("{self} was shown nothing of who drives {t}");
            }
            match drivers.contains(&None) {
                false => Ok(()),
                true => bail!("{self} saw nobody drive {t}: {drivers:?}"),
            }
        })();
        self.0.steps.record_now(&self.0.name, what, result)
    }

    /// They drive `t` now and still do after `d` (at most 10 s), nobody
    /// else driving it at any moment between, as what they were shown says.
    pub async fn still_drives_after(&self, t: &Terminal, d: Duration) -> Result<()> {
        self.step(format!("still drives {t} after {} ms", d.as_millis()), async {
            if d > Duration::from_secs(10) {
                bail!("a check waits at most 10 s, not {d:?}");
            }
            let c = self.protocol()?;
            // Whether they drove it, as each presence said (D26: their person).
            let me = c.id;
            let history = |c: &Client| {
                c.with(|v| {
                    let tv = v.terminals.iter().find(|(a, _)| *a == t.address).map(|(_, tv)| tv);
                    tv.map(|tv| {
                        let drove = |p: &yori_proto::Presence| p.member(me).is_some_and(|m| m.driving);
                        tv.presence_history.iter().map(|(_, p)| drove(p)).collect::<Vec<_>>()
                    })
                })
                .unwrap_or_default()
            };
            let from = history(&c).len();
            if history(&c).last() != Some(&true) {
                bail!("{self} doesn't drive {t} now");
            }
            // The time is what is being checked: nothing to wait for.
            tokio::time::sleep(d).await;
            let since = history(&c).split_off(from);
            match since.contains(&false) {
                false => Ok(()),
                true => bail!("someone else drove {t} meanwhile: {since:?}"),
            }
        })
        .await
    }

    /// Their connection ends: the daemon hung up, or nothing was heard for
    /// the idle timeout.
    pub fn sees_the_connection_end(&self) -> Expect<'_> {
        let what = format!("sees the connection to {} end", self.0.machine.name());
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.protocol()?;
            match c.wait_for(within, |v| v.closed.clone()).await {
                Some(_) => Ok(()),
                None => Err(anyhow!("expected: {self} {what}\nstill open after {}", client::secs(within))),
            }
        })
    }

    /// Their app connects to `machine` again after its connection ended,
    /// attaches every terminal it had attached again and is redrawn, as
    /// the client crate does: a new client, dialed at the
    /// address they dialed before (dialed again, with a growing wait, until
    /// it answers or the check's time is up), takes what the old one showed
    /// of each terminal, and attaches each again.
    pub async fn reconnects_to(&self, machine: &Machine) -> Result<()> {
        self.step(format!("reconnects to {} across the network", machine.name()), async {
            if machine.name() != self.0.machine.name() {
                bail!("{self} is connected to {}, not {}", self.0.machine.name(), machine.name());
            }
            let (Some(swap), Some(address)) = (&self.0.client, self.0.dialed) else {
                bail!("{self} didn't connect to {} across the network", machine.name());
            };
            let old = swap.get();
            let attached: Vec<String> = old.with(|v| v.channels.values().cloned().collect());
            // Where it listens may have changed (its daemon restarted): the
            // run's link passes what reaches it on to wherever it is now.
            if machine.learns_its_endpoint().await?.is_none() {
                bail!("{} no longer listens for other machines", machine.name());
            }
            let deadline = tokio::time::Instant::now() + CHECK_TIMEOUT;
            let mut wait = Duration::from_millis(250);
            let client = loop {
                let tried = async {
                    let (stream, from) = across::dial_from(&self.0.at, machine, address).await?;
                    // The same client as before, connecting again.
                    let (granted, steps) = ((Role::Owner, None), self.0.steps.clone());
                    let c =
                        Client::connect_as(stream, &self.0.name, granted, steps, CHECK_TIMEOUT, old.instance).await?;
                    c.sends_from(from);
                    anyhow::Ok(c)
                };
                match tried.await {
                    Ok(c) => break c,
                    Err(e) if tokio::time::Instant::now() + wait > deadline => {
                        bail!(
                            "{self} couldn't reach {} again within {}: {e:#}",
                            machine.name(),
                            client::secs(CHECK_TIMEOUT)
                        )
                    }
                    Err(_) => {
                        tokio::time::sleep(wait).await;
                        wait = (wait * 2).min(Duration::from_secs(2));
                    }
                }
            };
            client.takes_the_terminals_of(&old);
            swap.replace(client);
            old.close();
            let c = swap.get();
            for terminal in attached {
                let ask = |id| ClientMsg::Attach { id, terminal: terminal.clone(), cols: COLS, rows: ROWS };
                match c.request(ask, CHECK_TIMEOUT).await? {
                    Some(Reply::Attached(n)) if n == terminal => {}
                    Some(Reply::Error(e)) => bail!("{self} couldn't attach to {terminal} again: {e}"),
                    Some(other) => bail!("{self} was answered {other:?} on attaching to {terminal} again"),
                    None => bail!("{self} wasn't attached to {terminal} again within {}", client::secs(CHECK_TIMEOUT)),
                }
            }
            Ok(())
        })
        .await
    }

    /// They type `marker` into `t` and wait for its echo: the time from
    /// the keypress to the echo on their screen, recorded as a step of its
    /// own, never judged.
    pub async fn times_the_echo_of(&self, t: &Terminal, marker: &str) -> Result<Duration> {
        let started = Instant::now();
        self.types(t, marker).await?;
        self.sees(t, marker).within(CHECK_TIMEOUT).await?;
        let took = started.elapsed();
        let what =
            format!("saw the echo of {marker:?} in {t} {} ms after typing it (recorded, not judged)", took.as_millis());
        self.0.steps.record_now(&self.0.name, what, Ok(took))
    }

    /// Ask the machine they're connected to to update itself to `version`
    /// (the latest with none) through its daemon (`Update`): its daemon says it
    /// has started.
    pub async fn asks_to_update(&self, version: Option<&str>) -> Result<()> {
        let what = format!("asks its daemon to update to {}", version.unwrap_or("the latest release"));
        let version = version.map(str::to_string);
        self.step(what, async move {
            let c = self.protocol()?;
            match c.request(|id| ClientMsg::Update { id, version }, CHECK_TIMEOUT).await? {
                Some(Reply::Done) => Ok(()),
                other => Err(anyhow!("its daemon didn't start the update: {other:?}")),
            }
        })
        .await
    }

    /// The machine they're connected to says (`LastUpdate`) its last update
    /// ended, installing `version` (`0.2.0`), within a minute.
    pub async fn is_told_it_updated_to(&self, version: &str) -> Result<()> {
        let what = format!("is told its update installed {version}");
        let version = version.to_string();
        self.step(what, async move {
            let c = self.protocol()?;
            let ended = || async {
                let asked = match c.request(|id| ClientMsg::LastUpdate { id }, CHECK_TIMEOUT).await {
                    Ok(asked) => asked,
                    Err(e) => return Ok(Err(e)),
                };
                if let Some(Reply::Answer(a)) = asked
                    && let yori_proto::ServerMsg::LastUpdate { update, .. } = *a
                {
                    match update.and_then(|u| u.ended) {
                        Some(yori_proto::UpdateEnd::Updated { version: v })
                            if v.starts_with(&format!("{version}+")) =>
                        {
                            return Ok(Ok(()));
                        }
                        Some(other) => return Ok(Err(anyhow!("its update ended otherwise: {other:?}"))),
                        None => return Err("still running"),
                    }
                }
                Err("")
            };
            match crate::wait::poll(Duration::from_secs(60), ended).await {
                Ok(ended) => ended,
                Err(last) => Err(anyhow!("its update didn't end within 60 s ({last})")),
            }
        })
        .await
    }
}
