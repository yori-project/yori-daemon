//! One attached terminal as a client sees it: its screen and every byte, its
//! redraws, who is here and who drives, its titles, asks and agent reports.

use crate::screen;
use crate::transcript::ScreenRecord;
use anyhow::Result;
use bytes::Bytes;
use std::time::Duration;
use yori_proto::{self as proto, Presence};

/// What a client was shown of a terminal from one redraw on: the redraw
/// (`Attached` or `Screen`), at the screen's size then, and the output
/// after it, up to the next redraw.
pub(crate) struct Stretch {
    pub size: (u16, u16),
    pub redraw: Vec<u8>,
    pub live: Vec<u8>,
}

/// One terminal as this client was shown it.
pub(crate) struct TermView {
    pub screen: screen::Screen,
    /// Every byte the daemon showed for it, across attaches, for "never saw".
    pub log: Vec<u8>,
    /// What it was shown, redraw by redraw.
    pub stretches: Vec<Stretch>,
    /// How many times it was redrawn after falling behind (`Screen`).
    pub redraws: usize,
    pub presence: Option<Presence>,
    pub presence_history: Vec<(Duration, Presence)>,
    pub titles: Vec<(Duration, String)>,
    /// Members who asked this client (as driver) for control, in order.
    pub asked_by: Vec<u64>,
    /// How this client's asks ended, in order.
    pub ask_ended: Vec<proto::AskOutcome>,
    /// The asks of this client (as driver) that ended, and how.
    pub withdrawn: Vec<(u64, proto::AskOutcome)>,
    /// `Some(code)` once the program ended.
    pub ended: Option<Option<u32>>,
    /// The daemon said the screen it sent was rebuilt from buffered output.
    pub approximate: bool,
    /// The daemon said the terminal was lost (its holder stopped).
    pub lost: bool,
    /// Every agent status the daemon sent for it, in order, across
    /// attaches.
    pub agent: Vec<yori_proto::AgentStatus>,
    /// Who took it into a private session of their own, as its channel
    /// said before the daemon closed it.
    pub taken_private: Option<proto::Person>,
    /// `Attached`'s redraw, while the history asked for with it comes: applied
    /// after the history's last piece.
    pub(super) held: Option<Bytes>,
}

impl TermView {
    pub(super) fn new(cols: u16, rows: u16) -> Result<TermView> {
        Ok(TermView {
            screen: screen::Screen::new(cols, rows)?,
            log: Vec::new(),
            stretches: Vec::new(),
            redraws: 0,
            presence: None,
            presence_history: Vec::new(),
            titles: Vec::new(),
            asked_by: Vec::new(),
            ask_ended: Vec::new(),
            withdrawn: Vec::new(),
            ended: None,
            approximate: false,
            lost: false,
            agent: Vec::new(),
            taken_private: None,
            held: None,
        })
    }

    /// The lead: the connection of the person who drives whose size the
    /// terminal follows (D26).
    pub fn driver(&self) -> Option<u64> {
        self.presence.as_ref().and_then(|p| p.driver)
    }

    /// Connection `me` drives it: its person does (D26: every window of
    /// theirs types).
    pub fn drives(&self, me: u64) -> bool {
        self.presence.as_ref().and_then(|p| p.member(me)).is_some_and(|m| m.driving)
    }

    pub fn record(&self, name: &str) -> ScreenRecord {
        ScreenRecord {
            terminal: name.into(),
            size: self.screen.size(),
            text: self.screen.text(),
            styled: self.screen.styled(),
            titles: self.titles.clone(),
            presence: self.presence_history.clone(),
            ended: self.ended,
        }
    }

    /// A redraw: the screen starts again from it.
    pub(super) fn redrawn(&mut self, bytes: &[u8]) {
        let (cols, rows) = self.screen.size();
        if let Ok(fresh) = screen::Screen::new(cols, rows) {
            self.screen = fresh;
        }
        self.screen.feed(bytes);
        self.log.extend_from_slice(bytes);
        self.stretches.push(Stretch { size: (cols, rows), redraw: bytes.to_vec(), live: Vec::new() });
    }
}
