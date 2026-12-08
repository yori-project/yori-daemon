//! `yori invite`: sharing a session with
//! someone by a key code. (Joining with one is [`crate::join`].)
//!
//! `yori invite <session>` asks this machine's daemon for an invite, prints
//! its key code, and waits: each person who joins with the code is shown
//! here with the code their screen shows, and comes in only on a yes typed
//! here. With `--anywhere` the invite is for someone outside this
//! machine's networks: the line they run names its `y1:` address, which
//! goes through its relay. The daemon decides
//! everything; this asks it, and says what happens.

use crate::machines::Target;
use crate::{Conn, role_word};
use anyhow::{Context as _, Result, bail};
use std::time::Duration;
use yori_net::trust::show_id;
use yori_proto::relay::RelayAsk;
use yori_proto::{ClientMsg, InviteInfo, JoinOutcome, Role, ServerMsg};

/// How long, at most, between tries to reach this machine's daemon again
/// while waiting for joins (it restarted).
const RECONNECT_WAIT: Duration = Duration::from_secs(2);

/// What `yori invite <session>` was asked for.
pub struct Asked {
    pub session: String,
    pub role: Role,
    /// How long the key code works, in seconds.
    pub expires: u32,
    /// For someone outside this machine's networks (`--anywhere`).
    pub anywhere: bool,
}

impl Asked {
    /// What asks the daemon for it, as request `id`.
    fn as_request(&self, id: u64) -> ClientMsg {
        let (session, role, expires) = (self.session.clone(), self.role, self.expires);
        match self.anywhere {
            true => ClientMsg::Relay(RelayAsk::Invite { id, session, role, expires }),
            false => ClientMsg::Invite { id, session, role, expires },
        }
    }
}

/// The line the person joining runs, and where it reaches the machine:
/// at `here`, an address of `which`, or for an invite made for anywhere
/// at the machine's `y1:` address, through its relay.
fn how_to_join(code: &str, invite: &InviteInfo, here: &str, which: &str) -> String {
    match &invite.anywhere {
        Some(address) => format!(
            "They run: {}\n(from anywhere: it reaches {which} through its relay). Give it to them alone: whoever \
             their",
            join_line(code, address)
        ),
        None => format!(
            "They run: {}\n(or another address of {which} they can reach). Give it to them alone: whoever their",
            join_line(code, here)
        ),
    }
}

/// `482 · 913`: six digits as people compare them.
pub fn shown_code(digits: &str) -> String {
    match digits.len() {
        6 if digits.bytes().all(|b| b.is_ascii_digit()) => format!("{} · {}", &digits[..3], &digits[3..]),
        _ => digits.to_string(),
    }
}

/// `10m`, `90s`, `1h`, or seconds alone: how long an invite works, 1 s to
/// an hour.
pub fn parse_expires(text: &str) -> Result<u32> {
    let text = text.trim();
    let (number, unit) = match text.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((i, _)) => text.split_at(i),
        None => (text, "s"),
    };
    let n: u32 = number.parse().with_context(|| format!("{text:?} isn't a time: say 10m, 90s or 1h"))?;
    let secs = match unit {
        "s" => Some(n),
        "m" => n.checked_mul(60),
        "h" => n.checked_mul(3600),
        _ => bail!("{text:?} isn't a time: say 10m, 90s or 1h"),
    };
    match secs {
        Some(s) if (1..=yori_proto::MAX_INVITE_SECONDS).contains(&s) => Ok(s),
        _ => bail!("an invite works for 1 s to 1 h, not {text}"),
    }
}

