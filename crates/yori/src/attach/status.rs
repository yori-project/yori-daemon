//! The window's status line, its title: who is here and who drives, the
//! program's own title and its agent's state, and a note, in the command
//! line's words.

use super::shown::Shown;
use anyhow::Result;
use std::io::Write;
use yori_client::{ControlNews, Event, Fingerprint, Member, Person, Presence, Role};

/// The longest program title shown in the status, in characters.
const MAX_PROGRAM_TITLE: usize = 60;

/// The window's status line: who is here as the client crate keeps it, and a
/// note, in the command line's words.
pub(super) struct Status {
    /// What the person called the terminal: `pair`, `pair/tests`, `pair
    /// on studio`.
    shown: String,
    /// The other machine it is on, if it isn't this one.
    pub(super) machine: Option<String>,
    pub(super) presence: Presence,
    pub(super) note: Option<String>,
    /// The note the dials last put up: another line of theirs may replace
    /// it, as no other note may be.
    dials_note: Option<String>,
    /// Its connection ended, and it isn't attached again yet.
    pub(super) reconnecting: bool,
    /// Its terminal's agent state for this person, while its program
    /// reports.
    pub(super) agent: Option<yori_client::agents::State>,
}

impl Status {
    pub(super) fn new(shown: String, machine: Option<String>) -> Status {
        let (note, dials_note) = (None, None);
        Status { shown, machine, presence: Presence::default(), note, dials_note, reconnecting: false, agent: None }
    }

    /// Take in what the attachment said: who is here, and the note it
    /// leaves. Whether the line may have changed.
    pub(super) fn hear(&mut self, event: &Event) -> bool {
        // What of control is news, as the client crate decides for every
        // client, taken before the event itself.
        let news = self.presence.news(event);
        let said = matches!(event, Event::Driver(_) | Event::Watchers(_) | Event::Asking(_)).then(|| self.said());
        let moved = self.presence.apply(event);
        if let Some(news) = news {
            self.note = Some(self.word(&news));
            return true;
        }
        if let Some(note) = self.note_of(event) {
            self.note = Some(note);
            return true;
        }
        match event {
            // A presence the title shows: the note it follows has had its
            // say. One it doesn't (the same person driving from another
            // window, another window of yours) comes with the very move a
            // note says, so the note stays (S-068).
            Event::Driver(_) | Event::Watchers(_) | Event::Asking(_) => {
                if said.is_some_and(|said| said != self.said()) {
                    self.note = None;
                }
                moved
            }
            Event::Reachable => {
                self.note = None;
                true
            }
            // Never in the title, and come with the very move a note says
            // (handed back, the lead goes to another window, the terminal
            // takes its size and her pane looks): S-068 saw such a note
            // last 80 ms, then 30 ms. The line says the size apart.
            Event::Lead(_) | Event::Size { .. } | Event::Looking(_) => true,
            Event::ControlRequested(_) => true,
            Event::Reconnecting => {
                self.reconnecting = true;
                self.note = Some(match &self.machine {
                    None => "the daemon is restarting: reconnecting".into(),
                    Some(machine) => format!("not connected to {machine}: reconnecting"),
                });
                true
            }
            Event::Redraw(_) => {
                if std::mem::take(&mut self.reconnecting) {
                    self.note = None;
                }
                true
            }
            _ => moved,
        }
    }

    /// The note an event puts up by itself, if it is one that does.
    fn note_of(&self, event: &Event) -> Option<String> {
        match event {
            Event::KeysGoNowhere { .. } => Some(self.keys_go_nowhere()),
            Event::NotNow { by, seconds } => {
                Some(yori_client::not_now_words(&yori_client::called(Some(&by.name)), *seconds))
            }
            Event::Approximate => Some("screen rebuilt after a daemon restart: older lines may be missing".into()),
            Event::Unreachable => {
                let shown = &self.shown;
                Some(format!("{shown} is unreachable: its holder isn't answering; the daemon keeps trying to reach it"))
            }
            Event::InputTakenAgain(why) | Event::InputRefused(why) | Event::Error(why) => Some(why.clone()),
            _ => None,
        }
    }

    /// A line the dials said: the note, unless one is up already (who is
    /// here, keys or input), which it never replaces. Whether the line
    /// changed. Every line reaches the log anyway (`crate::saying`).
    pub(super) fn dials_said(&mut self, line: String) -> bool {
        if self.note.is_some() && self.note != self.dials_note {
            return false;
        }
        (self.note, self.dials_note) = (Some(line.clone()), Some(line));
        true
    }

    /// Keys typed here reach the program: its person drives, or nobody
    /// does and they may drive, so the first key takes it (D26). Never
    /// before who drives has been told.
    pub(super) fn takes_typing(&self) -> bool {
        let may_drive = self.presence.role().is_some_and(|r| r != Role::Viewer);
        self.presence.is_driving() || (self.presence.told && self.presence.takes_typing(may_drive))
    }

