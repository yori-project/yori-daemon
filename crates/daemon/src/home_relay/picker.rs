//! Probing Yori's hosted regional relays in parallel and tracking the closest
//! reachable one across network changes.

use super::select::{self, Measured};
use crate::settings::HomeRelay;
use crate::{Daemon, TaskGuard, log};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::sync::watch;
use yori_net::relay::RelayAddress;
use yori_relay_client::{RelayAt, Transport, probe_rtt};

/// Maximum wait for each regional probe (covers 1 s UDP patience + TCP fallback).
const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// Settle delay after an OS network change before re-probing regions.
const NETWORK_SETTLE: Duration = Duration::from_secs(2);

/// Backoff schedule when booting offline with no reachable hosted region yet.
const OFFLINE_RETRIES: &[Duration] = &[Duration::from_secs(10), Duration::from_secs(30), Duration::from_secs(60)];

/// Spawn the background region picker whenever hosted relay candidates exist.
/// It stays dormant while `network.relay` is set to a custom relay or `"off"`,
/// and probes immediately if an owner resets `network.relay` to the default.
pub(crate) fn spawn(daemon: &Arc<Daemon>) -> Option<TaskGuard> {
    if daemon.config.hosted_relays.is_empty() {
        return None;
    }
    let me = Arc::downgrade(daemon);
    Some(TaskGuard::spawn(async move { run(me).await }))
}

async fn run(me: Weak<Daemon>) {
    let (mut setting, mut changes) = {
        let Some(daemon) = me.upgrade() else { return };
        (daemon.home_relay_setting.subscribe(), daemon.config.networks.as_ref().map(|n| n.watch_changes()))
    };
    let mut offline_attempt = 0usize;

    loop {
        if !wait_until_hosted(&mut setting).await {
            return;
        }
        let picked = pick_once(&me).await;
        if picked.is_none() && me.upgrade().is_none() {
            return;
        }
        let has_selection = picked.flatten().is_some();
        if has_selection {
            offline_attempt = 0;
        }
        if !wait_next_probe(&mut setting, &mut changes, has_selection, &mut offline_attempt).await {
            return;
        }
    }
}

/// Wait until the machine's `network.relay` setting is `HomeRelay::Unnamed`.
/// Returns `false` if the daemon has shut down.
async fn wait_until_hosted(setting: &mut watch::Receiver<HomeRelay>) -> bool {
    loop {
        if *setting.borrow_and_update() == HomeRelay::Unnamed {
            return true;
        }
        if setting.changed().await.is_err() {
            return false;
        }
    }
}

/// Wait for the next trigger to re-probe: a setting change, an OS network
/// change, or an offline retry timer. Returns `false` if the daemon shut down.
async fn wait_next_probe(
    setting: &mut watch::Receiver<HomeRelay>,
    changes: &mut Option<yori_net::relay::NetworkChanges>,
    has_selection: bool,
    offline_attempt: &mut usize,
) -> bool {
    match (changes.as_mut(), has_selection) {
        (Some(net), true) => tokio::select! {
            r = setting.changed() => r.is_ok(),
            r = wait_for_settled_change(net) => r.is_ok(),
        },
        (Some(net), false) => {
            let retry = next_offline_retry(offline_attempt);
            tokio::select! {
                r = setting.changed() => r.is_ok(),
                _ = tokio::time::sleep(retry) => true,
                r = wait_for_settled_change(net) => r.is_ok(),
            }
        }
        (None, true) => setting.changed().await.is_ok(),
        (None, false) => {
            let retry = next_offline_retry(offline_attempt);
            tokio::select! {
                r = setting.changed() => r.is_ok(),
                _ = tokio::time::sleep(retry) => true,
            }
        }
    }
}

fn next_offline_retry(attempt: &mut usize) -> Duration {
    let retry = OFFLINE_RETRIES[(*attempt).min(OFFLINE_RETRIES.len() - 1)];
    *attempt = attempt.saturating_add(1);
    retry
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
