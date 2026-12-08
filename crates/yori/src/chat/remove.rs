//! Taking a device out of a session's chat by hand: a
//! person at an owner's device names one in the chat, by its name here or
//! its fingerprint, shown whole before they say yes. It keeps its role and
//! waits to be let in again; no home lets it in by its record from then
//! on. The machine refuses it from any other device.

use super::add::{Confirm, asked, whole};
use super::named::{Among, named_one};
use super::outcome::{done, refused};
use super::{Opened, printed, words};
use crate::orchestrate::{Ended, println_unless_json};
use serde_json::json;

/// `yori chat <session> --remove <device> [--yes]`: exit 0 once the
/// removal is ordered; 1 when it isn't (the device isn't in the chat, it
/// is this home's own, the person said no, or the machine refused).
pub async fn remove(mut opened: Opened, who: &str, confirm: Confirm) -> Ended {
    let session = opened.session.clone();
    let status = match opened.up_to_date().await {
        Ok(status) => status,
        Err(ended) => return ended,
    };
    if let Some(why) = words::standing(status.standing, &session) {
        return refused(why.why, why.words, &session);
    }
    let device = match named_one(&status.devices, who, &|device| opened.names.of_device(device), Among::InChat) {
        Ok(device) => device,
        Err(words) => return refused("not_in_chat", words, &session),
    };
    let name = opened.names.of_device(&device);
    let shown = whole(&name);
    let question = format!(
        "take {shown} out of {session}'s chat? It reads nothing said there from then on; \
         it keeps its role, and waits to be let in again."
    );
    if confirm == Confirm::Ask && !asked(&question) {
        return refused("not_confirmed", "nothing was changed".into(), &session);
    }
    match opened.chat.remove(device).await {
        Ok(Ok(())) => {
            println_unless_json(&format!("took {shown} out of {session}'s chat"));
            done(json!({ "outcome": "ok", "session": session, "device": printed::device(&name), "removed": true }))
        }
        Ok(Err(not_removed)) => {
            let why = words::not_removed(&not_removed, &shown, &session);
            refused(why.why, why.words, &session)
        }
        Err(error) => opened.why_over(&error).await,
    }
}
