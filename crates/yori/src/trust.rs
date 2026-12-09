//! `yori key`, `yori net` and `yori trust`: this
//! machine's key, its network, and who may connect to it. The daemon
//! decides and does everything; these ask it, and say what will happen
//! before anything destructive (`--yes` for scripts).

mod remove;

use crate::Conn;
use anyhow::{Result, bail};
pub use remove::remove;
use std::io::{BufRead as _, Write as _};
use yori_net::PublicKey;
use yori_proto::{Added, ClientMsg, KeyInfo, MemberSession, NetStatus, ServerMsg, TrustInfo, TrustedDevice};

/// `yori key`: this machine's name, fingerprint and key; with `new`, a new
/// key in place of the old one, asking first.
pub async fn key(mut conn: Conn, new: bool, yes: bool, json: bool) -> Result<()> {
    if new {
        let old = match conn.request(|id| ClientMsg::Key { id, new: false }).await {
            Ok(ServerMsg::Key { key, .. }) => format!("this machine's key ({})", key.fingerprint),
            // One that can't be read is what --new is for.
            _ => "this machine's key, which can't be read,".to_string(),
        };
        let asked = format!(
            "a new key will replace {old}: every machine that trusts this one must pair with it again, and \
             nothing that was shared from here can be reached with the old key. Make a new key?"
        );
        if !yes && !confirmed(&asked)? {
            bail!("nothing was changed");
        }
    }
    let ServerMsg::Key { key, .. } = conn.request(|id| ClientMsg::Key { id, new }).await? else {
        bail!("the daemon didn't say what this machine's key is")
    };
    print_key(&key, json)
}

fn print_key(key: &KeyInfo, json: bool) -> Result<()> {
    let base32 = PublicKey::from_bytes(key.key)?.to_string();
    if json {
        println!("{}", key_json(key)?);
    } else {
        println!("{}", key.name);
        println!("fingerprint {}", key.fingerprint);
        println!("key         {base32}");
    }
    Ok(())
}

/// `yori key --json`'s one object: this machine's name, fingerprint and
/// key.
fn key_json(key: &KeyInfo) -> Result<serde_json::Value> {
    let base32 = PublicKey::from_bytes(key.key)?.to_string();
    Ok(serde_json::json!({ "name": key.name, "fingerprint": key.fingerprint.hex(), "key": base32 }))
}

/// `yori net`: whether this machine listens, why not, whether direct paths
/// are off, what it couldn't use, and each network connection.
pub async fn net(mut conn: Conn, json: bool) -> Result<()> {
    let ServerMsg::Net { net, .. } = conn.request(|id| ClientMsg::Net { id }).await? else {
        bail!("the daemon didn't say how its network is")
    };
    if json {
        println!("{}", net_json(&net));
        return Ok(());
    }
    print_net(&net);
    Ok(())
}

/// `yori net`'s lines.
fn print_net(net: &NetStatus) {
    match (&net.not_listening, net.listening.as_slice()) {
        (Some(why), _) => println!("not listening: {why}"),
        (None, on) => println!("listening on {}", on.join(", ")),
    }
    if let Some(off) = crate::direct_paths::line(net.direct_paths) {
        println!("{off}");
    }
    if !net.problems.is_empty() {
        println!("couldn't use:");
        for p in &net.problems {
            println!("  {p}");
        }
    }
    if net.connections.is_empty() {
        println!("no network connections");
    }
    for c in &net.connections {
        let grant = if c.owner { "owner of this machine".to_string() } else { roles(&c.sessions) };
        println!("{}\t{}\t{}\t{}\t{grant}", c.name, c.fingerprint, c.address, round_trip(c.rtt_us));
    }
}

/// A round trip as people read it: `0.4 ms`, `23 ms`.
pub fn round_trip(us: u64) -> String {
    if us < 10_000 { format!("{:.1} ms", us as f64 / 1000.0) } else { format!("{} ms", us / 1000) }
}

fn net_json(net: &NetStatus) -> serde_json::Value {
    let connections: Vec<serde_json::Value> = net
        .connections
        .iter()
        .map(|c| {
            serde_json::json!({
                "member": c.member,
                "address": c.address,
                "rtt_us": c.rtt_us,
                "name": c.name,
                "fingerprint": c.fingerprint.hex(),
                "owner": c.owner,
                "sessions": sessions_json(&c.sessions),
            })
        })
        .collect();
    serde_json::json!({
        "listening": net.listening,
        "not_listening": net.not_listening,
        "problems": net.problems,
        "connections": connections,
        "direct_paths": crate::direct_paths::json(net.direct_paths),
    })
}