    /// `name` as shown beside the others watching: as the client crate
    /// calls someone (`someone` where it isn't known, as the app says), with
    /// their key's whole fingerprint when another of them has the same name,
    /// since that is where someone decides whom to hand control to.
    fn label(&self, name: &str, fingerprint: Option<Fingerprint>) -> String {
        let called = yori_client::called(Some(name));
        let twins = self.presence.watchers.iter().filter(|m| m.name == name && m.fingerprint != fingerprint).count();
        match fingerprint {
            Some(f) if twins > 0 && !name.is_empty() => format!("{called} ({f})"),
            _ => called,
        }
    }

    fn member(&self, m: &Member) -> String {
        self.label(&m.name, m.fingerprint)
    }

    /// Someone news names, or `someone` where it names nobody.
    fn person(&self, p: Option<&Person>) -> String {
        p.map_or_else(|| yori_client::called(None), |p| self.label(&p.name, p.fingerprint))
    }

    /// The news, in the client crate's words, naming people
    /// by their labels and the terminal as the person called it.
    fn word(&self, news: &ControlNews) -> String {
        news.words(|p| self.person(p), &self.shown)
    }

    /// What a key typed while someone else drives says (D26).
    pub(super) fn keys_go_nowhere(&self) -> String {
        let p = &self.presence;
        match (p.driver.as_ref(), p.role()) {
            (_, Some(Role::Viewer)) => "you're watching: viewers can't drive".into(),
            (Some(d), Some(Role::Owner)) => format!("{} drives: your keys go nowhere · ^] t take", self.member(d)),
            // Asking already: `^] t` again cancels.
            (Some(d), _) if p.is_asking() => format!("{} drives: your keys go nowhere · ^] t cancels", self.member(d)),
            (Some(d), _) => format!("{} drives: your keys go nowhere · ^] t ask", self.member(d)),
            (None, _) => "nobody drives: type to drive".into(),
        }
    }

    /// `yori pair · make · Working · alice drives · with alice · ^] ?
    /// keys`: the terminal as the person called it, the program's own
    /// title if it set one, its agent's state while it reports, who drives, who
    /// else watches it, the screen's size when the window isn't, whoever asks
    /// to drive, and a note (or the keys hint).
    pub(super) fn line(&self, shown: &Shown) -> String {
        let mut parts = vec![format!("yori {}", self.shown)];
        if let Some(title) = shown.copy.title().as_deref().and_then(program_title) {
            parts.push(title);
        }
        if let Some(state) = self.agent {
            parts.push(state.label().into());
        }
        let p = &self.presence;
        if p.told {
            parts.extend(self.who());
            let (cols, rows) = shown.size();
            if shown.crop.is_some() {
                parts.push(format!("screen is {cols}×{rows}, cropped"));
            } else if !p.leads() && shown.window != (cols, rows) {
                parts.push(format!("screen is {cols}×{rows}"));
            }
            parts.extend(self.asks());
        }
        parts.push(self.note.clone().unwrap_or_else(|| "^] ? keys".into()));
        parts.join(" · ")
    }

    /// Who drives, and who else watches, as the title says them.
    fn who(&self) -> Vec<String> {
        let p = &self.presence;
        let mut parts = vec![match &p.driver {
            _ if p.is_driving() => "you drive".into(),
            Some(d) => format!("{} drives", self.member(d)),
            None => "nobody drives · type to drive".into(),
        }];
        // Those watching this terminal: the session's other members
        // aren't looking at it. Another window of this person's is you
        // (D26), as the client crate says.
        let others: Vec<String> = p.others().map(|m| self.member(m)).collect();
        if !others.is_empty() {
            parts.push(format!("with {}", others.join(", ")));
        }
        parts
    }

    /// The ask the title shows: whoever asks this person, the driver, or
    /// their own ask of the driver.
    fn asks(&self) -> Option<String> {
        let p = &self.presence;
        let askers = p.askers();
        if let Some(first) = askers.first() {
            let more = askers.len() - 1;
            let and = if more > 0 { format!(" (and {more} more)") } else { String::new() };
            Some(format!("{}{and} asks to drive: ^] y", self.member(first)))
        } else if p.is_asking()
            && let Some(d) = &p.driver
        {
            Some(format!("asked {}: ^] t cancels", self.member(d)))
        } else {
            None
        }
    }

    /// What the title says of who is here, with this person's role (what
    /// their keys may do, which a note words): a presence that changes it
    /// is news to the title, and the note before it has had its say.
    fn said(&self) -> (bool, Vec<String>, Option<String>, Option<Role>) {
        (self.presence.told, self.who(), self.asks(), self.presence.role())
    }

    pub(super) fn show(&self, out: &mut impl Write, shown: &Shown) -> Result<()> {
        let line: String = self.line(shown).chars().filter(|c| !c.is_control()).collect();
        write!(out, "\x1b]0;{line}\x07")?;
        out.flush()?;
        Ok(())
    }
}

/// The program's title as the status shows it: printable, trimmed and
/// shortened, or `None` if that leaves nothing.
fn program_title(title: &str) -> Option<String> {
    let clean: String = title.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return None;
    }
    let mut short: String = clean.chars().take(MAX_PROGRAM_TITLE).collect();
    if clean.chars().count() > MAX_PROGRAM_TITLE {
        short.push('…');
    }
    Some(short)
}

#[cfg(test)]
mod tests;
