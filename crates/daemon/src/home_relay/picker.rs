//! Probing Yori's hosted regional relays in parallel and tracking the closest
//! reachable one across network changes.

use super::select::{self, Measured};
use crate::{Daemon, TaskGuard, log};
use std::sync::{Arc, Weak};
use std::time::Duration;
use yori_net::relay::RelayAddress;
use yori_relay_client::{RelayAt, Transport, probe_rtt};

/// Maximum wait for each regional probe (covers 1 s UDP patience + TCP fallback).
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Settle delay after an OS network change before re-probing regions.
const NETWORK_SETTLE: Duration = Duration::from_secs(2);

/// Backoff schedule when booting offline with no reachable hosted region yet.
const OFFLINE_RETRIES: &[Duration] = &[Duration::from_secs(10), Duration::from_secs(30), Duration::from_secs(60)];

/// Spawn the background region picker when the daemon uses Yori's hosted
/// relays and has at least one candidate configured.
pub(crate) fn spawn(daemon: &Arc<Daemon>) -> Option<TaskGuard> {
    if daemon.identity.settings().network.relay != crate::settings::HomeRelay::Unnamed
        || daemon.config.hosted_relays.is_empty()
    {
        return None;
    }
    let me = Arc::downgrade(daemon);
    Some(TaskGuard::spawn(async move { run(me).await }))
}

async fn run(me: Weak<Daemon>) {
    let mut changes = {
        let Some(daemon) = me.upgrade() else { return };
        daemon.config.networks.as_ref().map(|n| n.watch_changes())
    };
    let mut offline_attempt = 0usize;

    loop {
        let picked = pick_once(&me).await;
        if picked.is_none() && me.upgrade().is_none() {
            return;
        }
        let has_selection = picked.flatten().is_some();
        if has_selection {
            offline_attempt = 0;
        }
        match (&mut changes, has_selection) {
            (Some(net), true) => {
                if wait_for_settled_change(net).await.is_err() {
                    return;
                }
            }
            (Some(net), false) => {
                let retry = OFFLINE_RETRIES[offline_attempt.min(OFFLINE_RETRIES.len() - 1)];
                offline_attempt = offline_attempt.saturating_add(1);
                tokio::select! {
                    _ = tokio::time::sleep(retry) => {}
                    r = wait_for_settled_change(net) => if r.is_err() { return },
                }
            }
            (None, true) => return,
            (None, false) => {
                let retry = OFFLINE_RETRIES[offline_attempt.min(OFFLINE_RETRIES.len() - 1)];
                offline_attempt = offline_attempt.saturating_add(1);
                tokio::time::sleep(retry).await;
            }
        }
    }
}

/// Wait for the next OS network change, then drain any rapid burst of interface
/// events while Wi-Fi / routes finish coming up.
async fn wait_for_settled_change(
    net: &mut yori_net::relay::NetworkChanges,
) -> Result<(), tokio::sync::watch::error::RecvError> {
    net.changed().await?;
    let settle = tokio::time::sleep(NETWORK_SETTLE);
    tokio::pin!(settle);
    loop {
        tokio::select! {
            () = &mut settle => return Ok(()),
            r = net.changed() => r?,
        }
    }
}

/// Probe every configured hosted region in parallel, pick the best one with
/// hysteresis, and update the daemon if the selection changed.
/// Returns `None` if the daemon was dropped, otherwise `Some(current_selection)`.
pub(crate) async fn pick_once(me: &Weak<Daemon>) -> Option<Option<RelayAddress>> {
    let (candidates, current, log) = {
        let daemon = me.upgrade()?;
        let candidates = daemon.config.hosted_relays.clone();
        let current = daemon.hosted_relay.borrow().clone();
        (candidates, current, daemon.config.log.clone())
    };
    let measured = probe_all(&candidates, PROBE_TIMEOUT).await;
    if measured.is_empty() {
        log!(log, "yori: no hosted relay answered latency probes ({} regions tried)", candidates.len());
        return Some(current);
    }
    let summary = format_measurements(&measured);
    let chosen = select::choose(current.as_ref(), &measured)?;
    let daemon = me.upgrade()?;
    if current.as_ref() != Some(&chosen) {
        log!(log, "yori: picked hosted relay {} ({summary})", chosen.host);
        daemon.hosted_relay.send_replace(Some(chosen.clone()));
        daemon.trust.changed.send_modify(|n| *n += 1);
    }
    Some(Some(chosen))
}

async fn probe_all(candidates: &[RelayAddress], timeout: Duration) -> Vec<Measured> {
    let probes = candidates.iter().map(|relay| async move {
        let at = RelayAt::of(relay);
        let result = probe_rtt(&at, timeout).await.ok()?;
        Some(Measured { relay: relay.clone(), rtt: result.rtt, transport: result.transport })
    });
    futures_util::future::join_all(probes).await.into_iter().flatten().collect()
}

fn format_measurements(measured: &[Measured]) -> String {
    measured
        .iter()
        .map(|m| {
            let kind = match m.transport {
                Transport::Udp => "UDP",
                Transport::Tcp => "TCP",
            };
            format!("{}: {} ms {kind}", m.relay.host, m.rtt.as_millis())
        })
        .collect::<Vec<_>>()
        .join(", ")
}
