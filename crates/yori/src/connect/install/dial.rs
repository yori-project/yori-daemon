//! The last step: dialing the server over QUIC as `yori machines` checks
//! one, and saying how that went.

use super::super::Reached;
use super::super::asking::stoppable;
use super::super::events::{Finished, Step};
use super::Joined;
use super::plan::Plan;
use anyhow::Result;
use std::time::Duration;
use yori_net::PublicKey;
use yori_net::name::shown_lines as shown;
use yori_net::quic::{ALPN, Timers};
use yori_net::tls::Expect;

/// Dial the server this home now dials, say how that went, and what the
/// run comes to: a server that doesn't answer is a warning, never a
/// failure, as Yori is on it by now.
pub(super) async fn dialed(run: &Reached<'_>, joined: Joined, plan: &Plan) -> Result<Finished> {
    let (dest, word) = (run.dest(), plan.word());
    let Joined { machine, key, port } = joined;
    let name = shown(&machine.name);
    let fingerprint = key.fingerprint().short();
    run.events.begin(Step::Dial, None);
    let dialed = stoppable(run.events, async { Ok(dial(&machine.name, &machine.addresses, key).await) })
        .await
        .map_err(|e| e.context(format!("Yori is {word} on {dest}")))?;
    let (line, rtt_ms) = match dialed {
        Ok(rtt) => (
            format!("{word} and connected: {name} ({fingerprint}), direct, {}", crate::trust::round_trip(rtt)),
            Some(rtt as f64 / 1000.0),
        ),
        Err(why) => (
            format!(
                "{word}, but UDP port {port} on {name} isn't reachable from here ({}): open it in the server's firewall",
                shown(&why)
            ),
            None,
        ),
    };
    println!("{line}");
    run.events.did(Step::Dial, Some(&line));
    let warning = rtt_ms.is_none().then_some(line);
    Ok(Finished { result: plan.result(), name, fingerprint: Some(fingerprint.to_string()), rtt_ms, warning })
}

/// How long the last step waits for the server to answer over QUIC: 3 s
/// (`dial_wait` in [`yori_proto::timers`]).
fn dial_wait() -> Duration {
    yori_proto::timers::get().dial_wait
}

/// Dial the server as `yori machines` checks one: its round trip in µs.
async fn dial(name: &str, addresses: &[String], key: PublicKey) -> std::result::Result<u64, String> {
    // A dial at the machine's addresses: no place at a relay to say or hear anything.
    let no_place = yori_client::Dials::default();
    let dialer =
        crate::machines::dialer(Timers::default(), &no_place).map_err(|e| format!("{e:#}"))?.patience(dial_wait());
    match tokio::time::timeout(dial_wait(), dialer.dial(name, addresses, Expect::Key(key), ALPN)).await {
        Ok(Ok(link)) => {
            let rtt = u64::try_from(link.rtt().as_micros()).unwrap_or(u64::MAX);
            link.close();
            Ok(rtt)
        }
        Ok(Err(e)) => Err(e.to_string()),
        Err(_) => Err(format!("no answer within {} s", dial_wait().as_secs())),
    }
}
