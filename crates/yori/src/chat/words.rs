//! `yori chat`'s words for where this home stands, how a chat ended and
//! why the machine refused, each with the `why` its `--json` names it by:
//! what a person reads, and what a script branches on.

use yori_client::chat::{End, Refusal, WhyWaits};
use yori_client::session_chat::{Failure, NotAdded, NotRemoved, NotSent, Standing};

/// Why something wasn't done, as `--json` names it, and in words.
pub struct Why {
    pub why: &'static str,
    pub words: String,
}

fn why(why: &'static str, words: String) -> Why {
    Why { why, words }
}

/// Where this home stands in `session`'s chat, when it isn't in it.
pub fn standing(standing: Standing, session: &str) -> Option<Why> {
    Some(match standing {
        Standing::Inside => return None,
        Standing::Waiting => why(
            "waiting",
            format!(
                "this home isn't in {session}'s chat yet: it waits to be let in by a device of an owner of \
                 {session}'s machine (the one that invited you lets you in while its `yori invite`, app or \
                 `yori chat` runs)"
            ),
        ),
        Standing::Unopened => why(
            "unopened",
            format!(
                "{session} has no chat yet: only a device of an owner of its machine opens one; \
                 this home waits for one to, then to be let in"
            ),
        ),
        Standing::Behind => why(
            "behind",
            format!(
                "this home fell behind {session}'s chat (something held for it went before it took it): \
                 the machine asks the chat to take it out, and then it is let in afresh"
            ),
        ),
        Standing::Joining => {
            why("joining", format!("this home was let into {session}'s chat, and joins it as its welcome comes"))
        }
        Standing::Offered { by, the_machine } => self::offered(by, the_machine, session),
        Standing::NeedsUpdate => why(
            "needs_update",
            format!("a newer yori wrote this home's state of {session}'s chat: update yori here to follow it"),
        ),
        Standing::MachineWaits { why, .. } => self::waits(why, session),
    })
}

/// A welcome into `session`'s chat that waits for a person here:
/// from `by`, the machine's own device when `the_machine`, and how to
/// accept it.
fn offered(by: [u8; 32], the_machine: bool, session: &str) -> Why {
    let fingerprint = yori_net::key::fingerprint(&by);
    let (short, eight) = (fingerprint.short(), &fingerprint.hex()[..8]);
    let accept = format!("accept it with yori chat {session} --accept {eight}");
    let words = match the_machine {
        true => format!(
            "the machine that relays {session}'s chat ({short}) wants to let this home in: accepting lets it read; {accept}"
        ),
        false => format!("{short} wants to let this home into {session}'s chat: {accept}"),
    };
    why("offered", words)
}

/// The time on this machine's clock `remaining` milliseconds from now, as
/// `14:05` (only the time left was told: no two machines' clocks are
/// compared).
pub fn from_now(remaining: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let at = u64::try_from(now.as_millis()).unwrap_or(u64::MAX).saturating_add(remaining);
    yori_client::history::words::Local::of(at).time()
}

/// That `session`'s machine can't have its chat back now, and why.
fn waits(why: WhyWaits, session: &str) -> Why {
    self::why("waits", format!("{session}'s machine can't have its chat back now ({}): chat waits", because(why)))
}

/// Why a session's chat waits on its machine, in words.
pub fn because(why: WhyWaits) -> &'static str {
    match why {
        WhyWaits::Unreadable => "its disk can't read the chat's files",
        WhyWaits::NewerBuild => "a newer yori kept it: update that machine",
        WhyWaits::Roles => "who has a role there can't be read",
        WhyWaits::RelayKeys => "its relay keys can't be loaded",
    }
}

/// How the chat ended for this client.
pub fn end(end: &End, session: &str) -> Why {
    match end {
        End::NoRole => why("no_role", format!("this home has no role in {session} any more: its chat is over here")),
        End::SessionEnded => {
            why("ended", format!("{session} ended, and its chat with it: what this home kept of it stays 30 days"))
        }
        End::NewKey => why("new_key", "this machine was given a new key: run `yori chat` again".into()),
        End::NoSession => {
            why("no_session", format!("this home has no role in {session} any more: its chat is over here"))
        }
        End::CutOff { why: said } => why("cut_off", format!("{said}: this home's chats there are over")),
        End::Refused(refusal) => self::refusal(refusal, session),
        End::Failed(error) => why(crate::failed_why::failed_why(error), error.to_string()),
    }
}

