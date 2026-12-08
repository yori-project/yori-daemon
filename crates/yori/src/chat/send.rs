//! Sending to a session's chat: the text given, or
//! stdin's for `-`, sealed by the client crate for the devices in the
//! chat, and said sent once the session's machine ordered it. From inside
//! a terminal it is marked as from that terminal, as the machine
//! says which; the machine refuses it from a terminal its own user didn't
//! start.

use super::outcome::{done, refused};
use super::{Opened, words};
use crate::orchestrate::{Ended, println_unless_json, usage};
use serde_json::json;
use std::io::Read as _;

/// The most a message's text may be, in bytes of UTF-8: longer is
/// bad usage, refused before anything is asked.
const MOST_TEXT: usize = 4096;

/// The text to send: `given`, or stdin for `-` (one line break at its
/// end dropped, as a shell's `echo` adds one).
pub fn text(given: &str) -> Result<String, Ended> {
    let text = match given {
        "-" => from_stdin()?,
        given => given.to_string(),
    };
    if text.trim().is_empty() {
        return Err(usage("say something: yori chat <session> <text>, or - to read it from stdin"));
    }
    if text.len() > MOST_TEXT {
        return Err(usage("a message is at most 4 KiB"));
    }
    Ok(text)
}

fn from_stdin() -> Result<String, Ended> {
    let mut bytes = Vec::new();
    let most = MOST_TEXT as u64 + 2;
    if let Err(e) = std::io::stdin().take(most).read_to_end(&mut bytes) {
        return Err(usage(format!("reading the text from stdin: {e}")));
    }
    let Ok(text) = String::from_utf8(bytes) else { return Err(usage("the text isn't UTF-8")) };
    let text = text.strip_suffix('\n').map_or(text.as_str(), |t| t.strip_suffix('\r').unwrap_or(t));
    Ok(text.to_string())
}

/// `yori chat <session> <text>`: exit 0 once the machine ordered it.
/// Sent once the chat is up to date: a watch the machine refused (a
/// terminal its own user didn't start) is said in its words, as is a chat
/// that ends while it is sent, and what a client of this home sealed and
/// never saw sent (it died sending) is posted first.
pub async fn send(mut opened: Opened, text: String) -> Ended {
    if let Err(ended) = opened.up_to_date().await {
        return ended;
    }
    let session = opened.session.clone();
    match opened.chat.send(text).await {
        Ok(Ok(said)) => {
            println_unless_json(&format!("sent to {session}'s chat"));
            done(json!({ "outcome": "ok", "session": session, "order": said.order, "at": said.at }))
        }
        Ok(Err(not_sent)) => {
            let why = words::not_sent(&not_sent, &session);
            refused(why.why, why.words, &session)
        }
        Err(error) => opened.why_over(&error).await,
    }
}
