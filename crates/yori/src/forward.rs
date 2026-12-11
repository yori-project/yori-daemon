//! `yori forward`: open one of a machine's ports on this device's
//! loopback, list the forwards this device's daemon holds, or stop one.
//! The daemon holds each, so it lasts after this returns; it decides and
//! says every refusal.

use crate::Conn;
use anyhow::{Context as _, Result, bail};
use yori_proto::forwards::{ForwardAsk, ForwardInfo, ForwardTold};
use yori_proto::{ClientMsg, ServerMsg};

/// `<machine>:<port>`, as `yori forward` is given it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Forwarded {
    pub(crate) machine: String,
    pub(crate) port: u16,
}

impl std::str::FromStr for Forwarded {
    type Err = String;

    fn from_str(text: &str) -> Result<Forwarded, String> {
        let Some((machine, port)) = text.rsplit_once(':') else {
            return Err(format!("{text:?} isn't <machine>:<port>, as build:3000"));
        };
        match port.parse::<u16>() {
            Ok(port) if port != 0 && !machine.is_empty() => Ok(Forwarded { machine: machine.into(), port }),
            _ => Err(format!("{text:?} isn't <machine>:<port>, as build:3000 (a port is 1 to 65535)")),
        }
    }
}

/// Forward `asked`, listening here at `local` if given: where it listens.
pub(crate) async fn open(mut conn: Conn, asked: Forwarded, local: Option<u16>) -> Result<()> {
    let Forwarded { machine, port } = asked;
    let forward = |id| ForwardAsk::Forward { id, machine, port, local };
    let ServerMsg::Forwarding(ForwardTold::Forwarded { forward, elsewhere, .. }) = ask(&mut conn, forward).await?
    else {
        bail!("the daemon answered something else");
    };
    println!("{}", opened(&forward, elsewhere.as_deref()));
    Ok(())
}

/// What `yori forward` says of the forward it opened, with why it listens
/// at another port than the machine's when the daemon says.
fn opened(forward: &ForwardInfo, elsewhere: Option<&str>) -> String {
    let at = format!("{}:{} is forwarded here at localhost:{}", forward.machine, forward.port, forward.local);
    match elsewhere {
        Some(why) => format!("{at} ({why})"),
        None => at,
    }
}

/// `yori forward --stop`.
pub(crate) async fn stop(mut conn: Conn, asked: Forwarded) -> Result<()> {
    let Forwarded { machine, port } = asked;
    ask(&mut conn, |id| ForwardAsk::StopForward { id, machine: machine.clone(), port }).await?;
    println!("{machine}:{port} is forwarded no more");
    Ok(())
}

/// `yori forward --list [--json]`.
pub(crate) async fn list(mut conn: Conn, json: bool) -> Result<()> {
    let ServerMsg::Forwarding(ForwardTold::Forwards { forwards, .. }) =
        ask(&mut conn, |id| ForwardAsk::Forwards { id }).await?
    else {
        bail!("the daemon answered something else");
    };
    if json {
        let all: Vec<_> = forwards.iter().map(as_json).collect();
        println!("{}", serde_json::to_string_pretty(&all).context("writing JSON")?);
        return Ok(());
    }
    if forwards.is_empty() {
        println!("no forwards");
    }
    for forward in &forwards {
        println!("{}", line(forward));
    }
    Ok(())
}

/// A forward as `yori forward --list` says it.
fn line(forward: &ForwardInfo) -> String {
    let at = format!("{}:{} at localhost:{}", forward.machine, forward.port, forward.local);
    match forward.listening {
        true => at,
        false => format!("{at} (nothing listened there when last tried)"),
    }
}

fn as_json(forward: &ForwardInfo) -> serde_json::Value {
    serde_json::json!({
        "machine": forward.machine,
        "port": forward.port,
        "local": forward.local,
        "listening": forward.listening,
    })
}

async fn ask(conn: &mut Conn, ask: impl FnOnce(u64) -> ForwardAsk) -> Result<ServerMsg> {
    conn.request(|id| ClientMsg::Forwarding(ask(id))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forward(local: u16, listening: bool) -> ForwardInfo {
        ForwardInfo { machine: "build".into(), key: [1; 32], port: 3000, local, listening }
    }

    #[test]
    fn a_forward_is_given_as_machine_and_port() {
        let asked: Forwarded = "build:3000".parse().unwrap();
        assert_eq!(asked, Forwarded { machine: "build".into(), port: 3000 });
        assert_eq!("a:b:22".parse::<Forwarded>().unwrap().machine, "a:b");
        for wrong in ["build", "build:", ":3000", "build:0", "build:65536", "build:x"] {
            assert!(wrong.parse::<Forwarded>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn where_a_forward_listens_is_said_and_why_when_the_daemon_says_it_isnt_the_machines_port() {
        assert_eq!(opened(&forward(3000, true), None), "build:3000 is forwarded here at localhost:3000");
        let taken = "build:3000 is forwarded here at localhost:49152 (port 3000 is taken here: in use)";
        assert_eq!(opened(&forward(49152, true), Some("port 3000 is taken here: in use")), taken);
        assert_eq!(opened(&forward(8080, true), None), "build:3000 is forwarded here at localhost:8080");
        assert_eq!(line(&forward(3000, true)), "build:3000 at localhost:3000");
        let idle = "build:3000 at localhost:3000 (nothing listened there when last tried)";
        assert_eq!(line(&forward(3000, false)), idle);
    }
}
