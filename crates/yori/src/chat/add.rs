//! Letting a waiting device into a session's chat by hand: a device no client
//! of this home let in (one `yori connect` let in, say) waits until a person at
//! an owner's device adds it, naming it by its name here or its fingerprint,
//! which is shown whole before they say yes. It ends once the device is in the
//! chat and passed the chat this home keeps, saying how that went.

use super::named::{Among, named_one};
use super::outcome::{done, refused};
use super::{Opened, printed, words};
use crate::orchestrate::{Ended, println_unless_json};
use serde_json::json;
use yori_client::chat::{DeviceKey, HeldBack};
use yori_client::picked::{Picked, picked};
use yori_client::session_chat::{ChatEvent, DeviceName, Entry, Happened, Passing};

/// Whether the person is asked before the device is let in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Confirm {
    /// Asked `[y/N]`, on stderr.
    Ask,
    /// They said yes already (`--yes`).
    Given,
}

/// `yori chat <session> --add <device> [--yes]`: exit 0 once the device
/// is in the chat and passed all of the chat this home keeps, by this
/// client or another of this home (or by the device that let it in
/// first); 1 when it wasn't added, or the passing didn't end whole. While
/// the machine isn't answering it waits for it, saying so: the pass goes
/// on once it answers again.
pub async fn add(mut opened: Opened, who: &str, confirm: Confirm) -> Ended {
    let session = opened.session.clone();
    let status = match opened.up_to_date().await {
        Ok(status) => status,
        Err(ended) => return ended,
    };
    if let Some(why) = words::standing(status.standing, &session) {
        return refused(why.why, why.words, &session);
    }
    if let Some(words) = held_back_one(&status.held_back, who, &|device| opened.names.of_device(device), &session) {
        return refused("held_back", words, &session);
    }
    let device = match named_one(&status.waiting, who, &|device| opened.names.of_device(device), Among::Waiting) {
        Ok(device) => device,
        Err(words) => return refused("not_waiting", words, &session),
    };
    let shown = whole(&opened.names.of_device(&device));
    let question = format!(
        "let {shown} into {session}'s chat? It reads everything said there from then on, \
         and this home passes it the chat it keeps."
    );
    match confirm == Confirm::Given || asked(&question) {
        true => let_in(opened, device, &shown).await,
        false => refused("not_confirmed", "nothing was changed".into(), &session),
    }
}

/// A device shown for a person to decide about: its name, if any, and its
/// whole fingerprint.
pub(super) fn whole(name: &DeviceName) -> String {
    let called = name.name.as_deref().map_or(String::new(), |called| format!("{} ", yori_client::peer_text(called)));
    format!("{called}({})", name.fingerprint)
}

/// Asks `question` `[y/N]` on stderr (stdout is the command's, `--json`'s
/// object there): only `y` is yes; nothing read, or a read that fails, is
/// no.
pub(super) fn asked(question: &str) -> bool {
    eprint!("{question} [y/N] ");
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok() && crate::trust::is_yes(&answer)
}

/// Adds `device`, then follows the chat until it is in and passed the
/// chat, or isn't to be.
async fn let_in(mut opened: Opened, device: DeviceKey, shown: &str) -> Ended {
    let session = opened.session.clone();
    match opened.chat.add(device).await {
        Ok(Ok(())) => {}
        Ok(Err(not_added)) => {
            let why = words::not_added(&not_added, shown, &session);
            return refused(why.why, why.words, &session);
        }
        Err(error) => return opened.why_over(&error).await,
    }
    let this_home = opened.names.this_home();
    follow(opened, Adding { device, shown, this_home }, false).await
}

/// Follows the chat until `adding`'s device is in it and passed the chat
/// this home keeps, by this client or another of the home (or by the
/// device that let it in first), or isn't to be; `joined` once this home
/// added it. A pass not finished yet goes on from the next status: asked
/// again then.
pub(super) async fn follow(mut opened: Opened, adding: Adding<'_>, joined: bool) -> Ended {
    let mut joined = joined;
    if joined && let Some(ended) = adding.passed(opened.chat.passing(adding.device).await, &opened) {
        return ended;
    }
    loop {
        let Some(event) = opened.chat.next().await else {
            return refused("closed", format!("{}'s chat closed", opened.session), &opened.session);
        };
        let looked_again = matches!(event, ChatEvent::Status(_) | ChatEvent::UpToDate);
        match adding.on(event, &opened) {
            Step::Ended(ended) => return ended,
            Step::Joined => joined = true,
            Step::On if joined && looked_again => {}
            Step::On => continue,
        }
        if let Some(ended) = adding.passed(opened.chat.passing(adding.device).await, &opened) {
            return ended;
        }
    }
}