/// A step of this client's failed beneath.
pub fn failure(failure: &Failure) -> Why {
    why("failed", failure.to_string())
}

/// Why the session's machine refused.
pub fn refusal(refusal: &Refusal, session: &str) -> Why {
    match refusal {
        Refusal::NotThisHome => why(
            "not_this_home",
            "chat from inside a terminal is only for terminals this machine's own user started: \
             this one's starter keeps their chat keys on their own machine, not here"
                .into(),
        ),
        Refusal::OwnersOnly => why(
            "owners_only",
            format!("only a device of an owner of {session}'s machine opens its chat or lets a device in"),
        ),
        Refusal::NotInChat(_) => why("not_in_chat", format!("this home isn't in {session}'s chat")),
        Refusal::NoRole(_) => why("no_role", format!("that device has no role in {session}")),
        Refusal::HeldBack(remaining) => why(
            "held_back",
            format!(
                "that device can be let into {session}'s chat again from {}: it said it couldn't follow it",
                from_now(*remaining)
            ),
        ),
        Refusal::CommitUnknown => why(
            "commit_unknown",
            format!("{session}'s machine records no such commit: this client says it missed it instead"),
        ),
        Refusal::NoKeyPackage => why(
            "no_key_package",
            "the machine holds no key package of that device: it gives more when its app or `yori chat` next runs"
                .into(),
        ),
        Refusal::HoldingTooMuch(most) => why(
            "holding_too_much",
            format!("the machine holds {most} bytes this home sent that others haven't taken yet: try once they have"),
        ),
        Refusal::TooBig(most) => why("too_big", format!("it is over the most the machine takes ({most})")),
        Refusal::StaleEpoch(_) | Refusal::CommitFirst(_) => {
            why("busy", format!("{session}'s chat changed meanwhile: try again"))
        }
        Refusal::MachineFull(_) => {
            why("machine_full", format!("{session}'s machine holds too much chat: say it again later"))
        }
        Refusal::TooManyWaiting(most) => why(
            "too_many_waiting",
            format!("{session}'s chat is full ({most} devices wait to be let in already): open it again later"),
        ),
        Refusal::NotKept => why("not_kept", format!("{session}'s machine couldn't write it down: say it again")),
        Refusal::Waits(why) => self::waits(*why, session),
        Refusal::NoSession => why("no_session", format!("no session called {session:?} here")),
        Refusal::Restarting => why("restarting", format!("{session}'s machine is restarting: try again in a moment")),
        Refusal::NotStuck => why(
            "not_stuck",
            format!("{session}'s chat isn't stuck on its machine: nothing healthy is dropped, and nothing was"),
        ),
        Refusal::ProposalPosted => why(
            "proposal_posted",
            format!(
                "{session}'s machine takes no proposal from a device: a chat is changed by a commit \
                 (this client sent what yori's never does)"
            ),
        ),
        Refusal::NotYoursToRemove(_) => why(
            "owners_only",
            format!("only a device of an owner of {session}'s machine removes a device from its chat"),
        ),
        Refusal::EmptyCommit => why(
            "empty_commit",
            format!(
                "{session}'s machine takes no commit that carries nothing \
                 (this client sent what yori's never does)"
            ),
        ),
        Refusal::SealedChange => why(
            "sealed_change",
            format!(
                "{session}'s machine takes no sealed change: changes go unsealed so it can check them \
                 (this client sent what yori's never does)"
            ),
        ),
        other => why("refused", format!("{session}'s machine refused it: {}", machines_words(other))),
    }
}

/// The refusals no command here leads to in the normal course, in words.
fn machines_words(refusal: &Refusal) -> String {
    match refusal {
        Refusal::Invalid(words) => yori_client::peer_text(words),
        Refusal::NoChat => "the session has no chat".into(),
        Refusal::AlreadyOpen => "the session's chat is open already".into(),
        Refusal::WelcomeMissing | Refusal::NothingAdded => "an add without the device it adds".into(),
        Refusal::OutsideLifetime => "a key package outside its lifetime by the machine's clock".into(),
        other => format!("{other:?}"),
    }
}

