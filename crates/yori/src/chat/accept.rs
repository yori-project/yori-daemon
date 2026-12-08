//! Accepting a welcome offered to this home: a home
//! joins by itself only a welcome from a device it knows for the session;
//! any other, and every welcome from the session's machine's own device,
//! waits for a person here to accept it, by the adder's name or
//! fingerprint, never implied by another flag. It runs the chat until
//! this home is in: the welcome comes again on its watch.

use super::add::whole;
use super::named::{Among, named_one};
use super::outcome::{done, refused};
use super::{Opened, printed, words};
use crate::orchestrate::{Ended, println_unless_json};
use serde_json::json;
use yori_client::session_chat::{ChatEvent, NotAccepted, Standing};

/// `yori chat <session> --accept <device>`: exit 0 once this home is in
/// the chat; 1 when no welcome from that device waits, or the chat ends
/// first.
pub async fn accept(mut opened: Opened, who: &str) -> Ended {
    let session = opened.session.clone();
    let status = match opened.up_to_date().await {
        Ok(status) => status,
        Err(ended) => return ended,
    };
    let Standing::Offered { by, .. } = status.standing else {
        return match words::standing(status.standing, &session) {
            Some(why) => refused("not_offered", format!("no welcome waits for a person here: {}", why.words), &session),
            None => refused("not_offered", format!("this home is in {session}'s chat already"), &session),
        };
    };
    if let Err(words) = named_one(&[by], who, &|device| opened.names.of_device(device), Among::Offering) {
        return refused("not_offered", words, &session);
    }
    let name = opened.names.of_device(&by);
    match opened.chat.accept(by).await {
        Ok(Ok(())) => {}
        Ok(Err(NotAccepted::NotOffered)) => {
            return refused("not_offered", format!("no welcome from {} waits now", whole(&name)), &session);
        }
        Err(error) => return opened.why_over(&error).await,
    }
    while let Some(event) = opened.chat.next().await {
        match event {
            ChatEvent::Status(status) if status.standing == Standing::Inside => {
                println_unless_json(&format!("accepted {}: this home is in {session}'s chat", whole(&name)));
                return done(
                    json!({ "outcome": "ok", "session": session, "device": printed::device(&name), "accepted": true }),
                );
            }
            event => {
                if let Some(ended) = opened.over(event) {
                    return ended;
                }
            }
        }
    }
    refused("closed", format!("{session}'s chat closed"), &session)
}
