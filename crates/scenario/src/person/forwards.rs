//! Forwards at the command line (S-142 to S-146, S-148, S-149): `yori forward
//! <machine>:<port>`, its list and stopping one, a web server a person's
//! agent starts on a machine, and the person's browser opening it here
//! through a forward. Every machine of a run is on this host: its daemon's
//! forwards listen at [`forwards_listen_at`], so a machine's port is free
//! here as it would be on a device of its own.

use crate::cli::Cli;
use crate::machine::{forwards_listen_at, tcp_listening_on};
use crate::person::Person;
use crate::wait::PROCESS_TIMEOUT;
use crate::{Machine, WebServer};
use anyhow::{Context as _, Result, anyhow, bail};
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

/// How long a browser's connection through a forward may take to be
/// refused when nothing listens at the machine's port: at once, so the
/// browser says it can't connect rather than wait. Well under a
/// connection's idle timeout, which is what a wait would end at.
const AT_ONCE: Duration = Duration::from_secs(5);

/// How long a browser waits for a page through a forward.
const PAGE_WAIT: Duration = Duration::from_secs(20);

/// What `yori forward` says before where it listens here.
const AT_LOCALHOST: &str = "is forwarded here at localhost:";

/// A forward as `yori forward` said it: a machine's port, where it listens
/// here, and what it printed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forward {
    machine: String,
    port: u16,
    local: u16,
    said: String,
}

impl Forward {
    /// Its port on the machine.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The port here it listens at.
    pub fn local(&self) -> u16 {
        self.local
    }

    /// What `yori forward` printed as it opened it.
    pub fn said(&self) -> &str {
        &self.said
    }

    fn named(&self) -> String {
        format!("{}:{}", self.machine, self.port)
    }

    pub(super) fn here(&self) -> SocketAddr {
        SocketAddr::new(forwards_listen_at().into(), self.local)
    }
}

// Steps.
impl Person {
    fn forward_cli(&self) -> Result<&Cli> {
        self.0.cli.as_ref().ok_or_else(|| anyhow!("{self} forwards at the yori command line: `w.person(..).cli()`"))
    }

    /// Their agent starts a web server on `machine`, listening at `ip` on
    /// its loopback alone.
    pub async fn starts_a_web_server(&self, machine: &Machine, ip: IpAddr) -> Result<WebServer> {
        let what = format!("has their agent start a web server on {} at {ip}", machine.name());
        self.step(what, WebServer::start(machine.name(), ip)).await
    }

    /// The web server stops: nothing listens at its port.
    pub async fn stops_the_web_server(&self, server: &WebServer) -> Result<()> {
        let what = format!("stops the web server at port {}", server.port());
        self.step(what, async {
            server.stop();
            Ok(())
        })
        .await
    }

    /// The web server starts again at the same port, as one restarting.
    pub async fn starts_the_web_server_again(&self, server: &WebServer) -> Result<()> {
        let what = format!("starts the web server again at port {}", server.port());
        self.step(what, server.start_again()).await
    }

    /// Another program at their machine holds `port` on every IPv4 address
    /// here (the wildcard address, as many a dev server binds), until the
    /// socket given is dropped: the port is taken for a forward too. It
    /// binds the port without listening, so a machine of the run, on this
    /// host too, finds nothing at `127.0.0.1` there and reaches its own
    /// server at `::1`.
    pub async fn has_a_program_listen_here(&self, port: u16) -> Result<tokio::net::TcpSocket> {
        let what = format!("has another program hold port {port} on every IPv4 address here");
        self.step(what, async {
            let program = tokio::net::TcpSocket::new_v4()?;
            program.set_reuseaddr(false)?;
            program.bind((std::net::Ipv4Addr::UNSPECIFIED, port).into())?;
            Ok(program)
        })
        .await
    }

    /// `yori forward <machine>:<port>` at their machine: the forward, where
    /// it listens here as it said.
    pub async fn forwards(&self, machine: &Machine, port: u16) -> Result<Forward> {
        let what = format!("forwards {}:{port} (`yori forward {}:{port}`)", machine.name(), machine.name());
        self.step(what, self.forward_said(machine.name(), port, None)).await
    }

    /// `yori forward <machine>:<port> --local <local>`.
    pub async fn forwards_at(&self, machine: &Machine, port: u16, local: u16) -> Result<Forward> {
        let name = machine.name();
        let what =
            format!("forwards {name}:{port} at port {local} here (`yori forward {name}:{port} --local {local}`)");
        self.step(what, self.forward_said(name, port, Some(local))).await
    }

    async fn forward_said(&self, machine: &str, port: u16, local: Option<u16>) -> Result<Forward> {
        let said = self.runs_yori_forward(machine, port, local).await?;
        let at = said.find(AT_LOCALHOST).with_context(|| format!("`yori forward` said:\n{said}"))?;
        let digits: String = said[at + AT_LOCALHOST.len()..].chars().take_while(char::is_ascii_digit).collect();
        let local = digits.parse().with_context(|| format!("`yori forward` said:\n{said}"))?;
        Ok(Forward { machine: machine.into(), port, local, said })
    }

