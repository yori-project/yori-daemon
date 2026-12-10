//! Reading a session's chat: what this home keeps of it
//! and what waited for it at the session's machine, in the chat's order,
//! once the client crate says it is up to date; with `--follow`, then each
//! entry as it is kept, until the chat ends or Ctrl-C. Where this home
//! stands, when it isn't in the chat, is said on stderr as it changes.

use super::outcome::{done, refused, said};
use super::transcript::{ToPrint, Transcript};
use super::{Opened, printed, words};
use crate::orchestrate::Ended;
use yori_client::session_chat::{ChatEvent, Entry, Refused, Standing};

/// What reading does once it is up to date.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// Prints, and ends.
    Once,
    /// Prints, then goes on printing.
    Follow,
}

/// `yori chat <session> [--follow]`: exit 0 once printed while this home
/// is in the chat; 1 when it isn't (what it keeps is printed first), or
/// the chat ended or couldn't be read.
pub async fn read(opened: Opened, reading: Reading, json: bool) -> Ended {
    let printer = Printer { json, transcript: Transcript::new() };
    let mut reader = Reader { printer, standing: None, reading, opened };
    loop {
        let Some(event) = reader.opened.chat.next().await else {
            let session = &reader.opened.session;
            return refused("closed", format!("{session}'s chat closed"), session);
        };
        if let Some(ended) = reader.on(event) {
            return ended;
        }
    }
}

/// A read under way.
struct Reader {
    opened: Opened,
    printer: Printer,
    /// Where this home stood when last told.
    standing: Option<Standing>,
    reading: Reading,
}

impl Reader {
    /// Does what `event` calls for: how the read ended, if it did.
    fn on(&mut self, event: ChatEvent) -> Option<Ended> {
        let session = self.opened.session.clone();
        match event {
            ChatEvent::Kept(entry) => self.printer.kept(entry, &self.opened),
            ChatEvent::Status(status) => self.stands(status.standing),
            ChatEvent::UpToDate => return self.up_to_date(),
            ChatEvent::Refused(refused) => said(&refused_words(&refused, &session)),
            ChatEvent::AddGivenUp { .. } => {}
            // What a later release's item replaced says to a person isn't
            // decided yet: it gets its words with the chat's other notices
            // to the client, and is printed then.
            ChatEvent::Replaced(_) => {}
            ChatEvent::Away => return self.away(),
            ChatEvent::Ended(end) => return Some(self.ended(words::end(&end, &session))),
            ChatEvent::Failed(failure) => return Some(self.ended(words::failure(&failure))),
        }
        None
    }

    /// Where this home stands now: said as it changes once the chat was
    /// printed.
    fn stands(&mut self, standing: Standing) {
        if self.printer.transcript.is_up_to_date() && self.standing != Some(standing) {
            say_standing(standing, &self.opened.session);
        }
        self.standing = Some(standing);
    }

    fn up_to_date(&mut self) -> Option<Ended> {
        self.printer.up_to_date(&self.opened);
        if self.reading == Reading::Once {
            return Some(read_once(self.standing, &self.opened.session));
        }
        if let Some(standing) = self.standing {
            say_standing(standing, &self.opened.session);
        }
        None
    }

    /// The machine isn't answering: a read that ends says so, with what
    /// this home kept; one that follows waits for it.
    fn away(&mut self) -> Option<Ended> {
        let session = &self.opened.session;
        if self.reading == Reading::Follow {
            said(&format!("{session}'s machine isn't answering: waiting for it"));
            return None;
        }
        self.printer.up_to_date(&self.opened);
        let words = format!("{session}'s machine isn't answering: this is what this home kept");
        Some(refused("away", words, session))
    }

    /// The chat ended or failed: what was kept and not yet printed is,
    /// then why.
    fn ended(&mut self, why: words::Why) -> Ended {
        self.printer.up_to_date(&self.opened);
        refused(why.why, why.words, &self.opened.session)
    }
}

/// What a read that ends once up to date came to.
fn read_once(standing: Option<Standing>, session: &str) -> Ended {
    match standing.and_then(|standing| words::standing(standing, session)) {
        Some(why) => refused(why.why, why.words, session),
        None => done(serde_json::Value::Null),
    }
}

/// Says where this home stands, when it isn't in the chat.
fn say_standing(standing: Standing, session: &str) {
    if let Some(why) = words::standing(standing, session) {
        said(&why.words);
    }
}

fn refused_words(refused: &Refused, session: &str) -> String {
    match refused {
        Refused::WelcomeNotExpected { order } => {
            format!("{session}'s machine passed a welcome this home didn't wait for (item {order}): not taken")
        }
        Refused::Item { order, why } => format!(
            "{session}'s machine passed something that didn't prove itself (item {order}): {}",
            yori_client::peer_text(why)
        ),
        Refused::More { count } => {
            format!("{session}'s machine passed {count} more that didn't prove themselves: not taken")
        }
    }
}

/// Prints entries as the transcript says.
struct Printer {
    json: bool,
    transcript: Transcript,
}

impl Printer {
    fn kept(&mut self, entry: Entry, opened: &Opened) {
        if let Some(to_print) = self.transcript.kept(entry) {
            self.print(&to_print, opened);
        }
    }

    fn up_to_date(&mut self, opened: &Opened) {
        for to_print in self.transcript.up_to_date() {
            self.print(&to_print, opened);
        }
    }

    fn print(&self, to_print: &ToPrint, opened: &Opened) {
        let name_of = |device: &yori_client::chat::DeviceKey| opened.names.of_device(device);
        let line = match (to_print, self.json) {
            (ToPrint::New(entry) | ToPrint::InPlace { entry, .. }, true) => {
                printed::object(entry, &name_of).to_string()
            }
            (ToPrint::New(entry), false) => printed::line(entry, &name_of, terminal_width()),
            (ToPrint::InPlace { entry, replaces }, false) => {
                printed::line_in_place(entry, replaces, &name_of, terminal_width())
            }
        };
        println!("{line}");
    }
}

/// How wide stdout is, when it is a terminal (asked at each print: it may
/// be resized while following): what a line is wrapped at.
fn terminal_width() -> Option<usize> {
    use std::io::IsTerminal as _;
    std::io::stdout().is_terminal().then(|| usize::from(crate::term_size().0))
}
