//! `yori pair --nearby`: the machines announcing themselves on the LAN,
//! listed, and the one the person picks, by its number or name.

use super::Typed;
use crate::Conn;
use anyhow::{Result, bail};
use yori_proto::{ClientMsg, NearbyMachine, ServerMsg};

/// The machines announcing on the LAN, one picked.
pub(super) async fn pick(conn: &mut Conn, lines: &mut Typed) -> Result<NearbyMachine> {
    println!("looking for machines nearby…");
    let ServerMsg::Nearby { machines, .. } = conn.request(|id| ClientMsg::Nearby { id }).await? else {
        bail!("the daemon didn't say which machines are nearby")
    };
    let machines: Vec<NearbyMachine> = machines.into_iter().filter(|m| !m.addresses.is_empty()).collect();
    if machines.is_empty() {
        bail!(
            "no machine nearby is announcing itself (one announces only while it listens: run `yori pair` on it to \
             open a pairing window)"
        );
    }
    for (n, m) in machines.iter().enumerate() {
        let name = yori_net::name::peer_text(&m.name);
        println!("{:>3}  {name}\t{}\t{}", n + 1, m.fingerprint, yori_net::name::peer_text(&m.addresses.join(", ")));
    }
    lines.ask("Pair with which? (its number or name) ");
    let Some(line) = lines.answer().await else { bail!("nothing was picked: nothing was paired") };
    let line = line.trim();
    let picked = match line.parse::<usize>() {
        Ok(n) if (1..=machines.len()).contains(&n) => Some(&machines[n - 1]),
        Ok(_) => None,
        Err(_) => {
            let named: Vec<&NearbyMachine> = machines.iter().filter(|m| m.name == line).collect();
            match named.as_slice() {
                [one] => Some(*one),
                [] => None,
                _ => bail!("more than one machine nearby is called {line:?}: pick it by its number"),
            }
        }
    };
    match picked {
        Some(m) => Ok(m.clone()),
        None => bail!("{line:?} isn't one of the machines listed: nothing was paired"),
    }
}