    async fn runs_yori_forward(&self, machine: &str, port: u16, local: Option<u16>) -> Result<String> {
        let cli = self.forward_cli()?;
        cli.begin_step();
        let mut args = vec!["forward".to_string(), format!("{machine}:{port}")];
        args.extend(local.map(|local| ["--local".to_string(), local.to_string()]).into_iter().flatten());
        Ok(cli.run(&args, PROCESS_TIMEOUT).await?.replace('\n', ""))
    }

    /// `yori forward` refused, saying `why` (part of it): nothing listens
    /// here for it.
    pub async fn is_refused_forwarding(&self, machine: &str, port: u16, local: Option<u16>, why: &str) -> Result<()> {
        let what = format!("tries to forward {machine}:{port} and is told: {why}");
        self.step(what, async {
            let said = self.runs_yori_forward(machine, port, local).await?;
            if said.contains(AT_LOCALHOST) || !said.contains(why) {
                bail!("`yori forward {machine}:{port}` said:\n{said}");
            }
            Ok(())
        })
        .await
    }

    /// `yori forward --stop <machine>:<port>`.
    pub async fn stops_forwarding(&self, forward: &Forward) -> Result<()> {
        let what = format!("stops forwarding {} (`yori forward --stop {}`)", forward.named(), forward.named());
        self.step(what, async {
            let cli = self.forward_cli()?;
            cli.begin_step();
            let args = ["forward".to_string(), "--stop".to_string(), forward.named()];
            let said = cli.run(&args, PROCESS_TIMEOUT).await?.replace('\n', "");
            if !said.contains("is forwarded no more") {
                bail!("`yori forward --stop` said:\n{said}");
            }
            Ok(())
        })
        .await
    }
}

// Expectations.
impl Person {
    /// `yori forward --list --json` lists exactly `forwards`, in any order
    /// (the daemon's is by machine key), each with whether its port
    /// listened on its machine when it last answered a TCP connection.
    pub async fn sees_forwards(&self, forwards: &[(&Forward, bool)]) -> Result<()> {
        let named: Vec<String> = forwards.iter().map(|(f, _)| f.named()).collect();
        let what = format!(
            "sees `yori forward --list` list {}",
            if named.is_empty() { "none".into() } else { named.join(", ") }
        );
        self.step(what, async {
            let cli = self.forward_cli()?;
            cli.begin_step();
            let args = ["forward", "--list", "--json"].map(str::to_string);
            let printed = cli.run(&args, PROCESS_TIMEOUT).await?;
            let mut listed: Vec<serde_json::Value> = serde_json::from_str(printed.trim())
                .with_context(|| format!("`yori forward --list --json` printed:\n{printed}"))?;
            let mut wanted: Vec<serde_json::Value> =
                forwards.iter().map(|(f, listening)| as_listed(f, *listening)).collect();
            listed.sort_by_key(serde_json::Value::to_string);
            wanted.sort_by_key(serde_json::Value::to_string);
            if listed != wanted {
                bail!("`yori forward --list --json` listed {listed:?}, not {wanted:?}");
            }
            Ok(())
        })
        .await
    }

    /// `forward` listens here at its machine's port, as `yori forward`
    /// said.
    pub async fn sees_it_listen_at_the_machines_port(&self, forward: &Forward) -> Result<()> {
        let what = format!("sees {} forwarded at the same port here", forward.named());
        self.step(what, async {
            match forward.local == forward.port {
                true => Ok(()),
                false => bail!("`yori forward` said:\n{}", forward.said),
            }
        })
        .await
    }

    /// `forward` listens here at another port than its machine's, and
    /// `yori forward` said that one is taken here.
    pub async fn is_told_it_listens_elsewhere_as_that_port_is_taken(&self, forward: &Forward) -> Result<()> {
        let what = format!("is told {} listens at another port here, as {} is taken", forward.named(), forward.port);
        self.step(what, async {
            let taken = format!("port {} is taken here", forward.port);
            match forward.local != forward.port && forward.said.contains(&taken) {
                true => Ok(()),
                false => bail!("`yori forward` said:\n{}", forward.said),
            }
        })
        .await
    }

    /// Their browser opens `forward` here and is shown `server`'s page.
    pub async fn opens_through(&self, forward: &Forward, server: &WebServer) -> Result<()> {
        let what = format!("opens localhost:{} in their browser and sees {}'s page", forward.local, forward.named());
        self.step(what, async {
            let page = tokio::time::timeout(PAGE_WAIT, fetched(forward.here())).await;
            let page = page.with_context(|| format!("no page within {}", crate::secs(PAGE_WAIT)))??;
            if !page.ends_with(&server.page()) {
                bail!("the page at localhost:{} was:\n{page}", forward.local);
            }
            Ok(())
        })
        .await
    }

