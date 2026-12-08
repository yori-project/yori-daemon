//! Relays at the command line: whether this home dials
//! a machine through its home relay, as `yori machines` lists it; `yori
//! machines relay <machine> on|off`, which changes it at both ends
//! through the client crate, as the app does; and the check every relay
//! ask of the command line's own makes first.

use super::Target;
use crate::Conn;
use anyhow::{Result, bail};
use yori_proto::relay::{MachineRelay, NoRelay};

/// What a home keeps of a machine's relay: its relay, or why it has none, or
/// nothing told.
type Told<'a> = Option<&'a Result<MachineRelay, NoRelay>>;

/// The relay column of `yori machines`.
pub(super) fn words(relay: Told) -> String {
    match relay {
        Some(Ok(relay)) if relay.on => format!("relay {}", relay.relay),
        Some(Ok(relay)) => format!("relay off ({})", relay.relay),
        Some(Err(NoRelay::Off)) => "no relay (off there)".into(),
        Some(Err(NoRelay::Unnamed)) => "no relay (none set there)".into(),
        None => "no relay".into(),
    }
}

/// A machine's relay in `yori machines --json`: its relay, or why none
/// (`{"none": "off" | "unnamed"}`).
pub(super) fn as_json(relay: Told) -> Option<serde_json::Value> {
    relay.map(|told| match told {
        Ok(relay) => serde_json::json!({"relay": relay.relay, "on": relay.on}),
        Err(why) => serde_json::json!({ "none": why }),
    })
}

/// `yori machines relay <who> on|off`: [`yori_client::Client::set_relay`]
/// on a client of the machine, which asks it to let this home in through
/// its home relay (or no longer), and then has this home's daemon dial
/// it through that relay (or only at its addresses).
pub(super) async fn set(mut here: Conn, who: &str, on: bool, dials: &yori_client::Dials) -> Result<()> {
    let all = super::machines(&mut here).await?;
    let machine = super::pick(&all, who)?.clone();
    let name = machine.name.clone();
    let there = crate::attach::client_of(&Target::On(Box::new(machine)), dials).await?;
    there.set_relay(on).await?;
    match (on, there.home_relay()) {
        (true, Some(Ok(home))) => println!("{name} is dialed through its relay {} as well from now on", home.relay),
        (false, Some(Err(_)) | None) => println!("{name} uses no relay: it is dialed only at its addresses, as it was"),
        _ => println!("{name} is dialed only at its addresses from now on"),
    }
    Ok(())
}

/// Refused, saying so, unless `conn`'s daemon keeps machines' relays
/// (protocol 38): nothing about relays is asked of one that doesn't.
pub(crate) fn knows_relays(conn: &Conn) -> Result<()> {
    if conn.capabilities.iter().any(|have| have == "relay") {
        return Ok(());
    }
    let there = conn.on.clone().unwrap_or_else(|| "this machine".into());
    bail!("{there}'s yori is from before relays: update it (`yori update`) or restart its daemon on this build")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A connection to a daemon that welcomes saying it can do
    /// `capabilities`, on an in-memory connection.
    async fn daemon_saying(capabilities: &[&str]) -> Conn {
        use yori_proto::{Greeting, Role, Welcome};
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let capabilities: Vec<String> = capabilities.iter().map(|c| c.to_string()).collect();
        tokio::spawn(async move {
            let (r, w) = tokio::io::split(theirs);
            let (mut rd, mut wr) = (yori_proto::reader(r), yori_proto::writer(w));
            yori_proto::recv_hello(&mut rd).await.unwrap().unwrap();
            let welcome = Greeting::Welcome(Welcome { client_id: 1, role: Role::Owner, capabilities });
            yori_proto::send_greeting(&mut wr, &welcome).await.unwrap();
        });
        let (r, w) = tokio::io::split(ours);
        crate::hello_over(Box::new(r), Box::new(w)).await.unwrap()
    }

    #[tokio::test]
    async fn nothing_about_relays_is_asked_of_a_daemon_from_before_them() {
        knows_relays(&daemon_saying(&["roles", "relay"]).await).unwrap();
        let mut older = daemon_saying(&["roles"]).await;
        let refused = knows_relays(&older).unwrap_err().to_string();
        assert!(refused.starts_with("this machine's yori is from before relays: update it"), "{refused}");
        older.on = Some("studio".into());
        assert!(knows_relays(&older).unwrap_err().to_string().starts_with("studio's yori is from before relays"));
    }

    #[test]
    fn the_list_says_whether_a_machine_is_dialed_through_its_relay() {
        let relay = |on| MachineRelay { relay: "relay.example.org".into(), on, relay_only: false };
        assert_eq!(words(None), "no relay");
        assert_eq!(words(Some(&Ok(relay(true)))), "relay relay.example.org");
        assert_eq!(words(Some(&Ok(relay(false)))), "relay off (relay.example.org)");
        assert_eq!(words(Some(&Err(NoRelay::Unnamed))), "no relay (none set there)");
        assert_eq!(words(Some(&Err(NoRelay::Off))), "no relay (off there)");
        assert_eq!(as_json(None), None);
        let on = Some(serde_json::json!({"relay": "relay.example.org", "on": true}));
        assert_eq!(as_json(Some(&Ok(relay(true)))), on);
        assert_eq!(as_json(Some(&Err(NoRelay::Unnamed))), Some(serde_json::json!({"none": "unnamed"})));
    }
}
