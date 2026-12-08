//! `yori trust rm`: what untrusting someone ends, said before it does and
//! once it has.

use super::confirmed;
use crate::Conn;
use anyhow::{Result, bail};
use yori_net::PublicKey;
use yori_proto::{ClientMsg, ServerMsg, Untrusted};

/// `yori trust rm`: stop trusting `who` (entirely, or in `session`),
/// saying first what ends and asking.
pub async fn remove(mut conn: Conn, who: String, session: Option<String>, yes: bool) -> Result<()> {
    let ask = |who: String, check| {
        let session = session.clone();
        move |id| ClientMsg::Untrust { id, who, session, check }
    };
    let ServerMsg::Untrusted { untrusted: preview, .. } = conn.request(ask(who, true)).await? else {
        bail!("the daemon didn't say what removing them would do")
    };
    let question = format!("{}. Go on?", will_end(&preview));
    if !yes && !confirmed(&question)? {
        bail!("nothing was changed");
    }
    // Exactly the key the preview named, never `who` looked up again.
    let key = PublicKey::from_bytes(preview.key)?.to_string();
    let ServerMsg::Untrusted { untrusted: done, .. } = conn.request(ask(key, false)).await? else {
        bail!("the daemon didn't say what removing them did")
    };
    println!("{}", ended(&done));
    Ok(())
}

/// What untrusting will end, before it does: `kai (4f2c 0000 0000 a91e)
/// will be disconnected from pair now: 1 connection, watching pair/1,
/// driving pair/1`: the sessions they lose, and what their
/// connections there watch and drive. A device, which has no sessions,
/// `will no longer be trusted here now: …`.
fn will_end(u: &Untrusted) -> String {
    let who = untrusted_who(u);
    let what = what_ends(u);
    let now = if what.is_empty() { " (not connected now)".to_string() } else { format!(" now: {what}") };
    if u.sessions.is_empty() || (u.entirely && what.is_empty()) {
        format!("{who} will no longer be trusted here{now}")
    } else {
        format!("{who} will be disconnected from {}{now}", u.sessions.join(", "))
    }
}

/// What untrusting ended, once it has (as `--yes` says it too): `kai (…)
/// is no longer trusted here; disconnected from pair: 1 connection,
/// watching pair/1`.
fn ended(u: &Untrusted) -> String {
    let who = untrusted_who(u);
    let done = match u.entirely {
        true => format!("{who} is no longer trusted here"),
        false => format!("{who} no longer has a role in {}", u.sessions.join(", ")),
    };
    let what = what_ends(u);
    if what.is_empty() {
        done
    } else if u.sessions.is_empty() {
        format!("{done}; disconnected: {what}")
    } else {
        format!("{done}; disconnected from {}: {what}", u.sessions.join(", "))
    }
}

/// Who is untrusted, with the whole fingerprint where someone decides.
fn untrusted_who(u: &Untrusted) -> String {
    format!("{} ({})", yori_net::name::peer_text(&u.name), u.fingerprint)
}

/// `1 connection, watching pair/1, driving pair/1`: the connections closed
/// because nothing is left of their trust here, the terminals their
/// connections have attached where they lose it, and those they drive.
/// Empty when none of their connections is touched.
fn what_ends(u: &Untrusted) -> String {
    let mut what = Vec::new();
    match u.disconnected {
        0 => {}
        1 => what.push("1 connection".to_string()),
        n => what.push(format!("{n} connections")),
    }
    if !u.watching.is_empty() {
        what.push(format!("watching {}", u.watching.join(", ")));
    }
    if !u.driving.is_empty() {
        what.push(format!("driving {}", u.driving.join(", ")));
    }
    what.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use yori_proto::Fingerprint;

    #[test]
    fn what_ends_is_said_before_it_does() {
        let u = Untrusted {
            name: "kai".into(),
            fingerprint: Fingerprint([0x4f, 0x2c, 0, 0, 0, 0, 0xa9, 0x1e]),
            key: [1; 32],
            entirely: false,
            sessions: vec!["pair".into()],
            disconnected: 0,
            watching: vec!["pair/1".into()],
            driving: vec!["pair/1".into()],
        };
        let kai = "kai (4f2c 0000 0000 a91e)";
        assert_eq!(will_end(&u), format!("{kai} will be disconnected from pair now: watching pair/1, driving pair/1"));
        assert_eq!(
            ended(&u),
            format!("{kai} no longer has a role in pair; disconnected from pair: watching pair/1, driving pair/1")
        );
        let idle = Untrusted { watching: vec![], driving: vec![], ..u };
        assert_eq!(will_end(&idle), format!("{kai} will be disconnected from pair (not connected now)"));
        assert_eq!(ended(&idle), format!("{kai} no longer has a role in pair"));
    }

    #[test]
    fn removing_a_member_entirely_says_what_their_connections_watch_and_drive() {
        // The owner's sign-off run: kai,
        // joined by invite and watching signoff-demo/1, was asked about as
        // "will no longer be trusted here now: 1 connection closed".
        let watching = Untrusted {
            name: "kai".into(),
            fingerprint: Fingerprint([0xce, 0x0d, 0xd7, 0x17, 0xe5, 0x67, 0xc9, 0xdc]),
            key: [1; 32],
            entirely: true,
            sessions: vec!["signoff-demo".into()],
            disconnected: 1,
            watching: vec!["signoff-demo/1".into()],
            driving: vec![],
        };
        let kai = "kai (ce0d d717 e567 c9dc)";
        assert_eq!(
            will_end(&watching),
            format!("{kai} will be disconnected from signoff-demo now: 1 connection, watching signoff-demo/1")
        );
        assert_eq!(
            ended(&watching),
            format!(
                "{kai} is no longer trusted here; disconnected from signoff-demo: 1 connection, watching signoff-demo/1"
            )
        );
        // Two connections in two sessions, one of them driving.
        let both = Untrusted {
            sessions: vec!["api".into(), "pair".into()],
            disconnected: 2,
            watching: vec!["api/1".into(), "pair/1".into()],
            driving: vec!["pair/1".into()],
            ..watching.clone()
        };
        assert_eq!(
            will_end(&both),
            format!(
                "{kai} will be disconnected from api, pair now: 2 connections, watching api/1, pair/1, driving pair/1"
            )
        );
        // Connected, attached to nothing (an app that only lists): still said.
        let listing = Untrusted { watching: vec![], ..watching.clone() };
        assert_eq!(will_end(&listing), format!("{kai} will be disconnected from signoff-demo now: 1 connection"));
        // Not connected: only the trust ends.
        let away = Untrusted { disconnected: 0, watching: vec![], ..watching.clone() };
        assert_eq!(will_end(&away), format!("{kai} will no longer be trusted here (not connected now)"));
        assert_eq!(ended(&away), format!("{kai} is no longer trusted here"));
        // A device has no sessions: it is no longer trusted here at all.
        let device = Untrusted { sessions: vec![], ..watching };
        assert_eq!(
            will_end(&device),
            format!("{kai} will no longer be trusted here now: 1 connection, watching signoff-demo/1")
        );
        assert_eq!(
            ended(&device),
            format!("{kai} is no longer trusted here; disconnected: 1 connection, watching signoff-demo/1")
        );
    }
}
