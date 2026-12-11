//! `yori machines`: each machine this home dials, checked by dialing it
//! unless asked not to, and what is said of it.

use super::dial::{dialer, telling};
use super::{machines, relay, shown_ssh};
use crate::Conn;
use anyhow::{Context as _, Result};
use std::time::Duration;
use yori_client::Dials;
use yori_net::PublicKey;
use yori_net::quic::{ALPN, Connection, Dialer, Ended, Timers, Via};
use yori_proto::{ClientMsg, Gives, MachineInfo, ServerMsg};
use yori_relay_client::Dialed;

/// How long `yori machines` waits for each machine to answer: 3 s (`check_wait`
/// in [`yori_proto::timers`]).
fn check_wait() -> Duration {
    yori_proto::timers::get().check_wait
}

/// The role a machine gives this home in each session it lists.
type Roles = Vec<(u64, yori_proto::Role)>;

/// How a machine answered `yori machines`'s check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Check {
    /// Not checked (`--no-check`).
    Not,
    /// It let this home in: its round trip, in microseconds, how the
    /// dial reached it, and the role it gives this home in
    /// each session it lists now (from protocol 20): what
    /// this home recorded at joining may be older.
    Online(u64, Via, Option<Roles>),
    /// It refused this home's key, saying why: now, or (`told`) when it was
    /// last reached, as this home kept.
    Refused { why: String, told: bool },
    /// Dialing it failed, and why.
    Offline(String),
}

/// Dial `m`, `within` ([`check_wait`]), and say hello there: a machine
/// that no longer trusts this home's key completes the handshake and
/// refuses it only then, so the handshake alone would make it look online.
/// One that answers otherwise is online, as before.
pub(super) async fn check(dialer: Dialer, m: MachineInfo, within: Duration) -> Check {
    // Not reached now: if it refused this home when it was last reached,
    // that is all that is known of it, never "offline".
    let unreached = |why: String| match &m.refused {
        Some(r) => Check::Refused { why: r.why.clone(), told: true },
        None => Check::Offline(why),
    };
    let started = tokio::time::Instant::now();
    let dialed = match Dialed::of(&m) {
        Ok(dialed) => dialed,
        // Said as the client crate says a daemon it can't reach.
        Err(e) => return Check::Offline(yori_client::Error::NoDaemon(format!("{e:#}")).to_string()),
    };
    let link = match tokio::time::timeout(within, dialed.dial(&dialer, ALPN)).await {
        Ok(Ok(link)) => link,
        Ok(Err(e)) => return unreached(e.to_string()),
        Err(_) => return unreached(format!("no answer within {} s", within.as_secs_f32())),
    };
    let (rtt, via) = (u64::try_from(link.rtt().as_micros()).unwrap_or(u64::MAX), link.via());
    let left = within.saturating_sub(started.elapsed()).max(Duration::from_secs(1));
    let (refused, roles) = answer(&link, left).await;
    link.close();
    match refused {
        Some(why) => Check::Refused { why, told: false },
        None => Check::Online(rtt, via, roles),
    }
}

/// How a machine dialed on `link` answers the hello, within `left`: its
/// refusal, or the roles it gives this home now where it says them.
async fn answer(link: &Connection, left: Duration) -> (Option<String>, Option<Roles>) {
    // Refused before anything is read, the reason with the close.
    let hello = roles_now(link);
    match tokio::time::timeout(left, hello).await {
        Ok(Ok(roles)) => (None, roles),
        _ => match tokio::time::timeout(Duration::from_secs(1), link.closed()).await {
            Ok(Ended::Refused(why)) => (Some(why), None),
            _ => (None, None),
        },
    }
}

