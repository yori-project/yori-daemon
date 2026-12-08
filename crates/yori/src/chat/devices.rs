//! Who is in a session's chat, and who waits to be let in, each device with its
//! role there as the session's machine says, each waiting device with what lets
//! it in by hand (`--add`, with the fewest digits of its fingerprint that name
//! it alone).

use super::outcome::done;
use super::{Opened, printed, words};
use crate::orchestrate::{Ended, println_unless_json};
use serde_json::json;
use yori_client::chat::DeviceKey;
use yori_client::picked::shortest_prefix;
use yori_client::session_chat::Standing;

/// `yori chat <session> --devices`: the devices in the chat and those
/// waiting to be let in, once the chat is up to date.
pub async fn list(mut opened: Opened) -> Ended {
    let status = match opened.up_to_date().await {
        Ok(status) => status,
        Err(ended) => return ended,
    };
    let (session, names) = (&opened.session, &opened.names);
    let role = |key: &DeviceKey| status.roles.iter().find(|(device, _)| device == key).map(|(_, role)| *role);
    println_unless_json(&format!("in {session}'s chat:"));
    for device in &status.devices {
        let as_role = role(device).map_or(String::new(), |role| format!(", {}", crate::history::role(role)));
        println_unless_json(&format!("  {}{as_role}", printed::who(&names.of_device(device))));
    }
    if !status.waiting.is_empty() {
        println_unless_json("waiting to be let in:");
    }
    let every: Vec<String> = status.waiting.iter().map(|device| names.of_device(device).fingerprint.hex()).collect();
    for device in &status.waiting {
        let name = names.of_device(device);
        let hex = name.fingerprint.hex();
        let typed = shortest_prefix(&hex, &every);
        println_unless_json(&format!("  {}: yori chat {session} --add {typed}", printed::who(&name)));
    }
    if !status.held_back.is_empty() {
        println_unless_json("held back from being let in again (each said it couldn't follow the chat):");
    }
    for held in &status.held_back {
        let name = names.of_device(&held.device);
        println_unless_json(&format!("  {}: held back until {}", printed::who(&name), words::from_now(held.remaining)));
    }
    if let Some(why) = words::standing(status.standing, session) {
        super::outcome::said(&why.words);
    }
    let device = |key: &DeviceKey| {
        let mut object = printed::device(&names.of_device(key));
        object["role"] = role(key).map(crate::history::role).into();
        object
    };
    let devices = |keys: &[DeviceKey]| keys.iter().map(device).collect::<Vec<_>>();
    done(json!({
        "outcome": "ok",
        "session": session,
        "standing": standing_word(status.standing),
        "unread": status.unread,
        "devices": devices(&status.devices),
        "waiting": devices(&status.waiting),
        "held_back": status.held_back.iter().map(|held| json!({
            "device": device(&held.device),
            "remaining_ms": held.remaining,
        })).collect::<Vec<_>>(),
    }))
}

/// `standing` as `--json` names it.
fn standing_word(standing: Standing) -> &'static str {
    match standing {
        Standing::Inside => "inside",
        Standing::Waiting => "waiting",
        Standing::Unopened => "unopened",
        Standing::Behind => "behind",
        Standing::Joining => "joining",
        Standing::Offered { .. } => "offered",
        Standing::NeedsUpdate => "needs_update",
        Standing::MachineWaits { .. } => "machine_waits",
    }
}
