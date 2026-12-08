//! Dropping a session's chat that is stuck on its machine: one whose files can
//! never be read there, or whose relay keys can't be loaded, is never thrown
//! away by the machine itself. A person at a device of an owner of that machine
//! drops it, told why it is stuck and for how long, and that the next owner's
//! device to open chat starts a new one. The machine reads it again first and
//! refuses one that isn't stuck. A drop refused is asked again only by a
//! person.

use super::add::{Confirm, asked};
use super::outcome::{done, failed, refused, said};
use super::{Opened, words};
use crate::orchestrate::Ended;
use serde_json::json;
use yori_client::session_chat::Standing;

/// `yori chat <session> --drop [--yes]`: exit 0 once the machine dropped
/// the chat; 1 when it isn't stuck, the person said no, or the machine
/// refused.
pub async fn drop_stuck(mut opened: Opened, confirm: Confirm) -> Ended {
    let session = opened.session.clone();
    let status = match opened.up_to_date().await {
        Ok(status) => status,
        Err(ended) => return ended,
    };
    let Standing::MachineWaits { why, waited } = status.standing else {
        return not_stuck(&session);
    };
    if !why.is_stuck() {
        return not_stuck(&session);
    }
    let question = format!(
        "{session}'s chat is stuck on its machine ({}, for {}): drop it? \
         It is kept there as it was and never read again, and the next owner's device to open chat starts a new one.",
        words::because(why),
        for_how_long(waited)
    );
    if confirm == Confirm::Ask && !asked(&question) {
        return refused("not_confirmed", "nothing was changed".into(), &session);
    }
    match opened.chat.drop_stuck().await {
        Ok(Ok(())) => {
            said(&format!("{session}'s stuck chat was dropped: the next owner's device to open chat starts a new one"));
            done(json!({ "outcome": "ok", "session": session, "dropped": true }))
        }
        Ok(Err(refusal)) => {
            let why = words::refusal(&refusal, &session);
            refused(why.why, why.words, &session)
        }
        Err(error) => failed(&error, &session),
    }
}

fn not_stuck(session: &str) -> Ended {
    refused(
        "not_stuck",
        format!("{session}'s chat isn't stuck on its machine: nothing healthy is dropped, and nothing was"),
        session,
    )
}

/// `millis` as a person reads a wait: seconds, minutes, hours or days.
fn for_how_long(millis: u64) -> String {
    let secs = millis / 1000;
    match secs {
        0..60 => format!("{secs} s"),
        60..3600 => format!("{} min", secs / 60),
        3600..86_400 => format!("{} h", secs / 3600),
        _ => format!("{} days", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::for_how_long;

    #[test]
    fn a_wait_reads_in_the_largest_whole_unit() {
        let said = [5_000, 120_000, 7_200_000, 3 * 86_400_000].map(for_how_long);
        assert_eq!(said, ["5 s", "2 min", "2 h", "3 days"]);
    }
}