/// `yori invite <session> [--on <machine>]`: an invite to `session` as
/// `role`, for `expires` seconds, on this machine or on another this home
/// is an owner of (the daemon there takes `Invite` from an
/// Owner of the machine over the network). Prints its key code and the
/// line the joiner runs, then confirms each join with it, asking here,
/// until it is used or expires.
pub async fn invite(target: Target, wanted: Asked, dials: &yori_client::Dials) -> Result<()> {
    let (session, expires) = (wanted.session.clone(), wanted.expires);
    let mut conn = target.connect(dials).await?;
    if wanted.anywhere {
        crate::machines::relay::knows_relays(&conn)?;
    }
    let (here, which) = where_they_reach(&target, &mut conn).await;
    let (mut channel, reply) = conn.ask(|id| wanted.as_request(id)).await?;
    let ServerMsg::Inviting { invite, code: Some(code), .. } = reply else {
        bail!("the daemon didn't give a key code")
    };
    let name = yori_net::name::peer_text(&invite.session_name.clone().unwrap_or_else(|| session.clone()));
    let on = target.name().map(|m| format!(" on {m}")).unwrap_or_default();
    println!("key code for {name}{on}, as {}, for {}, one join:", a_role(invite.role), how_long(expires));
    println!();
    println!("    {code}");
    println!();
    println!("{}", how_to_join(&code, &invite, &here, &which));
    println!("`yori join` reaches can learn the code, so it is the six digits you both compare that let only");
    println!("them in. Waiting for them; Ctrl-C stops waiting, and nobody can join with the code until it");
    println!("expires then.");
    drop(code);
    let mut lines = stdin_lines();
    // The join asked about now, by id: its name and fingerprint.
    let mut asked: Option<(u64, String)> = None;
    // The question shown now, to show again after a notice.
    let mut question = String::new();
    let mut names = crate::chat_folder::Joins::new(&target, &invite, dials);
    loop {
        tokio::select! {
            got = conn.recv() => match got {
                Ok((c, msg)) if c == channel => match msg {
                    ServerMsg::JoinAsked { join, name: who, fingerprint, code, key } => {
                        // Anything typed before this question was shown answers
                        // nothing: a `y` meant for another join never lands here.
                        while lines.try_recv().is_ok() {}
                        // Shown without what could make it read as another name.
                        let who = format!("{} ({})", yori_net::name::peer_text(&who), fingerprint.short());
                        question = format!(
                            "{who} wants to join {name} as {}: does their screen show {}? [y/N] ",
                            a_role(invite.role),
                            shown_code(&code)
                        );
                        print!("{question}");
                        use std::io::Write as _;
                        std::io::stdout().flush()?;
                        names.asked(join, who.clone(), key);
                        asked = Some((join, who));
                    }
                    ServerMsg::JoinEnded { join, outcome } => {
                        let who = names.ended(join, &outcome).await;
                        if asked.as_ref().is_some_and(|(j, _)| *j == join) {
                            asked = None;
                            println!();
                        }
                        match outcome {
                            JoinOutcome::LetIn => println!("{who} joined {name} as {}", a_role(invite.role)),
                            JoinOutcome::Refused(why) => println!("{who} wasn't let in: {why}"),
                        }
                    }
                    ServerMsg::InviteEnded { why } => {
                        println!("the key code lets nobody in any more: {why}");
                        return names.let_into_chat().await;
                    }
                    // As a value from protocol 20, worded here.
                    ServerMsg::InviteOver { how } => {
                        println!("the key code lets nobody in any more: {}", invite_end(&how));
                        return names.let_into_chat().await;
                    }
                    ServerMsg::PairNotice { why } => {
                        // Said on a line of its own, then the open question again.
                        println!();
                        println!("{}", yori_net::name::peer_text(&why));
                        if asked.is_some() {
                            print!("{question}");
                            use std::io::Write as _;
                            std::io::stdout().flush()?;
                        }
                    }
                    ServerMsg::Error { message, .. } => eprintln!("yori: {message}"),
                    _ => {}
                },
                Ok(_) => {}
                // The daemon went away (a restart): wait on the invite again
                // once it is back, for as long as the invite lasts.
                Err(_) => {
                    let (c, again) = wait_again(&target, &invite, dials).await?;
                    conn = again;
                    channel = c;
                    asked = None;
                }
            },
            line = lines.recv() => {
                let Some(line) = line else {
                    // No more input: nobody here can answer.
                    bail!("nobody can confirm joins here (the input closed)");
                };
                if let Some((join, who)) = asked.take() {
                    // Only `y` is yes: anything else is no.
                    let yes = crate::trust::is_yes(&line);
                    if !yes {
                        println!("{who} won't be let in");
                    }
                    let id = conn.next_id();
                    conn.send(channel, ClientMsg::ConfirmJoin { id, join, yes }).await?;
                }
            }
        }
    }
}

/// Where the joiner reaches `target`, and what it is called: this machine
/// by its name; another by the address this home dials it at first (as
/// `yori machines` lists it).
async fn where_they_reach(target: &Target, conn: &mut Conn) -> (String, String) {
    match target {
        Target::Here => match conn.request(|id| ClientMsg::Key { id, new: false }).await {
            Ok(ServerMsg::Key { key, .. }) => (key.name, "this machine".to_string()),
            _ => ("this machine".into(), "this machine".to_string()),
        },
        Target::On(m) => (m.addresses.first().cloned().unwrap_or_else(|| m.name.clone()), m.name.clone()),
    }
}

