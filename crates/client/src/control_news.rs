//! What of control is news to a client's person, and
//! the sentences that say it, written once here so the app and `yori
//! attach` say the same. Each client names people and the terminal its
//! own way, and passes that naming in.

use crate::Person;

/// What the daemon told that is news to this client's person: what someone else
/// did to control of the terminal, and how an ask ended that nothing else
/// shows. What this person did, from this window or another, is never news. Its
/// words are [`ControlNews::words`], the same for every client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlNews {
    /// Someone took control from this person (`by`: who drives now).
    Took {
        /// Who took it, if the daemon named them.
        by: Option<Person>,
    },
    /// Someone else handed this person control.
    HandedYou {
        /// Who handed it.
        by: Person,
    },
    /// The person this one handed control to handed it back.
    HandedBack {
        /// Who handed it back, if the daemon named them.
        by: Option<Person>,
    },
    /// This person, driving, was made a Viewer: they watch now.
    MadeViewer {
        /// Who lowered them, when that window is in the session.
        by: Option<Person>,
        /// An Owner of the machine lowered them.
        by_an_owner: bool,
    },
    /// Someone else stopped driving, and nobody drives now: the first key
    /// from anyone who may drive takes it (D26).
    NobodyDrives,
    /// This person's ask was turned down ("Not now"): by whom, as the
    /// daemon named them (protocol 20), else whoever drives.
    TurnedDown {
        /// Who said it, as far as it is known.
        by: Option<Person>,
    },
    /// This person's ask ended unanswered.
    Unanswered {
        /// Whoever drives, as far as it is known.
        driver: Option<Person>,
    },
    /// Someone else drives now, and this person's ask is put to them.
    AskMoved {
        /// Who drives now.
        to: Person,
    },
    /// Someone's ask of this person, the driver, ended unanswered: their
    /// card goes.
    AskerUnanswered {
        /// Who asked.
        by: Person,
    },
}

impl ControlNews {
    /// What this news says to its person, in the boards' words: `person` names
    /// whoever it is about (`None`: the daemon named nobody), and `terminal` is
    /// the terminal as this client calls it.
    pub fn words(&self, person: impl Fn(Option<&Person>) -> String, terminal: &str) -> String {
        match self {
            ControlNews::Took { by } => format!("{} took control", person(by.as_ref())),
            ControlNews::HandedYou { by } => format!("{} handed you control: your keys go here", person(Some(by))),
            ControlNews::HandedBack { by } => format!("{} handed back: you drive", person(by.as_ref())),
            ControlNews::MadeViewer { by, by_an_owner } => {
                made_viewer_words(by.as_ref().map(|by| person(Some(by))), *by_an_owner, terminal)
            }
            ControlNews::NobodyDrives => format!("nobody drives {terminal} now"),
            ControlNews::TurnedDown { by } => format!("{} said not now", person(by.as_ref())),
            ControlNews::Unanswered { driver } => format!("{} didn't answer", person(driver.as_ref())),
            ControlNews::AskMoved { to } => format!("{} drives now: you asked them instead", person(Some(to))),
            // The card goes with the ask (`Asking`); one that ended
            // unanswered is said, so the driver knows it went.
            ControlNews::AskerUnanswered { by } => {
                format!("{} asked to drive: no answer, so the ask ended", person(Some(by)))
            }
        }
    }
}

/// What an ask refused for now says ([`crate::Event::NotNow`]): `by` is
/// the driver who said it, as this client names them, and `seconds` how
/// long until it may ask again.
pub fn not_now_words(by: &str, seconds: u32) -> String {
    format!("{by} said not now: ask again in {seconds} s")
}

/// Being made a viewer, said: who did it, as far as the daemon names them, else
/// whether an Owner did.
fn made_viewer_words(by: Option<String>, by_an_owner: bool, terminal: &str) -> String {
    match (by, by_an_owner) {
        (Some(by), _) => format!("{by} made you a viewer: you watch {terminal}"),
        (None, true) => format!("an owner made you a viewer: you watch {terminal}"),
        (None, false) => format!("you're a viewer now: you watch {terminal}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A naming that marks what it was given, so each sentence shows
    /// where its person and its terminal go.
    fn marked(news: ControlNews) -> String {
        news.words(|p| format!("<{}>", p.map_or("nobody", |p| p.name.as_str())), "<T>")
    }

    fn kai() -> Person {
        Person { name: "kai".into(), fingerprint: None, is_you: false, is_this_device: false }
    }

    #[test]
    fn every_news_is_said_in_one_sentence_naming_its_person_and_terminal() {
        let said = [
            (ControlNews::Took { by: Some(kai()) }, "<kai> took control"),
            (ControlNews::Took { by: None }, "<nobody> took control"),
            (ControlNews::HandedYou { by: kai() }, "<kai> handed you control: your keys go here"),
            (ControlNews::HandedBack { by: Some(kai()) }, "<kai> handed back: you drive"),
            (ControlNews::MadeViewer { by: Some(kai()), by_an_owner: true }, "<kai> made you a viewer: you watch <T>"),
            (ControlNews::MadeViewer { by: None, by_an_owner: true }, "an owner made you a viewer: you watch <T>"),
            (ControlNews::MadeViewer { by: None, by_an_owner: false }, "you're a viewer now: you watch <T>"),
            (ControlNews::NobodyDrives, "nobody drives <T> now"),
            (ControlNews::TurnedDown { by: Some(kai()) }, "<kai> said not now"),
            (ControlNews::Unanswered { driver: None }, "<nobody> didn't answer"),
            (ControlNews::AskMoved { to: kai() }, "<kai> drives now: you asked them instead"),
            (ControlNews::AskerUnanswered { by: kai() }, "<kai> asked to drive: no answer, so the ask ended"),
        ];
        for (news, sentence) in said {
            assert_eq!(marked(news), sentence);
        }
        assert_eq!(not_now_words("<kai>", 30), "<kai> said not now: ask again in 30 s");
    }
}
