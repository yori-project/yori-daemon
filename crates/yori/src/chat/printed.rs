//! A chat's entries as `yori chat` prints them: one
//! line for people, its words with every unsafe character replaced
//! (`yori_client::session_chat::shown`), each device by the name this
//! home gives it and its fingerprint, as member lists show people; or one
//! JSON object, the words as they were sent, as data.
//!
//! Nothing anyone wrote can pass for a line of its own: a message's later
//! lines are indented, and on a terminal every row it takes is wrapped
//! here, before the terminal would, and indented too; a terminal's title
//! is one run of words, cut short.

use serde_json::{Value, json};
use yori_client::chat::DeviceKey;
use yori_client::history::words::Local;
use yori_client::session_chat::{DeviceName, Entry, Happened, LetInBy, MessageNumber, Placed, Remover, shown};

/// How a device is named: the name this home gives it, its fingerprint,
/// and whether it is this home's.
pub type NameOf<'a> = &'a dyn Fn(&DeviceKey) -> DeviceName;

/// What starts every row an entry takes after its first.
const INDENT: &str = "    ";

/// The most characters of a terminal's title shown.
const MOST_TITLE: usize = 64;

/// `entry` for people: its time, then what happened, wrapped at `width`
/// columns when it is printed on a terminal that wide.
pub fn line(entry: &Entry, name_of: NameOf<'_>, width: Option<usize>) -> String {
    let stamp = Local::of(when(entry)).stamp();
    let passed_on = match entry.placed {
        Placed::PassedOn { by } => format!(" (passed on by {})", who(&name_of(&by))),
        Placed::Ordered { .. } | Placed::NotOrdered { .. } => String::new(),
    };
    laid_out(&format!("{stamp}  {}{passed_on}", what(&entry.what, name_of)), width)
}

/// `entry`, printed in the place of `replaces`, a line printed before
/// that said the same message may not have been sent: named by its time,
/// as there may be lines between.
pub fn line_in_place(entry: &Entry, replaces: &Entry, name_of: NameOf<'_>, width: Option<usize>) -> String {
    let stamp = Local::of(when(replaces)).stamp();
    let in_place = format!("(in place of the line of {stamp} that said it may not have been sent)");
    laid_out(&format!("{}  {in_place}", line(entry, name_of, None)), width)
}

/// What happened, in words; a message's line breaks kept.
fn what(happened: &Happened, name_of: NameOf<'_>) -> String {
    let who = |device: &DeviceKey| who(&name_of(device));
    let from = |terminal: &Option<String>| {
        terminal.as_deref().map_or(String::new(), |title| format!(" from terminal \"{}\"", titled(title)))
    };
    match happened {
        Happened::Message { number, text, terminal, .. } => {
            format!("{}{}: {}", who(&number.sender), from(terminal), shown(text))
        }
        Happened::NotSent { text, terminal, .. } => {
            format!("not sent{} (its machine never took it; say it again): {}", from(terminal), shown(text))
        }
        Happened::MaybeNotSent { text, terminal, .. } => format!(
            "may not have been sent{} (this home lost the chat before it heard back; say it again if nobody saw it): {}",
            from(terminal),
            shown(text)
        ),
        Happened::Joined { device, added_by } => format!("{} joined the chat, added by {}", who(device), who(added_by)),
        Happened::Left { device, by } => match by {
            Remover::Machine => format!("{} left the chat: its machine asked (no role there, or behind)", who(device)),
            Remover::Device(by) => format!("{} left the chat, removed by {}", who(device), who(by)),
            Remover::Newcomer => format!("{} left the chat, at the request of a device outside it", who(device)),
        },
        Happened::Restarted { let_in_by } => {
            let how = match let_in_by {
                LetInBy::ThisHome => "this home opened the new one".to_string(),
                LetInBy::Device(by) => format!("{} let this home into the new one", who(by)),
                LetInBy::TheMachine => "the machine itself let this home in".to_string(),
            };
            format!("— the session's chat started over: {how}; what is above is from the one before —")
        }
        Happened::LetInAgain { by } => match by {
            LetInBy::ThisHome => "— this home is in the chat again —".to_string(),
            LetInBy::Device(by) => format!("— let in again by {} —", who(by)),
            LetInBy::TheMachine => "— let in again by the machine itself —".to_string(),
        },
        Happened::NotPassedOn { sender, missing: 1 } => {
            format!("1 of {}'s earlier messages wasn't passed on", who(sender))
        }
        Happened::NotPassedOn { sender, missing } => {
            format!("{missing} of {}'s earlier messages weren't passed on", who(sender))
        }
        Happened::OlderChatsLetGo { count: 1 } => "— 1 older chat of this session was let go —".to_string(),
        Happened::OlderChatsLetGo { count } => {
            format!("— {count} older chats of this session were let go —")
        }
    }
}

/// Who let this home in, in `--json`: a device, or `this_home` or
/// `the_machine`.
fn let_in_by_object(let_in_by: &LetInBy, device_of: &dyn Fn(&DeviceKey) -> Value) -> Value {
    match let_in_by {
        LetInBy::ThisHome => "this_home".into(),
        LetInBy::Device(by) => device_of(by),
        LetInBy::TheMachine => "the_machine".into(),
    }
}

/// A terminal's title as a message's origin is shown: its words, one
/// space apart, at most [`MOST_TITLE`] characters.
fn titled(title: &str) -> String {
    let words = shown(title).split_whitespace().collect::<Vec<_>>().join(" ");
    match words.char_indices().nth(MOST_TITLE) {
        Some((cut, _)) => format!("{}…", &words[..cut]),
        None => words,
    }
}

