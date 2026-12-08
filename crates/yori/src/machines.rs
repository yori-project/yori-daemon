//! Other machines: `--on <machine>` on the commands that
//! name a session, a terminal or a file, and `yori machines`,
//! the machines this home dials.
//!
//! The CLI dials another machine itself, with this home's device key,
//! at the addresses its own daemon keeps for it in `trust.json`, by the key
//! it keeps: an address that answers with another key is refused. The
//! other machine's daemon decides everything by the key it proved (D3);
//! the connection then carries exactly what the local socket carries.

pub mod command;
mod dial;
mod list;
pub(crate) mod relay;
pub mod remove;

use crate::Conn;
use anyhow::{Result, bail};
use dial::dial;
pub(crate) use dial::dialer;
pub use list::list;
use std::time::Duration;
use yori_client::Dials;
use yori_net::PublicKey;
use yori_net::quic::Timers;
use yori_proto::{ClientMsg, Gives, MachineInfo, ServerMsg};

/// How long exiting waits for each connection's close to go out.
const CLOSE_WAIT: Duration = Duration::from_millis(200);

/// The connections to other machines this process opened: closed before
/// it exits ([`close_all`]), so the other machine is told at once rather
/// than at its idle timeout.
static OPEN: std::sync::Mutex<Vec<yori_net::quic::Closer>> = std::sync::Mutex::new(Vec::new());

/// Close every connection to another machine, and wait (briefly) until
/// each other machine is told; then give every place `dials` have at a
/// relay up, and wait for each relay to have read it.
pub async fn close_all(dials: &Dials) {
    let open = std::mem::take(&mut *OPEN.lock().unwrap());
    futures_util::future::join_all(open.iter().map(|c| c.close(CLOSE_WAIT))).await;
    dials.leave_relays().await;
}

/// Which machine a command is for.
#[derive(Clone, Debug)]
// One is made for a command and never kept in number: boxing the machine
// would only add a step to every use.
#[allow(clippy::large_enum_variant)]
pub enum Target {
    /// This one, through its socket.
    Here,
    /// Another, over QUIC (boxed: a machine's record is large beside
    /// nothing).
    On(Box<MachineInfo>),
}

impl Target {
    /// `--on`'s machine, as this home's daemon knows it, or this one.
    pub async fn of(on: Option<&str>) -> Result<Target> {
        let Some(who) = on else { return Ok(Target::Here) };
        let mut local = crate::connect().await?;
        let all = machines(&mut local).await?;
        Ok(Target::On(Box::new(pick(&all, who)?.clone())))
    }

    /// A connection to its daemon, said hello on, another machine's
    /// dialed with `dials`.
    pub async fn connect(&self, dials: &Dials) -> Result<Conn> {
        match self {
            Target::Here => crate::connect().await,
            Target::On(m) => dial(m, Timers::default(), dials).await,
        }
    }

    /// Another machine's name, if it is one: what messages call it.
    pub fn name(&self) -> Option<&str> {
        match self {
            Target::Here => None,
            Target::On(m) => Some(&m.name),
        }
    }

    /// It is another machine.
    pub fn is_remote(&self) -> bool {
        matches!(self, Target::On(_))
    }
}

/// The machines this home dials, as its daemon keeps them.
pub async fn machines(conn: &mut Conn) -> Result<Vec<MachineInfo>> {
    match conn.request(|id| ClientMsg::Machines { id }).await? {
        ServerMsg::Machines { machines, .. } => Ok(machines),
        other => bail!("unexpected reply {other:?}"),
    }
}

/// The machine `who` names among `all`: its name, its key, or a unique
/// prefix of at least 8 hex digits of its fingerprint. Anything else is
/// refused, listing the machines there are ("unknown input never falls
/// back to the current thing").
pub fn pick<'a>(all: &'a [MachineInfo], who: &str) -> Result<&'a MachineInfo> {
    if let Some(m) = all.iter().find(|m| m.name == who) {
        return Ok(m);
    }
    if let Ok(key) = PublicKey::parse(who)
        && let Some(m) = all.iter().find(|m| m.key == *key.as_bytes())
    {
        return Ok(m);
    }
    let known = || match all {
        [] => "this home dials no machines yet: `yori machines add`".to_string(),
        all => format!(
            "the machines this home dials: {}",
            all.iter().map(|m| m.name.as_str()).collect::<Vec<_>>().join(", ")
        ),
    };
    let digits: String = who.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    if digits.len() >= 8 && digits.len() <= 16 && digits.chars().all(|c| c.is_ascii_hexdigit()) {
        let found: Vec<&MachineInfo> = all.iter().filter(|m| m.fingerprint.hex().starts_with(&digits)).collect();
        match found.as_slice() {
            [one] => return Ok(one),
            [] => {}
            many => {
                let names: Vec<String> =
                    many.iter().map(|m| format!("{} ({})", m.name, m.fingerprint.short())).collect();
                bail!("{digits} is the start of more than one fingerprint: {}; give more digits", names.join(", "))
            }
        }
    }
    bail!("no machine is called {who:?} ({})", known())
}

/// An SSH address as it is said: `alice@build`, `alice@build, port 2222`.
pub(crate) fn shown_ssh(s: &yori_proto::SshAddress) -> String {
    match s.port {
        Some(port) => format!("{}, port {port}", s.address),
        None => s.address.clone(),
    }
}

/// `yori machines ssh`: give `who` the SSH address `ssh`, or with `None`
/// take it away. Only on this machine.
pub async fn ssh(mut conn: Conn, who: String, ssh: Option<yori_proto::SshAddress>) -> Result<()> {
    conn.request(|id| ClientMsg::MachineSsh { id, who: who.clone(), ssh: ssh.clone() }).await?;
    match &ssh {
        Some(s) => println!("this home opens {who} in an editor over ssh as {} from now on", shown_ssh(s)),
        None => println!("{who} has no SSH address here now"),
    }
    Ok(())
}

/// `yori machines add`: dial `key` as `name` at `addresses` from now on:
/// a machine that already trusts this one (`yori trust add` there). Only
/// on this machine.
pub async fn add(mut conn: Conn, name: String, addresses: Vec<String>, key: String) -> Result<()> {
    let key = PublicKey::parse(&key)?;
    let reply = conn
        .request(|id| ClientMsg::MachineAdd {
            id,
            key: *key.as_bytes(),
            name: name.clone(),
            addresses: addresses.clone(),
            gives: Gives::Owner,
            let_in_by: None,
        })
        .await?;
    let ServerMsg::MachineAdded { machine, .. } = reply else { bail!("unexpected reply {reply:?}") };
    println!("this home dials {} ({}) at {}", machine.name, machine.fingerprint.short(), machine.addresses.join(", "));
    Ok(())
}

/// `yori machines name`.
pub async fn rename(mut conn: Conn, who: String, name: String) -> Result<()> {
    conn.request(|id| ClientMsg::MachineName { id, who: who.clone(), name: name.clone() }).await?;
    println!("{who} is called {name} here now");
    Ok(())
}

#[cfg(test)]
mod tests;
