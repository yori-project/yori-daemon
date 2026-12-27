//! Who is at an attached terminal, as its attachment tells it: who drives,
//! whether this connection leads, who watches, who looks and who asks, in
//! the order the daemon keeps the asks, and
//! which of what the daemon tells is news to this client's person. Every client
//! keeps one per attached terminal and feeds it the attachment's events, so the
//! app's panes and `yori attach` can't disagree about any of it (D27). The news
//! is said in the same words by every client ([`ControlNews::words`]), each
//! naming people and the terminal its own way.
//!
//! Nothing here is decided by a client: the daemon says who drives, who
//! is "you" (protocol 20) and the order of asks, and refuses what may not
//! be done. This only keeps what it said and answers questions about it.

use crate::{AskEnd, ControlHow, ControlNews, Event, Member, Person, Role};

/// Who is at one attached terminal, as its attachment last said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Presence {
    /// Who drives now: this connection while its person drives (from any
    /// window of theirs, D26), else the connection the terminal's size
    /// follows. `None`: nobody, or not told yet ([`Presence::told`]).
    pub driver: Option<Member>,
    /// This connection leads the terminal (D26): its person drives and the
    /// terminal's size follows it. Taken to be so until told otherwise.
    pub lead: bool,
    /// Who watches the terminal (has it attached), the driver among them.
    pub watchers: Vec<Member>,
    /// Who looks at it now.
    pub looking: Vec<Member>,
    /// Who asks its driver to drive: from protocol 20 the
    /// window each asker asked from, in the order the daemon keeps the
    /// asks, the first first; from an older daemon every window of each
    /// person who asks, in the order they joined.
    pub asking: Vec<Member>,
    /// Who drives has been told since this connection attached (again):
    /// until then nobody is known to drive.
    pub told: bool,
    /// Who currently passes a live microphone into this terminal (`None`: nobody).
    pub mic_by: Option<Member>,
    /// Whether a program inside this terminal currently has an uncorked
    /// capture stream open on the virtual microphone.
    pub mic_recording: bool,
}

impl Default for Presence {
    fn default() -> Presence {
        Presence {
            driver: None,
            lead: true,
            watchers: Vec::new(),
            looking: Vec::new(),
            asking: Vec::new(),
            told: false,
            mic_by: None,
            mic_recording: false,
        }
    }
}

/// What a note calls someone: their name, or "someone"
/// where it isn't known (nobody was named, or a member who isn't in the
/// last presence). Every client names people in notes this way.
pub fn called(name: Option<&str>) -> String {
    match name {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => "someone".into(),
    }
}

/// Someone as news names them.
fn person(m: &Member) -> Person {
    Person { name: m.name.clone(), fingerprint: m.fingerprint, is_you: m.is_you, is_this_device: false }
}

impl Presence {
    /// Take in `event`. Whether anything it keeps changed.
    pub fn apply(&mut self, event: &Event) -> bool {
        match event {
            Event::Driver(driver) => {
                let changed = self.driver != *driver || !self.told;
                self.driver = driver.clone();
                self.told = true;
                changed
            }
            Event::Lead(lead) => std::mem::replace(&mut self.lead, *lead) != *lead,
            Event::Watchers(watchers) => replace(&mut self.watchers, watchers),
            Event::Looking(looking) => replace(&mut self.looking, looking),
            Event::Asking(asking) => replace(&mut self.asking, asking),
            Event::MicBy(who) => {
                if self.mic_by == *who {
                    false
                } else {
                    self.mic_by = who.clone();
                    true
                }
            }
            Event::MicRecording(recording) => std::mem::replace(&mut self.mic_recording, *recording) != *recording,
            // Nobody is known to drive or ask any more: the terminal ended,
            // the attachment did, or it is being attached again.
            Event::Exited(_) | Event::Lost | Event::Reconnecting | Event::Detached(_) => {
                let changed = self.driver.is_some()
                    || !self.asking.is_empty()
                    || self.told
                    || self.mic_by.is_some()
                    || self.mic_recording;
                self.driver = None;
                self.asking.clear();
                self.told = false;
                self.mic_by = None;
                self.mic_recording = false;
                changed
            }
            _ => false,
        }
    }

    /// This client's person drives (D26: from any window of theirs).
    pub fn is_driving(&self) -> bool {
        self.driver.as_ref().is_some_and(|m| m.is_you)
    }

    /// This connection leads: its person drives and the terminal's size
    /// follows this window (D26). A window whose person drives from
    /// another fits the terminal as a watcher does.
    pub fn leads(&self) -> bool {
        self.is_driving() && self.lead
    }