/// Reach the machine's daemon again and wait on `invite` there: its
/// channel and the connection.
async fn wait_again(target: &Target, invite: &InviteInfo, dials: &yori_client::Dials) -> Result<(u16, Conn)> {
    match target.name() {
        Some(m) => println!("the connection to {m} ended: waiting on the invite again once it answers"),
        None => println!("the daemon restarted: waiting on the invite again"),
    }
    let mut wait = Duration::from_millis(250);
    loop {
        if yori_daemon::identity::now() >= invite.expires {
            bail!("the key code expired before the daemon answered again");
        }
        if let Ok(mut conn) = target.connect(dials).await {
            let (channel, _) = conn.ask(|id| ClientMsg::InviteWait { id, invite: invite.id }).await?;
            return Ok((channel, conn));
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(RECONNECT_WAIT);
    }
}

/// Lines typed here, read on a thread of their own so waiting for the
/// daemon never waits for the keyboard.
fn stdin_lines() -> tokio::sync::mpsc::Receiver<String> {
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    std::thread::spawn(move || {
        use std::io::BufRead as _;
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if tx.blocking_send(line).is_err() {
                break;
            }
        }
    });
    rx
}

/// The line someone runs to join with `code` at `at`: what `yori invite`
/// prints and the app's Share dialog copies.
pub fn join_line(code: &str, at: &str) -> String {
    format!("yori join {code} --at {at}")
}

pub(crate) fn a_role(role: Role) -> &'static str {
    match role {
        Role::Viewer => "a viewer",
        Role::Editor => "an editor",
        Role::Owner => "an owner",
    }
}

fn how_long(secs: u32) -> String {
    match secs {
        s if s % 3600 == 0 => format!("{} h", s / 3600),
        s if s % 60 == 0 => format!("{} minutes", s / 60),
        s => format!("{s} s"),
    }
}

/// `yori invite ls`: the live invites, never their codes.
pub async fn list(mut conn: Conn, json: bool) -> Result<()> {
    let ServerMsg::Invites { invites, .. } = conn.request(|id| ClientMsg::Invites { id }).await? else {
        bail!("the daemon didn't list its invites")
    };
    let now = yori_daemon::identity::now();
    if json {
        let all: Vec<serde_json::Value> = invites
            .iter()
            .map(|i| {
                serde_json::json!({
                    "id": show_id(i.id),
                    "session": yori_proto::id_address(i.session),
                    "session_name": i.session_name,
                    "role": role_word(i.role),
                    "expires": i.expires,
                    "uses": i.uses,
                    "failures": i.failures,
                    "waiting": i.waiting,
                })
            })
            .collect();
        println!("{}", serde_json::Value::Array(all));
        return Ok(());
    }
    if invites.is_empty() {
        println!("no live invites; make one with `yori invite <session>`");
    }
    for i in &invites {
        let name = i.session_name.clone().unwrap_or_else(|| yori_proto::id_address(i.session));
        let left = i.expires.saturating_sub(now);
        let waiting = if i.waiting { "someone waits to confirm joins" } else { "nobody waits to confirm joins" };
        println!("{}\t{name}\t{}\t{} s left\t{waiting}", show_id(i.id), role_word(i.role), left);
    }
    Ok(())
}

/// `yori invite rm <id>`: its key code lets nobody in from now on.
pub async fn remove(mut conn: Conn, id: String) -> Result<()> {
    let invite = yori_proto::parse_id(&id)
        .or_else(|| yori_proto::parse_id(&format!("#{id}")))
        .with_context(|| format!("{id:?} isn't an invite's id (`yori invite ls` lists them: #9e3779b97f4a7c15)"))?;
    conn.request(|i| ClientMsg::InviteRemove { id: i, invite }).await?;
    println!("invite {} was taken away: its key code lets nobody in", show_id(invite));
    Ok(())
}

/// How an invite came to let nobody in any more, as `yori invite` says it.
fn invite_end(how: &yori_proto::InviteEnd) -> String {
    match how {
        yori_proto::InviteEnd::Used { by } => format!("it was used: {by} joined"),
        yori_proto::InviteEnd::Expired => "it expired".into(),
        yori_proto::InviteEnd::Revoked => "it was taken away (`yori invite rm`)".into(),
        yori_proto::InviteEnd::Failed => "3 joins with it failed, so it was revoked".into(),
        yori_proto::InviteEnd::SessionEnded => "its session ended".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_digits_are_shown_in_two_groups() {
        assert_eq!(shown_code("482913"), "482 · 913");
        assert_eq!(shown_code("12345"), "12345");
    }

    #[test]
    fn an_invite_works_for_a_time_given_in_seconds_minutes_or_hours() {
        assert_eq!(parse_expires("10m").unwrap(), 600);
        assert_eq!(parse_expires("90s").unwrap(), 90);
        assert_eq!(parse_expires("1h").unwrap(), 3600);
        assert_eq!(parse_expires("45").unwrap(), 45);
        assert_eq!(parse_expires("1s").unwrap(), 1);
        for bad in ["0s", "61m", "2h", "ten", "5d", "", "-1"] {
            assert!(parse_expires(bad).is_err(), "{bad}");
        }
    }
}