/// Say hello on a new stream of `link`: the roles the machine gives this
/// home now, where it says them.
async fn roles_now(link: &Connection) -> Result<Option<Roles>> {
    let major = link.major().context("it agreed on no protocol major")?;
    let (send, recv) = link.open_stream().await?;
    match crate::hello_over(Box::new(recv), Box::new(send), major).await {
        // Another version's daemon, which answered: reached all the same.
        Err(e) if crate::speaks(&e).is_some() => Ok(None),
        Err(e) => Err(e),
        // The roles it gives this home now.
        Ok(mut conn) => {
            let listed = conn.request(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
            Ok(match listed {
                Ok(ServerMsg::Snapshot { sessions, .. }) => {
                    Some(sessions.iter().filter_map(|s| s.role.map(|r| (s.id, r))).collect())
                }
                _ => None,
            })
        }
    }
}

/// `yori machines`: each machine this home dials, what it gives this home
/// there, and (unless `no_check`) whether it answers now, within 3 s. A
/// machine that refused this home's key, now or when it was last reached
/// (as this home keeps it), says so, never "offline".
pub async fn list(mut conn: Conn, json: bool, no_check: bool, dials: &Dials) -> Result<()> {
    let all = machines(&mut conn).await?;
    let checks = check_all(&all, no_check, dials).await?;
    let reached = tell_found(&mut conn, &all, &checks).await;
    let seen = seen_now(&mut conn, &all, reached).await;
    if json {
        print_json(&all, &checks, &seen);
        return Ok(());
    }
    print_rows(&all, &checks, &seen);
    crate::direct_paths::say_if_off(&mut conn).await
}

/// Each machine's check: dialed now, or with `no_check` what this home
/// keeps of it.
async fn check_all(all: &[MachineInfo], no_check: bool, dials: &Dials) -> Result<Vec<Check>> {
    let checks: Vec<Check> = if no_check {
        all.iter()
            .map(|m| match &m.refused {
                Some(r) => Check::Refused { why: r.why.clone(), told: true },
                None => Check::Not,
            })
            .collect()
    } else {
        let dialer = dialer(Timers::default(), dials)?.patience(check_wait());
        futures_util::future::join_all(all.iter().map(|m| check(dialer.clone(), m.clone(), check_wait()))).await
    };
    Ok(checks)
}

/// Tell this home's daemon what the checks found out; whether any machine
/// let this home in.
async fn tell_found(conn: &mut Conn, all: &[MachineInfo], checks: &[Check]) -> bool {
    // What this check found out is kept for every client of this home:
    // a refusal, and each machine that let this home in, as reached now.
    let mut reached = false;
    for (m, c) in all.iter().zip(checks) {
        let tell = match c {
            Check::Online(..) => Some(None),
            Check::Refused { why, told: false } => Some(Some(why.clone())),
            _ => None,
        };
        if let Some(refused) = tell {
            reached |= refused.is_none();
            let tell = telling(m.key, refused);
            let _ = conn.request(tell).await;
        }
    }
    reached
}

/// Each machine's `seen_ago`, read again once the check told this home's
/// daemon that any was `reached`.
async fn seen_now(conn: &mut Conn, all: &[MachineInfo], reached: bool) -> Vec<Option<u64>> {
    // When each was last reached, as this home's daemon keeps it now
    // (`None` from a daemon before protocol 28): read again once this
    // check told it of any, so what is said is what it keeps.
    match reached {
        true => match machines(conn).await {
            Ok(again) => all.iter().map(|m| again.iter().find(|a| a.key == m.key).and_then(|a| a.seen_ago)).collect(),
            Err(_) => all.iter().map(|m| m.seen_ago).collect(),
        },
        false => all.iter().map(|m| m.seen_ago).collect(),
    }
}

/// `yori machines --json`'s one array.
fn print_json(all: &[MachineInfo], checks: &[Check], seen: &[Option<u64>]) {
    let list: Vec<serde_json::Value> = all
        .iter()
        .zip(checks)
        .zip(seen)
        .map(|((m, c), seen)| {
            serde_json::json!({
                "name": m.name,
                "fingerprint": m.fingerprint.hex(),
                "key": PublicKey::from_bytes(m.key).map(|k| k.to_string()).unwrap_or_default(),
                "addresses": m.addresses,
                "gives": gives_json(&now_gives(&m.gives, c)),
                "online": match c { Check::Not => None, c => Some(matches!(c, Check::Online(..))) },
                "rtt_us": match c { Check::Online(rtt, ..) => Some(*rtt), _ => None },
                "path": match c { Check::Online(_, via, _) => Some(path_json(*via)), _ => None },
                "refused": match c { Check::Refused { why, .. } => Some(why), _ => None },
                "ssh": m.ssh.as_ref().map(|s| serde_json::json!({"address": s.address, "port": s.port})),
                "why": match c { Check::Offline(why) | Check::Refused { why, .. } => Some(why), _ => None },
                "seen_ago_s": seen,
                "relay": relay::as_json(m.relay.as_ref()),
            })
        })
        .collect();
    println!("{}", serde_json::Value::Array(list));
}

/// `yori machines`'s lines, one for each machine in `all`.
fn print_rows(all: &[MachineInfo], checks: &[Check], seen: &[Option<u64>]) {
    if all.is_empty() {
        println!("this home dials no machines yet");
    }
    for ((m, c), seen) in all.iter().zip(checks).zip(seen) {
        println!("{}", row(m, c, *seen));
    }
}

/// One machine's line in `yori machines`: its name, fingerprint,
/// addresses, what it gives, its SSH address, its relay and how it
/// answered.
fn row(m: &MachineInfo, c: &Check, seen: Option<u64>) -> String {
    let columns = [
        m.name.clone(),
        m.fingerprint.to_string(),
        m.addresses.join(", "),
        gives_words(&now_gives(&m.gives, c)),
        ssh_words(m.ssh.as_ref()),
        relay::words(m.relay.as_ref()),
        state(c, seen),
    ];
    columns.join("\t")
}

/// The SSH address column of `yori machines`.
pub(super) fn ssh_words(ssh: Option<&yori_proto::SshAddress>) -> String {
    match ssh {
        Some(s) => format!("ssh {}", shown_ssh(s)),
        None => "no ssh address".into(),
    }
}

/// The state column of `yori machines`: for one not reached now, when it
/// last was, as this home's daemon keeps it (`seen`, seconds ago by its
/// clock), in the app's words: `offline · seen 2 days ago: …`.
pub(super) fn state(c: &Check, seen: Option<u64>) -> String {
    let seen = seen.map(|ago| format!(" · {}", yori_client::seen_words(Duration::from_secs(ago)))).unwrap_or_default();
    match c {
        Check::Not => format!("not checked{seen}"),
        Check::Online(rtt, Via::Direct, _) => format!("online (direct, {})", crate::trust::round_trip(*rtt)),
        Check::Online(rtt, Via::Relayed, _) => {
            format!("online (through its relay, {})", crate::trust::round_trip(*rtt))
        }
        Check::Refused { why, told: false } => format!("doesn't trust this machine: it said {why:?}"),
        Check::Refused { why, told: true } => {
            format!("doesn't trust this machine: it said {why:?} when it was last reached")
        }
        Check::Offline(why) => format!("offline{seen}: {why}"),
    }
}

/// How a dial reached a machine, as `yori machines --json` writes it.
pub(super) fn path_json(via: Via) -> &'static str {
    match via {
        Via::Direct => "direct",
        Via::Relayed => "relayed",
    }
}

