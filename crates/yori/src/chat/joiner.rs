//! Letting the person a `yori invite` let in into the session's chat,
//! once the invite is over and before the command ends: the client that let
//! them in adds them, once they wait there, and passes them the chat this home
//! keeps, so nothing is left to the next client of the home unless they stop it
//! (Ctrl-C). It looks first, and opens nothing when it can't add them: when the
//! session has no chat it says nothing (this home remembered them, so whichever
//! of its clients opens the chat lets them in), and when this home isn't in it,
//! it says who can (an owner's device in the chat, or a client of this home
//! once it is).

use super::add::{self, Adding};
use super::outcome::{done, failed, refused};
use super::{Connected, Opened, words};
use crate::orchestrate::Ended;
use yori_client::chat::{DeviceKey, End, Event, Standing as ToldStanding};
use yori_client::session_chat::{Backlog, ChatEvent, ChatStatus, Entry, Happened};
use yori_client::{Feature, SessionId};

/// After `yori invite` let `who` (whose device key is `device`) into
/// `session` on `on`'s machine or this one, reached through `dials`: they
/// are let into its chat and passed what this home keeps of it, if this
/// home is in it, and that is said; or who can is said. What it came to
/// is in its words, already said.
pub async fn let_into_chat(
    on: Option<&str>,
    session: &str,
    who: &str,
    device: DeviceKey,
    dials: &yori_client::Dials,
) -> Ended {
    let connected = match Connected::to(session, on, dials).await {
        Ok(connected) => connected,
        Err(ended) => return ended,
    };
    match standing_there(&connected, session).await {
        Ok(Some(ToldStanding::Inside)) => {}
        // No chat to let them into: once one is opened, it lets them in.
        Ok(None) => return done(serde_json::Value::Null),
        Ok(Some(_)) => return refused("not_in_chat", not_in_chat(who, session), session),
        Err(ended) => return ended,
    }
    match connected.open(Backlog::All) {
        Ok(opened) => pass_on(opened, who, device).await,
        Err(ended) => ended,
    }
}

/// Where this home stands in `session`'s chat, as its machine says, with
/// nothing done there: `None` when it has no chat (or the machine can't
/// chat).
async fn standing_there(connected: &Connected, session: &str) -> Result<Option<ToldStanding>, Ended> {
    let client = connected.client();
    if !client.can(Feature::Chat) {
        return Ok(None);
    }
    let mut watch = client.watch_chat(&SessionId::new(session)).map_err(|e| failed(&e, session))?;
    loop {
        let why = match watch.next().await {
            Some(Event::Watching { status, .. }) => return Ok(status.open().map(|chat| chat.you)),
            Some(Event::Away) => words::Why { why: "away", words: format!("{session}'s machine isn't answering") },
            Some(Event::Ended(end)) => words::end(&end, session),
            Some(Event::Item(_) | Event::News(_) | Event::Again(_)) => continue,
            None => words::end(&End::SessionEnded, session),
        };
        return Err(refused(why.why, why.words, session));
    }
}

fn not_in_chat(who: &str, session: &str) -> String {
    format!(
        "{who} waits to be let into {session}'s chat: this home isn't in it, so a device of an owner of \
         {session}'s machine that is lets them in (a client of this home does, once it is)"
    )
}

/// In the chat: once it is up to date, what this home kept says whether
/// `device` is in it, and who added it; otherwise its client adds it as
/// soon as it waits, and passes it the chat.
async fn pass_on(mut opened: Opened, who: &str, device: DeviceKey) -> Ended {
    let (status, added_by) = match caught_up(&mut opened, device).await {
        Ok(caught_up) => caught_up,
        Err(ended) => return ended,
    };
    let session = opened.session.clone();
    if let Some(why) = words::standing(status.standing, &session) {
        return refused(why.why, why.words, &session);
    }
    let adding = Adding { device, shown: who, this_home: opened.names.this_home() };
    match added_by {
        Some(by) if by != adding.this_home => adding.added_first_by(by, &opened),
        Some(_) => add::follow(opened, adding, true).await,
        None => {
            if !status.waiting.contains(&device) {
                println!(
                    "waiting for {who} to open {session}'s chat, to let them into it \
                     (Ctrl-C leaves letting {who} in to this home's next client)"
                );
            }
            add::follow(opened, adding, false).await
        }
    }
}

/// Takes what the chat tells until it is up to date: its status then,
/// and the device that added `device`, if what this home kept last of it
/// is that it joined.
async fn caught_up(opened: &mut Opened, device: DeviceKey) -> Result<(ChatStatus, Option<DeviceKey>), Ended> {
    let (mut status, mut added_by) = (None, None);
    loop {
        let Some(event) = opened.chat.next().await else {
            return Err(refused("closed", format!("{}'s chat closed", opened.session), &opened.session));
        };
        match event {
            ChatEvent::Kept(Entry { what: Happened::Joined { device: joined, added_by: by }, .. })
                if joined == device =>
            {
                added_by = Some(by);
            }
            ChatEvent::Kept(Entry { what: Happened::Left { device: left, .. }, .. }) if left == device => {
                added_by = None
            }
            ChatEvent::Status(now) => status = Some(now),
            ChatEvent::UpToDate => {
                if let Some(now) = status.take() {
                    return Ok((now, added_by));
                }
            }
            event => {
                if let Some(ended) = opened.over(event) {
                    return Err(ended);
                }
            }
        }
    }
}