/// An add under way: the device, as it is shown, and this home's.
pub(super) struct Adding<'a> {
    pub(super) device: DeviceKey,
    pub(super) shown: &'a str,
    pub(super) this_home: DeviceKey,
}

/// What an event means for an add under way.
enum Step {
    /// It is over, saying so.
    Ended(Ended),
    /// This home's add was kept: it is in the chat.
    Joined,
    /// Nothing yet.
    On,
}

impl Adding<'_> {
    fn on(&self, event: ChatEvent, opened: &Opened) -> Step {
        let session = &opened.session;
        match event {
            ChatEvent::Kept(Entry { what: Happened::Joined { device, added_by }, .. }) if device == self.device => {
                match added_by == self.this_home {
                    true => Step::Joined,
                    false => Step::Ended(self.added_first_by(added_by, opened)),
                }
            }
            ChatEvent::AddGivenUp { device } if device == self.device => Step::Ended(refused(
                "given_up",
                format!("{} wasn't let in: it no longer waits, or its add couldn't be made again", self.shown),
                session,
            )),
            ChatEvent::Away => {
                super::outcome::said(&format!(
                    "{session}'s machine isn't answering: waiting for it, to let {who} in and pass it the chat \
                     (Ctrl-C leaves letting {who} in to this home's next client)",
                    who = self.shown
                ));
                Step::On
            }
            event => opened.over(event).map_or(Step::On, Step::Ended),
        }
    }

    /// Another device's add of it was ordered first: it passes the chat.
    pub(super) fn added_first_by(&self, by: DeviceKey, opened: &Opened) -> Ended {
        let by = opened.names.of_device(&by);
        let words = format!(
            "{} is in {}'s chat: {} let it in first, and passes it the chat",
            self.shown,
            opened.session,
            printed::who(&by)
        );
        println_unless_json(&words);
        done(
            json!({ "outcome": "ok", "session": opened.session, "device": self.device_json(opened), "added_by": printed::device(&by) }),
        )
    }

    /// How passing the chat on went, as this client knows it now; `None`
    /// while it isn't finished (it goes on from the next status).
    fn passed(&self, passing: Result<Passing, yori_client::Error>, opened: &Opened) -> Option<Ended> {
        let (session, shown) = (&opened.session, self.shown);
        let partly = format!(
            "let {shown} into {session}'s chat, but the machine took only part of the chat this home keeps (it left, or can't be passed more)"
        );
        Some(match passing {
            Ok(Passing::Here { whole: true }) => {
                self.done(format!("let {shown} into {session}'s chat, and passed it the chat this home keeps"), opened)
            }
            Ok(Passing::ByAnotherClient) => self.done(
                format!("let {shown} into {session}'s chat; another client of this home passed it the chat"),
                opened,
            ),
            Ok(Passing::Here { whole: false }) => refused("partly_passed", partly, session),
            Ok(Passing::Unfinished) => return None,
            Err(error) => super::outcome::failed(&error, session),
        })
    }

    fn done(&self, words: String, opened: &Opened) -> Ended {
        println_unless_json(&words);
        done(json!({ "outcome": "ok", "session": opened.session, "device": self.device_json(opened) }))
    }

    fn device_json(&self, opened: &Opened) -> serde_json::Value {
        printed::device(&opened.names.of_device(&self.device))
    }
}

/// Why the device `typed` names can't be let in now, if it is one held
/// back from being let in again: when it can be, by this machine's
/// clock, from the time its hold had left.
fn held_back_one(held: &[HeldBack], typed: &str, name_of: printed::NameOf<'_>, session: &str) -> Option<String> {
    let names: Vec<(HeldBack, DeviceName)> = held.iter().map(|held| (*held, name_of(&held.device))).collect();
    let Picked::One((held, name)) =
        picked(&names, typed, |(_, name)| name.name.as_deref(), |(_, name)| name.fingerprint.hex())
    else {
        return None;
    };
    let from = words::from_now(held.remaining);
    Some(format!("{} can be let in again from {from}: it said it couldn't follow {session}'s chat", whole(name)))
}

#[cfg(test)]
mod tests;