/// What `m` gives this home: as recorded, each session's role as the
/// machine said it just now where it did (a role changed since this home
/// joined).
fn now_gives(g: &Gives, c: &Check) -> Gives {
    match (g, c) {
        (Gives::Sessions(given), Check::Online(_, _, Some(roles))) => Gives::Sessions(
            given
                .iter()
                .map(|s| {
                    let role = roles.iter().find(|(id, _)| *id == s.session).map_or(s.role, |(_, r)| *r);
                    yori_proto::MemberSession { role, ..s.clone() }
                })
                .collect(),
        ),
        _ => g.clone(),
    }
}

fn gives_words(g: &Gives) -> String {
    match g {
        Gives::Owner => "owner of that machine".into(),
        Gives::Sessions(s) => {
            let each: Vec<String> = s
                .iter()
                .map(|s| {
                    format!(
                        "{} in {}",
                        crate::role_word(s.role),
                        s.name.clone().unwrap_or_else(|| yori_proto::id_address(s.session))
                    )
                })
                .collect();
            each.join(", ")
        }
    }
}

fn gives_json(g: &Gives) -> serde_json::Value {
    match g {
        Gives::Owner => serde_json::json!("owner"),
        Gives::Sessions(s) => serde_json::json!(
            s.iter()
                .map(|s| serde_json::json!({
                    "session": yori_proto::id_address(s.session),
                    "name": s.name,
                    "role": crate::role_word(s.role),
                }))
                .collect::<Vec<_>>()
        ),
    }
}
