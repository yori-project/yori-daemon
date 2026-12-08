//! One channel's messages turned into events, each change told once.

use crate::v17::role;
use crate::{AskEnd, ControlHow, ControlMove, Event, Fingerprint, Member, MemberId, Person, Role, Size};
use bytes::Bytes;
use yori_proto::{self as proto, Presence, ServerMsg};

/// The daemon's words for a terminal whose holder isn't answering.
fn says_unreachable(text: &str) -> bool {
    text.contains(" is unreachable: its holder isn't answering")
}

/// What to do after a message.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum After {
    Carry,
    /// The terminal ended (`Exited`, `Lost`): close the channel.
    End,
    /// The channel closed (`Closed`, after `Close` or `Leave`).
    Closed,
}

/// Turns one channel's messages into events, remembering what it has told
/// the app (size, driver, watchers, unreachable) so each change is told
/// once.
///
/// A channel that caught up is sent `Screen` (and maybe
/// `ScreenApproximate`) and then a `Presence` with the size the screen
/// has, which may have changed in what was dropped. The redraw is held
/// until that presence, so the app hears the new driver and size before
/// the redraw it must apply at that size.
#[derive(Debug, Default)]
pub(super) struct Mapper {
    /// This connection's member id.
    me: u64,
    /// Its daemon tells what only it knows (protocol 20):
    /// who is "you", the order of asks.
    tells: bool,
    size: Option<Size>,
    /// Who it said drives (`None`: it hasn't said yet).
    driver: Option<Option<Member>>,
    /// Whether it said this connection leads (D26).
    lead: Option<bool>,
    watchers: Option<Vec<Member>>,
    /// Who it said looks at the terminal.
    looking: Option<Vec<Member>>,
    /// Who it said asks to drive.
    asking: Option<Vec<Member>>,
    /// The members of the last presence, for naming who asks to drive.
    members: Vec<proto::Present>,
    unreachable: bool,
    /// A redraw waiting for the presence that follows it, and whether it
    /// was said to be approximate.
    held: Option<(Bytes, bool)>,
    /// `Attached`'s redraw, while the history asked for with it comes: told
    /// after the history's last piece.
    before_history: Option<Bytes>,
    /// The last notice on the channel (an `Error` without an id): why it
    /// was closed, if the daemon then closes it unasked (`your access to
    /// pair was removed`).
    pub notice: Option<String>,
    /// The notice, whole, that says the daemon takes this connection's
    /// keys again (`yori_proto::input_taken_again`, for the terminal's
    /// address as `Attached` gave it).
    taken_again: String,
    /// The notice, whole, that one input was refused and nothing stays
    /// refused (`yori_proto::input_refused_once`).
    refused_once: String,
    /// The terminal's address, as `Attached` gave it: what the words for a
    /// notice told as a value name.
    address: String,
}

/// What a channel was attached with, on which connection: what a
/// [`Mapper`] starts from.
pub(super) struct Attaching<'a> {
    /// This connection's member id.
    pub me: u64,
    /// Its daemon tells what only it knows (protocol 20).
    pub tells: bool,
    /// The terminal's address, as `Attached` gave it.
    pub terminal: &'a str,
    /// The terminal's size, across.
    pub cols: u16,
    /// The terminal's size, down.
    pub rows: u16,
    /// Bytes that recreate its screen.
    pub screen: Bytes,
    /// Its history was asked for, and comes next.
    pub history: bool,
}

impl Mapper {
    /// Attached (again): the size, then the redraw; with `history`, the
    /// redraw only after the history that comes next. Everything it told
    /// before is told afresh.
    pub fn attached(&mut self, at: Attaching<'_>) -> Vec<Event> {
        let Attaching { me, tells, terminal, cols, rows, screen, history } = at;
        let (taken_again, refused_once) =
            (yori_proto::input_taken_again(terminal), yori_proto::input_refused_once(terminal));
        let address = terminal.to_string();
        *self = Mapper {
            me,
            tells,
            size: Some(Size::new(cols, rows)),
            taken_again,
            refused_once,
            address,
            ..Mapper::default()
        };
        if history {
            self.before_history = Some(screen);
            return vec![Event::Size { cols, rows }];
        }
        vec![Event::Size { cols, rows }, Event::Redraw(screen)]
    }

    pub fn message(&mut self, msg: ServerMsg) -> (Vec<Event>, After) {
        // A notice is why only for the `Closed` right after it.
        if !matches!(msg, ServerMsg::Closed | ServerMsg::Error { id: None, .. }) {
            self.notice = None;
        }
        match msg {
            // Before anything else, then the redraw `Attached` brought.
            ServerMsg::History { bytes, last } => {
                let mut events = vec![Event::History(bytes)];
                if last && let Some(screen) = self.before_history.take() {
                    events.push(Event::Redraw(screen));
                }
                (events, After::Carry)
            }
            // Held for the presence that follows it.
            ServerMsg::Screen(bytes) => {
                self.held = Some((bytes, false));
                (Vec::new(), After::Carry)
            }
            ServerMsg::ScreenApproximate => match self.held.as_mut() {
                Some((_, approximate)) => {
                    *approximate = true;
                    (Vec::new(), After::Carry)
                }
                None => (vec![Event::Approximate], After::Carry),
            },
            ServerMsg::Presence(p) => {
                let mut events = self.presence(&p);
                self.release(&mut events);
                (events, After::Carry)
            }
            // Anything else after a redraw (there shouldn't be: the presence
            // comes next) lets it go first, in order.
            msg => {
                let mut events = Vec::new();
                self.release(&mut events);
                let after = self.rest(msg, &mut events);
                (events, after)
            }
        }
    }

