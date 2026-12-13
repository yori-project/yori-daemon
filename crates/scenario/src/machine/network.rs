//! A machine on the network: where its daemon listens for other machines,
//! checked to be loopback only, read from its settings, `yori net` and the
//! OS's own socket tables.

use super::Machine;
use crate::client::{self, Reply};
use crate::net::Endpoint;
use crate::wait::CHECK_TIMEOUT;
use anyhow::{Context as _, Result, bail};
use std::net::SocketAddr;
use yori_proto::{ClientMsg, Role};

impl Machine {
    /// Where its daemon listens for other machines, as it last said
    /// ([`Machine::learns_its_endpoint`]): always a loopback address. Other
    /// machines never dial it there, only through the run's network
    /// (`w.net().between(&a, &b)?.address_of(&b)`), whose links pass what
    /// reaches this machine on to it.
    pub fn endpoint(&self) -> Option<SocketAddr> {
        self.0.endpoint.get()
    }

    pub(crate) fn endpoint_cell(&self) -> Endpoint {
        self.0.endpoint.clone()
    }

    /// Ask its daemon where it listens (`Net`), and from now on pass what
    /// reaches this machine there. Fails the run if it listens on anything
    /// but loopback, or says an address the harness can't
    /// read. Not listening is no failure: [`Machine::endpoint`] is then `None`.
    pub async fn learns_its_endpoint(&self) -> Result<Option<SocketAddr>> {
        let at = listening_on(&self.0.name, &self.listening().await?)?;
        // Once it says it listens (its bind has happened), what the OS says
        // its process holds too, independently of what the daemon says.
        if let Some(at) = at {
            let pid = self.pid().unwrap_or_else(std::process::id);
            sockets_only_on_loopback(&self.0.name, pid, at.port())?;
        }
        self.0.endpoint.set(at)?;
        Ok(at)
    }

    /// Its daemon has no port open for other machines: it trusts nobody
    /// yet, so there is nobody to let in.
    pub async fn listens_on_no_port(&self) -> Result<()> {
        let what = "has no port open for other machines (nobody to let in)".to_string();
        self.0
            .steps
            .record(&self.0.name, what, async {
                match self.listening().await?.as_slice() {
                    [] => Ok(()),
                    some => bail!("{} listens on {}", self.0.name, some.join(", ")),
                }
            })
            .await
    }

    /// What its daemon says it listens on (`Net`).
    async fn listening(&self) -> Result<Vec<String>> {
        Ok(self.net_status().await?.listening)
    }

    /// What its daemon says of its network (`yori net`): where it listens,
    /// whom it holds connections from, and what of its settings it ignored.
    pub async fn net_status(&self) -> Result<yori_proto::NetStatus> {
        let harness = self.connect("harness", Role::Owner).await?;
        let reply = harness.request(|id| ClientMsg::Net { id }, CHECK_TIMEOUT).await?;
        harness.close();
        match reply {
            Some(Reply::Answer(answer)) => match *answer {
                yori_proto::ServerMsg::Net { net, .. } => Ok(net),
                other => bail!("{} answered Net with {other:?}", self.0.name),
            },
            Some(Reply::Error(e)) => bail!("{} refused Net: {e}", self.0.name),
            _ => bail!("{} didn't answer Net within {}", self.0.name, client::secs(CHECK_TIMEOUT)),
        }
    }

    /// The run fails if its daemon says it listens on anything but
    /// loopback, or is up and doesn't say: asked after every
    /// start of a daemon (the first, a restart, a start after a crash or a
    /// reboot, one `yori restart` started) and when the machine stops.
    pub(crate) async fn listened_only_on_loopback(&self) -> Result<()> {
        if !self.is_up() {
            return Ok(());
        }
        let listening = self
            .listening()
            .await
            .with_context(|| format!("{}'s daemon is up but didn't say where it listens", self.0.name))?;
        listening_on(&self.0.name, &listening).map(|_| ())
    }
}