    /// This client's person asks to drive now (from any window of theirs).
    pub fn is_asking(&self) -> bool {
        self.asking.iter().any(|m| m.is_you)
    }

    /// Those who ask this client's person, the driver, to drive, the first
    /// first: one per person (the window each asked from, in the order the
    /// daemon keeps the asks, from protocol 20; from an older daemon, one
    /// per key, in the order it lists them). None while it doesn't drive.
    pub fn askers(&self) -> Vec<&Member> {
        if !self.is_driving() {
            return Vec::new();
        }
        let mut askers: Vec<&Member> = Vec::new();
        for m in self.asking.iter().filter(|m| !m.is_you) {
            let same = |o: &&Member| o.id == m.id || (o.fingerprint.is_some() && o.fingerprint == m.fingerprint);
            if !askers.iter().any(same) {
                askers.push(m);
            }
        }
        askers
    }

    /// Everyone watching who isn't this client's person: who is here with
    /// them (another window of their own is them, never someone else).
    pub fn others(&self) -> impl Iterator<Item = &Member> {
        self.watchers.iter().filter(|m| !m.is_you)
    }

    /// This client's person's role in the terminal's session, as its
    /// watchers say it (`None` until they are told).
    pub fn role(&self) -> Option<Role> {
        self.watchers.iter().find(|m| m.is_you).map(|m| m.role)
    }

    /// Whether keys typed here reach the program: this client's person
    /// drives, or nobody does and they may drive (`may_drive`: as the
    /// client knows their role), so the first key takes it and is sent
    /// (D26). The daemon decides: a key it doesn't take goes nowhere, and
    /// it says so.
    pub fn takes_typing(&self, may_drive: bool) -> bool {
        self.is_driving() || (self.driver.is_none() && may_drive)
    }

    /// What of `event` is news to this client's person, if anything: taken
    /// before `event` itself is ([`Presence::apply`]), so an ask turned down
    /// names whoever drives as the daemon last said.
    pub fn news(&self, event: &Event) -> Option<ControlNews> {
        let you = |p: &Option<Person>| p.as_ref().is_some_and(|p| p.is_you);
        let driver = || self.driver.as_ref().filter(|m| !m.is_you).map(person);
        match event {
            Event::ControlMoved(m) => match (&m.how, you(&m.from), you(&m.to)) {
                (ControlHow::Took, true, false) => Some(ControlNews::Took { by: m.to.clone() }),
                (ControlHow::Handed { by }, _, true) if !by.is_you => Some(ControlNews::HandedYou { by: by.clone() }),
                (ControlHow::HandedBack, false, true) => Some(ControlNews::HandedBack { by: m.from.clone() }),
                (ControlHow::Lowered { by, by_an_owner }, true, _) => {
                    Some(ControlNews::MadeViewer { by: by.clone(), by_an_owner: *by_an_owner })
                }
                (ControlHow::Ended, _, _) => None,
                (_, false, false) if m.from.is_some() && m.to.is_none() => Some(ControlNews::NobodyDrives),
                _ => None,
            },
            Event::AskEnded(how) => match how {
                AskEnd::TurnedDown { by } => Some(ControlNews::TurnedDown { by: by.clone().or_else(driver) }),
                AskEnd::Unanswered => Some(ControlNews::Unanswered { driver: driver() }),
                AskEnd::Moved(to) => Some(ControlNews::AskMoved { to: person(to) }),
                // Driving says it (who drives changes); a cancel was this
                // person's own; an ask that ended as nobody drives any more
                // is said by how control moved.
                AskEnd::Handed | AskEnd::Cancelled | AskEnd::Ended => None,
            },
            Event::AskWithdrawn { by, how: AskEnd::Unanswered } => {
                Some(ControlNews::AskerUnanswered { by: person(by) })
            }
            _ => None,
        }
    }
}