/// `yori trust ls`: who may connect here.
pub async fn list(mut conn: Conn, json: bool) -> Result<()> {
    let ServerMsg::Trust { trust, .. } = conn.request(|id| ClientMsg::Trust { id }).await? else {
        bail!("the daemon didn't say who may connect")
    };
    if json {
        println!("{}", trust_json(&trust));
        return Ok(());
    }
    let there = conn.on.clone().unwrap_or_else(|| "this machine".into());
    print_trust(&trust, &there);
    Ok(())
}

/// `yori trust ls`'s lines: who may connect to `there`.
fn print_trust(trust: &TrustInfo, there: &str) {
    if trust.devices.is_empty() && trust.members.is_empty() {
        println!("nobody may connect to {there} over the network");
        return;
    }
    if !trust.devices.is_empty() {
        println!("devices (owners of {there}):");
    }
    for d in &trust.devices {
        let how = match d.added {
            Added::Pair => "paired",
            Added::Ssh => "added here",
        };
        let seen = d.last_seen.map_or_else(|| "never connected".to_string(), |s| format!("last seen {}", when(s)));
        println!("  {}\t{}\t{how} {}, {seen}", d.name, d.fingerprint, when(d.since));
    }
    if !trust.members.is_empty() {
        println!("members:");
    }
    for m in &trust.members {
        println!("  {}\t{}\t{}, since {}", m.name, m.fingerprint, roles(&m.sessions), when(m.since));
    }
}

fn trust_json(trust: &TrustInfo) -> serde_json::Value {
    let key = |k: &[u8; 32]| PublicKey::from_bytes(*k).map(|k| k.to_string()).unwrap_or_default();
    let devices: Vec<serde_json::Value> = trust
        .devices
        .iter()
        .map(|d| {
            serde_json::json!({
                "name": d.name,
                "fingerprint": d.fingerprint.hex(),
                "key": key(&d.key),
                "added": match d.added { Added::Pair => "pair", Added::Ssh => "ssh" },
                "since": d.since,
                "last_seen": d.last_seen,
            })
        })
        .collect();
    let members: Vec<serde_json::Value> = trust
        .members
        .iter()
        .map(|m| {
            serde_json::json!({
                "name": m.name,
                "fingerprint": m.fingerprint.hex(),
                "key": key(&m.key),
                "since": m.since,
                "sessions": sessions_json(&m.sessions),
            })
        })
        .collect();
    serde_json::json!({ "devices": devices, "members": members })
}

fn sessions_json(sessions: &[MemberSession]) -> Vec<serde_json::Value> {
    sessions
        .iter()
        .map(|s| {
            serde_json::json!({
                "session": yori_proto::id_address(s.session),
                "name": s.name,
                "role": crate::role_word(s.role),
            })
        })
        .collect()
}

/// `editor in pair, viewer in api`.
fn roles(sessions: &[MemberSession]) -> String {
    let each: Vec<String> = sessions
        .iter()
        .map(|s| {
            let name = s.name.clone().unwrap_or_else(|| yori_proto::id_address(s.session));
            format!("{} in {name}", crate::role_word(s.role))
        })
        .collect();
    if each.is_empty() { "no sessions".into() } else { each.join(", ") }
}

/// `yori trust name`.
pub async fn rename(mut conn: Conn, who: String, name: String) -> Result<()> {
    let (asked, called) = (who.clone(), name.clone());
    conn.request(move |id| ClientMsg::TrustName { id, who: asked, name: called }).await?;
    println!("{who} is called {name} here now");
    Ok(())
}

/// `yori trust role <who> --session <s> viewer|editor`:
/// a member's role in one session, which every connection of theirs takes
/// at once. Said only once the daemon has done it.
pub async fn role(mut conn: Conn, who: String, session: String, role: yori_proto::Role) -> Result<()> {
    let there = conn.on.clone().unwrap_or_else(|| "this machine".into());
    if !conn.capabilities.iter().any(|c| c == "roles") {
        bail!(
            "{there}'s yori is older and can't change a role: update it (`yori update`), or remove them and invite \
             them again"
        );
    }
    let (asked, s) = (who.clone(), session.clone());
    conn.request(move |id| ClientMsg::MemberRole { id, who: asked, session: s, role }).await?;
    let word = match role {
        yori_proto::Role::Viewer => "a viewer (they watch)",
        yori_proto::Role::Editor => "an editor (they may drive when given control)",
        yori_proto::Role::Owner => "an owner",
    };
    let on = conn.on.as_ref().map(|m| format!(" on {m}")).unwrap_or_default();
    println!("{who} is {word} in {session}{on} now");
    Ok(())
}