    /// The held redraw, if any, onto `events`.
    fn release(&mut self, events: &mut Vec<Event>) {
        // History that didn't end (there shouldn't be: its last piece says
        // so) gives way to its redraw.
        if let Some(screen) = self.before_history.take() {
            events.push(Event::Redraw(screen));
        }
        if let Some((bytes, approximate)) = self.held.take() {
            events.push(Event::Redraw(bytes));
            if approximate {
                events.push(Event::Approximate);
            }
        }
    }

    fn rest(&mut self, msg: ServerMsg, events: &mut Vec<Event>) -> After {
        match msg {
            ServerMsg::Output(bytes) => events.push(Event::Output(bytes)),
            ServerMsg::Error { id: None, message } => self.notice_said(message, events),
            // A request on the channel refused.
            ServerMsg::Error { message, .. } => events.push(Event::Error(message)),
            ServerMsg::Notice(notice) => self.notice_told(notice, events),
            ServerMsg::AgentStatus(status) => events.push(Event::Agent(status)),
            // Taken private: its `Closed` follows, and the
            // attachment's `Detached` says so in words too.
            ServerMsg::TakenPrivate { by } => {
                let by = person(by);
                self.notice = Some(format!("{} moved {} to a private session", by.name, self.address));
                events.push(Event::TakenPrivate { by });
            }
            ServerMsg::Exited { code } => {
                events.push(Event::Exited(code));
                return After::End;
            }
            ServerMsg::Lost => {
                events.push(Event::Lost);
                return After::End;
            }
            ServerMsg::Closed => return After::Closed,
            msg => self.control_news(msg, events),
        }
        After::Carry
    }

    /// A notice on the channel (an `Error` without an id), in the daemon's
    /// words.
    fn notice_said(&mut self, message: String, events: &mut Vec<Event>) {
        if says_unreachable(&message) {
            if !std::mem::replace(&mut self.unreachable, true) {
                events.push(Event::Unreachable);
            }
        } else if message == self.taken_again {
            // News, not a refusal: and it replaces a refusal kept as why,
            // so a `Closed` after it never shows that stale refusal.
            self.notice = None;
            events.push(Event::InputTakenAgain(message));
        } else if message == self.refused_once {
            self.notice = None;
            events.push(Event::InputRefused(message));
        } else {
            // A notice: kept, as why if the channel is then closed unasked.
            self.notice = Some(message.clone());
            events.push(Event::Error(message));
        }
    }

    /// A notice the daemon tells as a value.
    fn notice_told(&mut self, notice: proto::Notice, events: &mut Vec<Event>) {
        match notice {
            proto::Notice::KeysGoNowhere { driver } => events.push(Event::KeysGoNowhere { driver: driver.map(person) }),
            // Input refused or taken again: in the words the daemon said them
            // in before, which the app shows as they were.
            proto::Notice::InputTakenAgain => {
                self.notice = None;
                events.push(Event::InputTakenAgain(self.taken_again.clone()));
            }
            proto::Notice::InputRefusedOnce => {
                self.notice = None;
                events.push(Event::InputRefused(self.refused_once.clone()));
            }
            proto::Notice::InputStopped => events.push(Event::Error(proto::input_stopped(&self.address))),
        }
    }

    /// Who asks to drive, how control moved, and how an ask ended, as the
    /// daemon tells them; nothing for anything else (`Done` for the
    /// channel's requests: what they changed comes as a presence).
    fn control_news(&mut self, msg: ServerMsg, events: &mut Vec<Event>) {
        match msg {
            ServerMsg::ControlRequested { by } => events.push(Event::ControlRequested(self.member(by))),
            // What the daemon tells as values.
            ServerMsg::ControlMoved(m) => events.push(Event::ControlMoved(control_move(m))),
            ServerMsg::Refused { refusal: proto::Refusal::NotNow { by, seconds }, .. } => {
                events.push(Event::NotNow { by: person(by), seconds })
            }
            ServerMsg::AskEnded { outcome } => events.push(Event::AskEnded(self.end(outcome))),
            ServerMsg::AskWithdrawn { by, outcome } => {
                events.push(Event::AskWithdrawn { by: self.member(by), how: self.end(outcome) })
            }
            _ => {}
        }
    }

