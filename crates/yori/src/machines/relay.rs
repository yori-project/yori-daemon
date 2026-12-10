//! Relays at the command line: whether this home dials
//! a machine through its home relay, as `yori machines` lists it; `yori
//! machines relay <machine> on|off`, which changes it at both ends
//! through the client crate, as the app does.

use super::Target;
use crate::Conn;
use anyhow::Result;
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

#[cfg(test)]
mod tests {
    use super::*;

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