/// `yori trust add --device`: what the SSH bootstrap runs on a server, on this
/// machine's own socket only. `-` for the key or the name reads it from stdin,
/// a line each (the key first), so neither is on a command line there. With
/// `json`, it says this machine's name, key and port (or why it doesn't
/// listen), for the bootstrap to record.
pub async fn add(mut conn: Conn, device: String, name: String, json: bool) -> Result<()> {
    let (device, name) = from_stdin(device, name, &mut std::io::stdin().lock())?;
    let key = PublicKey::parse(&device)?;
    let ServerMsg::Trusted { device, .. } =
        conn.request(|id| ClientMsg::TrustAdd { id, key: *key.as_bytes(), name }).await?
    else {
        bail!("the daemon didn't say whom it trusts")
    };
    if json {
        return print_added_json(&mut conn, &device).await;
    }
    println!(
        "{} ({}) is trusted as a device: it may connect here as an owner of this machine, and run anything as {}",
        device.name,
        device.fingerprint.short(),
        crate::user_name()
    );
    Ok(())
}

/// `yori trust add --json`'s one object: this machine's name, key and port
/// (or why it doesn't listen), and the device as trusted here.
async fn print_added_json(conn: &mut Conn, device: &TrustedDevice) -> Result<()> {
    let ServerMsg::Key { key: me, .. } = conn.request(|id| ClientMsg::Key { id, new: false }).await? else {
        bail!("the daemon didn't say what this machine's key is")
    };
    // Answered once it listens, or can't.
    let ServerMsg::Net { net, .. } = conn.request(|id| ClientMsg::Net { id }).await? else {
        bail!("the daemon didn't say how its network is")
    };
    println!("{}", added_json(&me, &net, device)?);
    Ok(())
}

/// The object [`print_added_json`] prints, from this machine's key and
/// network and the device trusted.
fn added_json(me: &KeyInfo, net: &NetStatus, device: &TrustedDevice) -> Result<serde_json::Value> {
    Ok(serde_json::json!({
        "name": me.name,
        "fingerprint": me.fingerprint.hex(),
        "key": PublicKey::from_bytes(me.key)?.to_string(),
        "port": listening_port(&net.listening),
        "not_listening": net.not_listening,
        "trusted": { "name": device.name, "fingerprint": device.fingerprint.hex() },
    }))
}

/// `trust add`'s key and name, each read from `input` (a line each, the
/// key first) where it is `-`.
fn from_stdin(device: String, name: String, input: &mut impl std::io::BufRead) -> Result<(String, String)> {
    let mut line = |what: &str| -> Result<String> {
        let mut l = String::new();
        input.read_line(&mut l)?;
        let l = l.trim_end_matches(['\r', '\n']).to_string();
        if l.is_empty() {
            bail!("no {what} on stdin");
        }
        Ok(l)
    };
    let device = if device == "-" { line("key")? } else { device };
    let name = if name == "-" { line("name")? } else { name };
    Ok((device, name))
}

/// The port of the first address a daemon listens on (`[::]:4710`).
fn listening_port(listening: &[String]) -> Option<u16> {
    listening.iter().find_map(|a| a.rsplit_once(':').and_then(|(_, p)| p.parse().ok()))
}

/// Ask `question` `[y/N]` on the terminal: only `y` is yes, anything else
/// (or nothing) is no ("unknown input never falls back").
pub(crate) fn confirmed(question: &str) -> Result<bool> {
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(is_yes(&answer))
}

/// What a person typed at a `[y/N]` is a yes: `y` alone, nothing else.
pub(crate) fn is_yes(answer: &str) -> bool {
    answer.trim() == "y"
}

/// A time in seconds since 1970 as a UTC date and time: `2026-11-05 14:03`.
fn when(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let (h, m) = ((secs % 86_400) / 3600, (secs % 3600) / 60);
    // Howard Hinnant's days-to-civil, for the proleptic Gregorian calendar.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{d:02} {h:02}:{m:02}")
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod role_tests;