    /// Their browser opening `forward` is refused at once: its connection
    /// here is taken, then reset as the machine's port refuses it.
    pub async fn is_refused_at_once_opening(&self, forward: &Forward) -> Result<()> {
        let what = format!("opens localhost:{} and is refused at once", forward.local);
        self.step(what, async {
            let refused = tokio::time::timeout(AT_ONCE, fetched(forward.here())).await;
            match refused.with_context(|| format!("not refused within {}", crate::secs(AT_ONCE)))? {
                Err(e) if is_reset(&e) => Ok(()),
                other => bail!("opening localhost:{} came to {other:?}, not a reset", forward.local),
            }
        })
        .await
    }

    /// Nothing listens at `forward`'s port here any more: a connection to
    /// it is refused by this device.
    pub async fn finds_nothing_listening_at(&self, forward: &Forward) -> Result<()> {
        let what = format!("finds nothing listening at localhost:{}", forward.local);
        self.step(what, async {
            match TcpStream::connect(forward.here()).await {
                Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => Ok(()),
                other => bail!("connecting to localhost:{} came to {other:?}", forward.local),
            }
        })
        .await
    }

    /// Every socket that listens at `forward`'s port here is on a loopback
    /// address, as the system says (Linux only: elsewhere nothing is
    /// checked).
    pub async fn sees_it_listen_on_loopback_alone(&self, forward: &Forward) -> Result<()> {
        let what = format!("sees localhost:{} listened at on loopback alone", forward.local);
        self.step(what, async {
            let listening = tcp_listening_on(forward.local);
            if cfg!(target_os = "linux") && listening.is_empty() {
                bail!("nothing listens at port {}", forward.local);
            }
            match listening.iter().find(|at| !at.ip().is_loopback()) {
                Some(at) => bail!("something listens at {at}, which isn't loopback"),
                None => Ok(()),
            }
        })
        .await
    }
}

impl Person {
    /// No daemon of `machines` logged where `forward` reaches or listens,
    /// or anything `server` sent through it: no address, and no line about
    /// forwards with either port in it, even bare.
    pub async fn sees_nothing_of_the_forward_logged(
        &self,
        forward: &Forward,
        server: &WebServer,
        machines: &[&Machine],
    ) -> Result<()> {
        let what = format!("sees nothing of {} or its traffic in its daemons' logs", forward.named());
        self.step(what, async {
            let (port, local) = (forward.port, forward.local);
            let mut said = vec![forward.named(), server.page(), format!("[::1]:{port}"), format!("localhost:{local}")];
            said.extend(
                ["127.0.0.1", "127.0.0.2"].iter().flat_map(|ip| [format!("{ip}:{port}"), format!("{ip}:{local}")]),
            );
            for machine in machines {
                let log = std::fs::read_to_string(machine.home().join("daemon.log"))
                    .with_context(|| format!("reading {}'s daemon log", machine.name()))?;
                if let Some(found) = said.iter().find(|s| log.contains(s.as_str())) {
                    bail!("{}'s log holds {found:?}", machine.name());
                }
                if let Some(line) = log.lines().find(|line| says_a_port_of(line, forward)) {
                    bail!("{}'s log holds a port of {}: {line:?}", machine.name(), forward.named());
                }
            }
            Ok(())
        })
        .await
    }
}

/// Whether `line` is about forwards and holds `forward`'s port or its
/// port here as a number of its own: never part of a longer one.
fn says_a_port_of(line: &str, forward: &Forward) -> bool {
    let ports = [forward.port.to_string(), forward.local.to_string()];
    line.contains("forward")
        && line.split(|c: char| !c.is_ascii_digit()).any(|number| ports.iter().any(|p| p == number))
}

/// A forward as `yori forward --list --json` lists it.
fn as_listed(forward: &Forward, listening: bool) -> serde_json::Value {
    serde_json::json!({
        "machine": forward.machine,
        "port": forward.port,
        "local": forward.local,
        "listening": listening,
    })
}

/// What a browser is given at `at`: a request, half-closed, and what comes
/// back to its end.
async fn fetched(at: SocketAddr) -> Result<String> {
    let mut tcp = TcpStream::connect(at).await?;
    tcp.write_all(b"GET / HTTP/1.0\r\nHost: localhost\r\n\r\n").await?;
    let mut page = Vec::new();
    tcp.read_to_end(&mut page).await?;
    Ok(String::from_utf8_lossy(&page).into_owned())
}

fn is_reset(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>().map(std::io::Error::kind) == Some(std::io::ErrorKind::ConnectionReset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forwards_port_is_found_in_a_line_about_forwards_even_bare_and_never_inside_another_number() {
        let forward = Forward { machine: "studio".into(), port: 3000, local: 49152, said: String::new() };
        assert!(says_a_port_of("yori: a forward opened at 3000", &forward));
        assert!(says_a_port_of("yori: a forward listens at 49152 now", &forward));
        assert!(!says_a_port_of("yori: a forward connection carried 13000 bytes", &forward));
        assert!(!says_a_port_of("yori: holder 3000 ended", &forward), "a line about something else");
    }
}