    /// How an ask ended, in the client's words.
    fn end(&self, outcome: proto::AskOutcome) -> AskEnd {
        match outcome {
            proto::AskOutcome::Handed => AskEnd::Handed,
            proto::AskOutcome::TurnedDown { by } => AskEnd::TurnedDown { by: by.map(person) },
            proto::AskOutcome::Cancelled => AskEnd::Cancelled,
            proto::AskOutcome::Moved { to } => AskEnd::Moved(self.member(to)),
            proto::AskOutcome::Unanswered => AskEnd::Unanswered,
            proto::AskOutcome::Ended => AskEnd::Ended,
        }
    }

    /// Member `id` as the last presence named them: "you" as the daemon
    /// says from protocol 20; from an older one, this
    /// connection, or, while this connection is an Owner, another window
    /// of this machine's owners ([`proto::same_person`]).
    fn member(&self, id: u64) -> Member {
        let owner = |id: u64| self.members.iter().any(|m| m.id == id && m.role == proto::Role::Owner);
        match self.members.iter().find(|m| m.id == id) {
            Some(m) => Member {
                id: MemberId(id),
                name: m.name.clone(),
                fingerprint: m.fingerprint.map(|f| Fingerprint(f.0)),
                role: role(m.role),
                is_you: match self.tells {
                    true => m.you || id == self.me,
                    false => proto::same_person(self.me, owner(self.me), id, owner(id)),
                },
            },
            None => Member {
                id: MemberId(id),
                name: String::new(),
                fingerprint: None,
                role: Role::Editor,
                is_you: id == self.me,
            },
        }
    }

    fn presence(&mut self, p: &Presence) -> Vec<Event> {
        let mut events = Vec::new();
        // A presence follows when an unreachable terminal is reachable again.
        if std::mem::take(&mut self.unreachable) {
            events.push(Event::Reachable);
        }
        self.members = p.members.clone();
        // Who drives first, then who watches, then the size: a new
        // driver's size is theirs. While this connection's person drives
        // (D26: every window of theirs does), it is this connection.
        let mine = p.member(self.me).is_some_and(|m| m.driving);
        let driver = if mine { Some(self.member(self.me)) } else { p.driver.map(|id| self.member(id)) };
        if self.driver.as_ref() != Some(&driver) {
            self.driver = Some(driver.clone());
            events.push(Event::Driver(driver));
        }
        let lead = p.driver == Some(self.me);
        if self.lead != Some(lead) {
            self.lead = Some(lead);
            events.push(Event::Lead(lead));
        }
        let watchers: Vec<Member> = p.watchers().map(|m| self.member(m.id)).collect();
        if self.watchers.as_ref() != Some(&watchers) {
            self.watchers = Some(watchers.clone());
            events.push(Event::Watchers(watchers));
        }
        let looking: Vec<Member> = p.watchers().filter(|m| m.looking).map(|m| self.member(m.id)).collect();
        if self.looking.as_ref() != Some(&looking) {
            self.looking = Some(looking.clone());
            events.push(Event::Looking(looking));
        }
        // From 20, the windows that asked, in the daemon's order of asks;
        // before, every window of each asker.
        let asking: Vec<Member> = match self.tells {
            true => {
                let mut asked: Vec<&proto::Present> = p.watchers().filter(|m| m.ask_order.is_some()).collect();
                asked.sort_by_key(|m| m.ask_order);
                asked.into_iter().map(|m| self.member(m.id)).collect()
            }
            false => p.watchers().filter(|m| m.asking).map(|m| self.member(m.id)).collect(),
        };
        if self.asking.as_ref() != Some(&asking) {
            self.asking = Some(asking.clone());
            events.push(Event::Asking(asking));
        }
        let size = Size::new(p.cols, p.rows);
        if self.size != Some(size) {
            self.size = Some(size);
            events.push(Event::Size { cols: p.cols, rows: p.rows });
        }
        events
    }
}

/// Someone, as control news names them, in the client's types.
pub(crate) fn person(p: proto::Person) -> Person {
    Person { name: p.name, fingerprint: p.fingerprint.map(|f| Fingerprint(f.0)), is_you: p.you }
}

/// How control moved, in the client's types.
pub(crate) fn control_move(m: proto::ControlMove) -> ControlMove {
    let how = match m.how {
        proto::ControlHow::Took => ControlHow::Took,
        proto::ControlHow::Handed { by } => ControlHow::Handed { by: person(by) },
        proto::ControlHow::HandedBack => ControlHow::HandedBack,
        proto::ControlHow::FirstKey => ControlHow::FirstKey,
        proto::ControlHow::Attached => ControlHow::Attached,
        proto::ControlHow::Released => ControlHow::Released,
        proto::ControlHow::DriverLeft => ControlHow::DriverLeft,
        proto::ControlHow::Lowered { by, owner } => ControlHow::Lowered { by: by.map(person), by_an_owner: owner },
        proto::ControlHow::Ended => ControlHow::Ended,
        proto::ControlHow::TakenPrivate { by } => ControlHow::TakenPrivate { by: person(by) },
    };
    ControlMove { from: m.from.map(person), to: m.to.map(person), how }
}