/// Replace `kept` with `told`: whether it changed.
fn replace(kept: &mut Vec<Member>, told: &[Member]) -> bool {
    if kept.as_slice() == told {
        return false;
    }
    *kept = told.to_vec();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ControlMove, Fingerprint, MemberId};

    fn member(id: u64, name: &str, role: Role, you: bool) -> Member {
        Member {
            id: MemberId(id),
            name: name.into(),
            fingerprint: Some(Fingerprint([id as u8; 8])),
            role,
            is_you: you,
            counted_as: None,
            this_connection: false,
        }
    }

    fn moved(from: Option<&Member>, to: Option<&Member>, how: ControlHow) -> Event {
        Event::ControlMoved(ControlMove { from: from.map(person), to: to.map(person), how })
    }

    #[test]
    fn nobody_is_known_to_drive_until_told_and_with_nobody_driving_a_key_takes_it() {
        let mut p = Presence::default();
        assert!(!p.told && !p.is_driving() && !p.leads());
        let me = member(1, "me", Role::Owner, true);
        p.apply(&Event::Watchers(vec![me.clone()]));
        assert_eq!(p.role(), Some(Role::Owner));
        p.apply(&Event::Driver(None));
        assert!(p.takes_typing(true) && !p.takes_typing(false), "nobody drives: a key takes it if they may drive");
        p.apply(&Event::Driver(Some(me)));
        assert!(p.is_driving() && p.leads());
        // Another window of theirs leads: they drive, this one doesn't lead.
        p.apply(&Event::Lead(false));
        assert!(p.is_driving() && !p.leads());
        // Attached again: nothing is known until told.
        p.apply(&Event::Reconnecting);
        assert!(!p.told && p.driver.is_none() && p.asking.is_empty());
    }

    #[test]
    fn the_askers_are_one_per_person_in_the_daemons_order_and_only_while_driving() {
        let mut p = Presence::default();
        let (me, kai, mia) = (
            member(1, "me", Role::Owner, true),
            member(2, "kai", Role::Editor, false),
            member(3, "mia", Role::Editor, false),
        );
        let kais_other = Member { id: MemberId(9), ..kai.clone() };
        p.apply(&Event::Asking(vec![mia.clone(), kai.clone(), kais_other, me.clone()]));
        assert!(p.askers().is_empty(), "no card while this person doesn't drive");
        assert!(p.is_asking(), "their own window asks");
        p.apply(&Event::Driver(Some(me)));
        let names: Vec<&str> = p.askers().iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["mia", "kai"]);
    }

    #[test]
    fn only_what_someone_else_did_is_news() {
        let mut p = Presence::default();
        let (me, kai) = (member(1, "me", Role::Owner, true), member(2, "kai", Role::Editor, false));
        p.apply(&Event::Driver(Some(kai.clone())));
        // Handed to kai by this person: nothing; handed back: news.
        assert_eq!(p.news(&moved(Some(&me), Some(&kai), ControlHow::Handed { by: person(&me) })), None);
        assert_eq!(
            p.news(&moved(Some(&kai), Some(&me), ControlHow::HandedBack)),
            Some(ControlNews::HandedBack { by: Some(person(&kai)) })
        );
        assert_eq!(
            p.news(&moved(Some(&kai), Some(&me), ControlHow::Handed { by: person(&kai) })),
            Some(ControlNews::HandedYou { by: person(&kai) })
        );
        // This person taking back from another window of theirs: nothing.
        assert_eq!(p.news(&moved(Some(&kai), Some(&me), ControlHow::Took)), None);
        assert_eq!(
            p.news(&moved(Some(&me), Some(&kai), ControlHow::Took)),
            Some(ControlNews::Took { by: Some(person(&kai)) })
        );
        assert_eq!(p.news(&moved(Some(&kai), None, ControlHow::Released)), Some(ControlNews::NobodyDrives));
        assert_eq!(p.news(&moved(Some(&me), None, ControlHow::Released)), None, "this person stopped");
        assert_eq!(p.news(&moved(Some(&kai), None, ControlHow::Ended)), None);
        assert_eq!(
            p.news(&moved(Some(&me), None, ControlHow::Lowered { by: None, by_an_owner: true })),
            Some(ControlNews::MadeViewer { by: None, by_an_owner: true })
        );
        // How an ask ended: turned down by whoever drives, unless named.
        assert_eq!(
            p.news(&Event::AskEnded(AskEnd::TurnedDown { by: None })),
            Some(ControlNews::TurnedDown { by: Some(person(&kai)) })
        );
        assert_eq!(
            p.news(&Event::AskEnded(AskEnd::Unanswered)),
            Some(ControlNews::Unanswered { driver: Some(person(&kai)) })
        );
        for quiet in [AskEnd::Handed, AskEnd::Cancelled, AskEnd::Ended] {
            assert_eq!(p.news(&Event::AskEnded(quiet)), None);
        }
        let withdrawn = Event::AskWithdrawn { by: kai.clone(), how: AskEnd::Unanswered };
        assert_eq!(p.news(&withdrawn), Some(ControlNews::AskerUnanswered { by: person(&kai) }));
        assert_eq!(p.news(&Event::AskWithdrawn { by: kai, how: AskEnd::Cancelled }), None);
    }
}