/// `text` in rows: each line after the first indented, and with `width`,
/// each row cut before it is wider, the rest indented on the next. A
/// character beyond ASCII is counted two columns wide, so a row is never
/// wider than counted.
fn laid_out(text: &str, width: Option<usize>) -> String {
    let mut rows = Vec::new();
    for (n, line) in text.split('\n').enumerate() {
        let mut row = if n == 0 { String::new() } else { INDENT.to_string() };
        let mut used = row.len();
        for c in line.chars() {
            let wide = if c.is_ascii() { 1 } else { 2 };
            if width.is_some_and(|width| used + wide > width) {
                rows.push(std::mem::replace(&mut row, INDENT.to_string()));
                used = INDENT.len();
            }
            row.push(c);
            used += wide;
        }
        rows.push(row);
    }
    rows.join("\n")
}

/// When `entry` is shown as being: when the session's machine took it, or
/// for the chat from before this home joined and a message never sent,
/// by its sender's clock.
fn when(entry: &Entry) -> u64 {
    match (&entry.placed, &entry.what) {
        (Placed::Ordered { at, .. }, _) => *at,
        (Placed::PassedOn { .. } | Placed::NotOrdered { .. }, Happened::Message { sent_at, .. })
        | (_, Happened::NotSent { sent_at, .. } | Happened::MaybeNotSent { sent_at, .. }) => *sent_at,
        (Placed::PassedOn { .. } | Placed::NotOrdered { .. }, _) => 0,
    }
}

/// A device as people read it: `kai 4f2c…a91e`, `studio 1a2b…9f0e (you)`,
/// or its fingerprint alone when this home has no name for it.
pub fn who(name: &DeviceName) -> String {
    let short = name.fingerprint.short();
    let named = match &name.name {
        Some(called) => format!("{} {short}", yori_client::peer_text(called)),
        None => short,
    };
    if name.you { format!("{named} (you)") } else { named }
}

/// A device in `--json`: its name here (`null` for none), its whole
/// fingerprint as 16 hex digits, and whether it is this home.
pub fn device(name: &DeviceName) -> Value {
    json!({ "name": name.name, "fingerprint": name.fingerprint.hex(), "you": name.you })
}

/// `entry` as `--json` exports it: `kind` (`message`, `joined`, `left`,
/// `not_sent`, `maybe_not_sent`, `restarted`, `let_in_again`,
/// `not_passed_on`, `older_chats_let_go`) and that kind's values, a message's
/// `number` (`{chat, sender, counter}`: an object with the number of one
/// printed before takes its place), where it is (`order` and `at` as the machine gave them,
/// `passed_on_by`, or `after` for a message never sent), and its line.
pub fn object(entry: &Entry, name_of: NameOf<'_>) -> Value {
    let device_of = |key: &DeviceKey| device(&name_of(key));
    let mut o = match &entry.what {
        Happened::Message { number, sent_at, text, terminal } => json!({
            "kind": "message", "sender": device_of(&number.sender), "sent_at": sent_at, "text": text,
            "terminal": terminal
        }),
        Happened::NotSent { sent_at, text, terminal, .. } => {
            json!({ "kind": "not_sent", "sent_at": sent_at, "text": text, "terminal": terminal })
        }
        Happened::MaybeNotSent { sent_at, text, terminal, .. } => {
            json!({ "kind": "maybe_not_sent", "sent_at": sent_at, "text": text, "terminal": terminal })
        }
        Happened::Joined { device, added_by } => {
            json!({ "kind": "joined", "device": device_of(device), "added_by": device_of(added_by) })
        }
        Happened::Left { device, by } => {
            let (removed_by, by) = match by {
                Remover::Machine => ("machine", Value::Null),
                Remover::Device(by) => ("device", device_of(by)),
                Remover::Newcomer => ("newcomer", Value::Null),
            };
            json!({ "kind": "left", "device": device_of(device), "removed_by": removed_by, "by": by })
        }
        Happened::Restarted { let_in_by } => {
            json!({ "kind": "restarted", "let_in_by": let_in_by_object(let_in_by, &device_of) })
        }
        Happened::LetInAgain { by } => json!({ "kind": "let_in_again", "by": let_in_by_object(by, &device_of) }),
        Happened::NotPassedOn { sender, missing } => {
            json!({ "kind": "not_passed_on", "sender": device_of(sender), "missing": missing })
        }
        Happened::OlderChatsLetGo { count } => json!({ "kind": "older_chats_let_go", "count": count }),
    };
    o["number"] = entry.number().map_or(Value::Null, number_object);
    let (order, at, passed_on_by, after) = match entry.placed {
        Placed::Ordered { order, at } => (json!(order), json!(at), Value::Null, Value::Null),
        Placed::PassedOn { by } => (Value::Null, Value::Null, device_of(&by), Value::Null),
        Placed::NotOrdered { after } => (Value::Null, Value::Null, Value::Null, json!(after)),
    };
    o["order"] = order;
    o["at"] = at;
    o["passed_on_by"] = passed_on_by;
    o["after"] = after;
    o["line"] = line(entry, name_of, None).into();
    o
}

/// A message's number as `--json` gives it: its chat's id and its
/// sender's device key in hex, and its sender's counter.
fn number_object(number: &MessageNumber) -> Value {
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    json!({ "chat": hex(&number.chat), "sender": hex(&number.sender), "counter": number.counter })
}

#[cfg(test)]
mod tests;
