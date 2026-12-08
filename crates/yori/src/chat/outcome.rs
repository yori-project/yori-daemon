//! What a `yori chat` came to, as the orchestration commands say it
//! (`crate::orchestrate::Ended`): 0 done; 1 refused or couldn't, `--json`'s
//! object `{outcome: "refused", why, message, session}`; 2 bad usage, no
//! object. Words for people go to stderr where `--json` asked for stdout.

use crate::orchestrate::Ended;
use serde_json::{Value, json};

/// Done as asked: `object` is what `--json` prints (nothing for null).
pub fn done(object: Value) -> Ended {
    Ended { code: 0, json: object }
}

/// Refused, or it couldn't be asked: exit 1, saying why.
pub fn refused(why: &str, message: String, session: &str) -> Ended {
    eprintln!("yori: {message}");
    Ended { code: 1, json: json!({ "outcome": "refused", "why": why, "message": message, "session": session }) }
}

/// The client crate's error: the daemon couldn't be reached or asked.
pub fn failed(error: &yori_client::Error, session: &str) -> Ended {
    refused(crate::failed_why::failed_why(error), error.to_string(), session)
}

/// Words for people that aren't the command's output: on stderr.
pub fn said(words: &str) {
    eprintln!("{words}");
}
