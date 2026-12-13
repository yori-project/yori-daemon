//! The TCP ports a terminal's programs listen on, as a person's app is
//! told them (S-147): an Owner of the machine sees each in the terminal's
//! listing as it opens and closes, a member never; and every port the
//! machine's programs listen on, asked for. Protocol people only: the
//! daemon tells them, so it is what their subscription says.

use super::{Person, Terminal};
use crate::Machine;
use crate::client::{self, Reply};
use crate::stand_ins::FAKE_SERVER;
use crate::wait::{CHECK_TIMEOUT, Expect};
use anyhow::{Context as _, Result, anyhow, bail};
use yori_proto::{ClientMsg, Port, ServerMsg, SessionInfo, TerminalInfo};

/// A server started in a terminal, as it said itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartedServer {
    /// Its process.
    pub pid: u32,
    /// The port it listens on, at `127.0.0.1`.
    pub port: u16,
}

/// What the stand-in server says once it listens, before its port.
const LISTENING_ON: &str = " listening on 127.0.0.1:";

// Steps.
impl Person {
    /// Start a server in the background in `t` (a shell), on a free port
    /// of `127.0.0.1`: its pid and port, once it says it listens.
    pub async fn starts_a_server_in(&self, t: &Terminal) -> Result<StartedServer> {
        self.types(t, &format!("{FAKE_SERVER} &\n")).await?;
        self.sees(t, LISTENING_ON).await?;
        let screen = self.screen(t).unwrap_or_default();
        self.step(format!("reads the server's pid and port in {t}"), async { server_on(&screen) }).await
    }

    /// Ask `machine`'s daemon for every port its programs listen on.
    /// Fails if refused.
    pub async fn lists_ports(&self, machine: &Machine) -> Result<Vec<Port>> {
        self.step(format!("lists the ports on {}", machine.name()), async {
            let c = self.client_on(machine)?;
            self.begin_step();
            match c.request(|id| ClientMsg::Ports { id }, CHECK_TIMEOUT).await? {
                Some(Reply::Answer(answer)) => match *answer {
                    ServerMsg::PortList { ports, .. } => Ok(ports),
                    other => bail!("{self}'s ask for the ports was answered {other:?}"),
                },
                Some(Reply::Error(e)) => bail!("{self} wasn't told the ports: {e}"),
                Some(other) => bail!("{self}'s ask for the ports was answered {other:?}"),
                None => bail!("{self}'s ask for the ports wasn't answered within {}", client::secs(CHECK_TIMEOUT)),
            }
        })
        .await
    }

    /// Ask for `machine`'s ports without expecting it to work; follow
    /// with `is_refused`.
    pub async fn tries_to_list_ports(&self, machine: &Machine) -> Result<()> {
        self.step(format!("tries to list the ports on {}", machine.name()), async {
            let c = self.protocol()?;
            self.begin_step();
            c.send_request(|id| ClientMsg::Ports { id })?;
            Ok(())
        })
        .await
    }
}

// Expectations.
impl Person {
    /// Their app's listing says `t` listens on `port` (at `127.0.0.1`).
    pub fn is_told_port(&self, t: &Terminal, port: u16) -> Expect<'_> {
        self.told_ports(t, format!("is told {t} listens on port {port}"), move |ports| {
            ports.iter().any(|p| p.port == port && p.address.is_loopback())
        })
    }

    /// Their app's listing says `t` doesn't listen on `port` (any more).
    pub fn is_told_port_gone(&self, t: &Terminal, port: u16) -> Expect<'_> {
        self.told_ports(t, format!("is told {t} no longer listens on port {port}"), move |ports| {
            ports.iter().all(|p| p.port != port)
        })
    }

    /// Their app's listing says no port of any terminal on `t`'s machine,
    /// as followed since they subscribed and in a fresh listing too: what
    /// a member is told.
    pub fn is_told_no_ports(&self, t: &Terminal) -> Expect<'_> {
        let t = t.clone();
        let what = format!("is told no ports on {}", t.machine);
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let followed = self.watching_on(&t).await?.listing();
            let fresh = self.client_for(&t)?;
            let (listing, _) = fresh.list_until(within, |_| true).await?;
            for (how, listing) in [("followed", followed), ("fresh", listing)] {
                if let Some(told) = any_ports(&listing) {
                    bail!("expected: {self} {what}\nthe {how} listing has {told}");
                }
            }
            Ok(())
        })
    }

    /// Their app's listing of `t` satisfies `ports`, as its events have
    /// told it.
    fn told_ports(
        &self,
        t: &Terminal,
        what: String,
        ports: impl Fn(&[Port]) -> bool + Send + Sync + 'static,
    ) -> Expect<'_> {
        let t = t.clone();
        Expect::new(self.0.steps.clone(), &self.0.name, what.clone(), move |within| async move {
            let c = self.watching_on(&t).await?;
            let told = c.wait_for(within, |v| {
                let listed = terminal_in(&v.subscription.as_ref()?.sessions, &t)?;
                ports(&listed.ports).then_some(())
            });
            if told.await.is_some() {
                return Ok(());
            }
            let now = terminal_in(&c.listing(), &t).map(|i| i.ports.clone());
            Err(anyhow!("expected: {self} {what}\nstill not so after {}; told {now:?}", client::secs(within)))
        })
    }
}

/// `t`'s listing in `sessions`.
fn terminal_in<'a>(sessions: &'a [SessionInfo], t: &Terminal) -> Option<&'a TerminalInfo> {
    let s = sessions.iter().find(|s| s.name == t.session)?;
    s.terminals.iter().find(|i| i.address(&s.name) == t.address || i.address(&s.name) == t.name)
}

/// The first terminal in `sessions` listed with ports, and its ports.
fn any_ports(sessions: &[SessionInfo]) -> Option<String> {
    let t = sessions.iter().flat_map(|s| &s.terminals).find(|t| !t.ports.is_empty())?;
    Some(format!("terminal {} listening on {:?}", t.id, t.ports))
}

/// The server's pid and port, as it said them on `screen`:
/// `fake server <pid> listening on 127.0.0.1:<port>`.
fn server_on(screen: &str) -> Result<StartedServer> {
    let line = screen.lines().find(|l| l.contains(LISTENING_ON)).context("no server said it listens")?;
    let (said, port) = line.split_once(LISTENING_ON).context("no port")?;
    let pid = said.rsplit(' ').next().unwrap_or_default();
    let pid = pid.parse().with_context(|| format!("no pid in {line:?}"))?;
    let port = port.trim().parse().with_context(|| format!("no port in {line:?}"))?;
    Ok(StartedServer { pid, port })
}

#[cfg(test)]
mod tests;
