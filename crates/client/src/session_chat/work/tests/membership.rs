//! One rule for "membership over": whichever typed
//! signal says this home's role in a session is over (the session's end
//! or the role's loss told on a watch, a watch or request by the
//! session's id refused, or the machine cutting this home off), its chat
//! is given up the same way and leaves the same files.

use super::unsent::{ben_entries, maybe_not_sent, seal};
use super::{Machine, TestHome};
use crate::session_chat::folder::chat_folder::hex;
use crate::session_chat::work::step::Step;
use std::path::Path;

/// The signals, as the steps they come to.
#[derive(Debug, Clone, Copy)]
enum Signal {
    /// `ChatEnded(SessionEnded)`, `ChatEnded(NoRole)`, a watch or request
    /// by the session's id refused `NoSession`: the runner's `session_gone`.
    OnTheWatch,
    /// The machine cuts this home off: every session of it.
    CutOff,
}

/// Ben, in the chat with a message set aside, given the session up as
/// `signal` says: the files left, every id told as what it is, and the
/// messages kept as maybe not sent.
fn left_by(signal: Signal) -> (Vec<String>, Vec<String>) {
    let mut machine = Machine::new();
    let ben = machine.let_in();
    seal(&ben, ben.place.client, "set aside as the role ended");
    let chat = machine.chat.clone();
    ben.step(|step| over(step, signal)).unwrap();
    let texts = maybe_not_sent(&ben_entries(&ben)).iter().map(|(_, text)| text.to_string()).collect();
    (files_left(&ben, &chat), texts)
}

fn over(step: &Step<'_>, signal: Signal) -> Result<(), crate::session_chat::events::Failure> {
    match signal {
        Signal::OnTheWatch => step.session_gone(),
        Signal::CutOff => step.machine_gone(),
    }
}

/// Every file of `home`'s chat folder that says something of the session,
/// its chat's id and the device keys told as such, the message ids too.
fn files_left(home: &TestHome, chat: &[u8]) -> Vec<String> {
    let root = home.scratch.0.join("chat");
    let mut left: Vec<String> = walk(&root)
        .into_iter()
        .map(|path| path.strip_prefix(&root).unwrap().to_string_lossy().into_owned())
        .filter(|name| !["key", "lock"].contains(&name.as_str()))
        .filter(|name| !name.starts_with("clients/") && !name.starts_with("key-packages/"))
        .map(|name| name.replace(&hex(chat), "<chat>").replace(&hex(&home.place.machine), "<machine>"))
        .map(|name| match name.rsplit_once("/g") {
            Some((kept, _)) if kept.ends_with("<chat>") => format!("{kept}/g<message>"),
            _ => name,
        })
        .collect();
    left.sort();
    left
}

fn walk(folder: &Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files.extend(walk(&entry.path())),
            Ok(_) => files.push(entry.path()),
            Err(_) => {}
        }
    }
    files
}

#[test]
fn each_typed_signal_that_membership_is_over_leaves_the_same_files() {
    let on_the_watch = left_by(Signal::OnTheWatch);
    assert!(on_the_watch.0.iter().any(|name| name.ends_with("/gone")), "not marked ended: {:?}", on_the_watch.0);
    assert!(
        !on_the_watch.0.iter().any(|name| name.ends_with("/state") || name.ends_with("/chat")),
        "{:?}",
        on_the_watch.0
    );
    assert!(!on_the_watch.0.iter().any(|name| name.ends_with("/waiting")), "{:?}", on_the_watch.0);
    assert_eq!(on_the_watch.1, ["set aside as the role ended"], "not kept as maybe not sent");
    assert_eq!(left_by(Signal::CutOff), on_the_watch, "being cut off left other files");
}