/// Why a message wasn't sent: nothing left this client, or nobody can
/// read it.
pub fn not_sent(not_sent: &NotSent, session: &str) -> Why {
    match not_sent {
        NotSent::TooLong => why("too_long", "a message is at most 4 KiB".into()),
        NotSent::NotInChat(standing) => self::standing(*standing, session)
            .unwrap_or_else(|| why("not_in_chat", format!("this home isn't in {session}'s chat"))),
        NotSent::ChatBusy => why("busy", format!("{session}'s chat kept changing while it was sent: try again")),
        NotSent::Refused(refusal) => self::refusal(refusal, session),
        NotSent::Failed(failure) => self::failure(failure),
    }
}

/// Why `who` wasn't taken out of the chat.
pub fn not_removed(not_removed: &NotRemoved, who: &str, session: &str) -> Why {
    match not_removed {
        NotRemoved::NotInChat => why("not_in_chat", format!("{who} isn't in {session}'s chat, or this home isn't")),
        NotRemoved::Yourself => why("yourself", format!("this home can't take its own device out of {session}'s chat")),
        NotRemoved::Busy => why(
            "busy",
            format!("this home is changing who is in {session}'s chat already: try again once that is through"),
        ),
        NotRemoved::Refused(refusal) => self::refusal(refusal, session),
    }
}

/// Why `who` wasn't let in.
pub fn not_added(not_added: &NotAdded, who: &str, session: &str) -> Why {
    match not_added {
        NotAdded::NotWaiting => why("not_waiting", format!("{who} doesn't wait to be let into {session}'s chat")),
        NotAdded::NotInChat => why("not_in_chat", format!("this home isn't in {session}'s chat, so it lets nobody in")),
        NotAdded::Busy => why(
            "busy",
            "this home is letting another device in or changing the chat: try again once that is through".into(),
        ),
        NotAdded::KeyPackage(words) => why(
            "key_package",
            format!("{who}'s key package was refused ({}): nothing was added", yori_client::peer_text(words)),
        ),
        NotAdded::Refused(refusal) => self::refusal(refusal, session),
        NotAdded::Failed(failure) => self::failure(failure),
    }
}

#[cfg(test)]
mod tests {
    use super::refusal;
    use yori_client::chat::{Refusal, WhyWaits};

    #[test]
    fn a_full_waiting_list_a_proposal_and_a_sealed_change_each_have_their_own_words() {
        let said =
            [Refusal::TooManyWaiting(64), Refusal::ProposalPosted, Refusal::SealedChange].map(|r| refusal(&r, "pair"));
        let whys: Vec<&str> = said.iter().map(|said| said.why).collect();
        assert_eq!(whys, ["too_many_waiting", "proposal_posted", "sealed_change"]);
        assert_eq!(said[0].words, "pair's chat is full (64 devices wait to be let in already): open it again later",);
        assert!(said.iter().all(|said| said.words.contains("pair")));
    }

    #[test]
    fn a_change_its_machine_couldnt_write_and_a_chat_it_cant_have_back_say_so() {
        let said = refusal(&Refusal::NotKept, "pair");
        assert_eq!(
            (said.why, said.words.as_str()),
            ("not_kept", "pair's machine couldn't write it down: say it again")
        );
        let said = refusal(&Refusal::Waits(WhyWaits::NewerBuild), "pair");
        assert_eq!(said.why, "waits");
        assert_eq!(
            said.words,
            "pair's machine can't have its chat back now (a newer yori kept it: update that machine): chat waits"
        );
    }

    #[test]
    fn a_drop_of_a_chat_that_isnt_stuck_says_nothing_was_dropped() {
        let said = refusal(&Refusal::NotStuck, "pair");
        assert_eq!(said.why, "not_stuck");
        assert_eq!(said.words, "pair's chat isn't stuck on its machine: nothing healthy is dropped, and nothing was");
    }

    #[test]
    fn a_full_machine_says_to_say_it_again_later_and_an_empty_commit_has_its_own_words() {
        let said = refusal(&Refusal::MachineFull(4096), "pair");
        assert_eq!(
            (said.why, said.words.as_str()),
            ("machine_full", "pair's machine holds too much chat: say it again later")
        );
        assert_eq!(refusal(&Refusal::EmptyCommit, "pair").why, "empty_commit");
    }
}