/// The one address a daemon listens on for other machines, from what
/// `Net` says (`127.0.0.1:40123`), or none. Anything but loopback fails
/// the run.
/// Every UDP socket process `pid` holds is bound to loopback, as the OS
/// says (`/proc/<pid>/fd` and `/proc/net/udp`, `udp6`): the run fails
/// otherwise. An in-process machine's process is the harness's own, whose
/// every socket (the shim's, the dialers') is on loopback too. A `yori
/// daemon` makes itself undumpable (it holds the machine's key), so its
/// file table can't be read by its own user: then every UDP socket on the
/// port it said it listens on is checked instead (`port`). Linux only:
/// elsewhere `Net` is what is checked.
pub(super) fn sockets_only_on_loopback(machine: &str, pid: u32, port: u16) -> Result<()> {
    if !cfg!(target_os = "linux") {
        return Ok(());
    }
    let held = match udp_sockets_of(pid) {
        Ok(held) => held,
        Err(e)
            if e.downcast_ref::<std::io::Error>().map(|e| e.kind()) == Some(std::io::ErrorKind::PermissionDenied) =>
        {
            udp_sockets_on(port)
        }
        Err(e) => return Err(e),
    };
    for at in held {
        if !at.ip().is_loopback() {
            bail!(
                "{machine}'s daemon (pid {pid}) holds a UDP socket on {at}: a scenario's daemons listen on loopback \
                 only, never a real network"
            );
        }
    }
    Ok(())
}

/// Every UDP socket on this host bound to `port`, by its local address.
pub(super) fn udp_sockets_on(port: u16) -> Vec<SocketAddr> {
    udp_table(|_| true).into_iter().filter(|a| a.port() == port).collect()
}

/// The local addresses of the UDP sockets in `/proc/net/udp` and `udp6`
/// whose inode `wanted` takes.
fn udp_table(wanted: impl Fn(&str) -> bool) -> Vec<SocketAddr> {
    let mut found = Vec::new();
    for (table, v6) in [("/proc/net/udp", false), ("/proc/net/udp6", true)] {
        let Ok(text) = std::fs::read_to_string(table) else { continue };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() > 9 && wanted(fields[9]) {
                found.extend(proc_address(fields[1], v6));
            }
        }
    }
    found
}

/// The local addresses of the UDP sockets process `pid` holds.
pub(super) fn udp_sockets_of(pid: u32) -> Result<Vec<SocketAddr>> {
    let mut inodes = std::collections::BTreeSet::new();
    let fds = std::fs::read_dir(format!("/proc/{pid}/fd")).map_err(anyhow::Error::from)?;
    for fd in fds.flatten() {
        if let Ok(target) = std::fs::read_link(fd.path())
            && let Some(inode) = target.to_str().and_then(|t| t.strip_prefix("socket:[")?.strip_suffix(']'))
        {
            inodes.insert(inode.to_string());
        }
    }
    Ok(udp_table(|inode| inodes.contains(inode)))
}

/// Every TCP socket on this host listening at `port`, by its local
/// address, as `/proc/net/tcp` and `tcp6` say. Linux only: none elsewhere.
pub(crate) fn tcp_listening_on(port: u16) -> Vec<SocketAddr> {
    /// A listening socket's state in the table.
    const LISTEN: &str = "0A";
    let mut found = Vec::new();
    for (table, v6) in [("/proc/net/tcp", false), ("/proc/net/tcp6", true)] {
        let Ok(text) = std::fs::read_to_string(table) else { continue };
        for line in text.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() > 3 && fields[3] == LISTEN {
                found.extend(proc_address(fields[1], v6).filter(|at| at.port() == port));
            }
        }
    }
    found
}

/// An address as `/proc/net/udp` prints it: hex words of the address, each
/// in this machine's byte order, a colon, the port in hex.
pub(super) fn proc_address(text: &str, v6: bool) -> Option<SocketAddr> {
    let (ip, port) = text.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let mut bytes = Vec::with_capacity(16);
    for i in (0..ip.len()).step_by(8) {
        bytes.extend(u32::from_str_radix(ip.get(i..i + 8)?, 16).ok()?.to_ne_bytes());
    }
    let ip: std::net::IpAddr = match (v6, bytes.len()) {
        (false, 4) => <[u8; 4]>::try_from(bytes).ok()?.into(),
        (true, 16) => <[u8; 16]>::try_from(bytes).ok()?.into(),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port))
}

pub(super) fn listening_on(machine: &str, listening: &[String]) -> Result<Option<SocketAddr>> {
    let mut found = None;
    for text in listening {
        let Ok(at) = text.parse::<SocketAddr>() else {
            bail!(
                "{machine}'s daemon says it listens on {text:?}, which isn't an address and port the harness can read"
            );
        };
        if !at.ip().is_loopback() {
            bail!(
                "{machine}'s daemon listens on {at}: a scenario's daemons listen on loopback only, never a real \
                 network"
            );
        }
        found.get_or_insert(at);
    }
    Ok(found)
}
