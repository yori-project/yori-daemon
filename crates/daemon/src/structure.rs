//! The structure documents (D23): each session's tabs and
//! splits, and this machine's pins and groups, kept here and edited only
//! through the daemon.
//!
//! **Edits are ordered by the daemon.** Each request names ids, never
//! positions ([`Arrange`], [`PinEdit`]); the daemon applies them one at a
//! time, under the sessions' lock (`Sessions::arrange`,
//! `Sessions::edit_pins`), so two that both make sense are both kept (two
//! splits of one pane at once: one after the other), and one that no
//! longer makes sense is refused, saying why: a pane, tab or split that has
//! gone is named with what took it ([`Gone`]: `that pane was closed on
//! desktop`). A refused edit changes nothing. Every result is checked whole
//! against the bounds (`yori_proto::structure::check_structure`,
//! `check_pins`), so an edit past one is refused saying which.
//!
//! **What a session's structure may name**: only that session's listed
//! terminals, each in at most one pane. A pane whose terminal is removed
//! goes from its tab ([`prune`]); a session's structure goes with it.
//!
//! **The file** (`state/structure.state`): every session's
//! tabs and the machine's pins, its file major first (a big-endian `u32`,
//! [`FORMAT`]), then its body ([`body`]), read and written through the
//! keeping helpers, so a rewrite carries every tab, part, pinned item and
//! field a later release of its file major wrote that this one doesn't
//! understand; written atomically (0600) on each change, changes that
//! come while a write waits sharing it; at most [`MAX_FILE`] read or
//! written. A tab or pinned item this release can't show (one holding a
//! part it doesn't understand, or past its bounds) is kept unseen and
//! written back as it was, and what it holds stays taken. One at 0.1.1's
//! number is read once and written at [`FORMAT`] before the daemon
//! answers anyone. One at a newer file major, or needing a feature this
//! build lacks, is left alone (and edits are refused, saying why); one
//! that can't be read is moved aside (`structure.state.corrupt-<seconds>`),
//! and sessions start again with no structure.

pub mod body;
mod dropped;
mod format_1;
mod pins;
mod state_file;
mod tabs;

use crate::{Conn, Daemon, files};
use anyhow::{Result, anyhow, bail};
use body::KeptTabs;
pub use dropped::Dropped;
pub use pins::edit_pins;
pub(crate) use state_file::file_kind;
pub use state_file::{Loaded, file, load, save};
use std::collections::VecDeque;
pub use tabs::{arrange, prune};
use yori_proto::{Arrange, PinEdit, id_address};

/// The structure file's own number, its file major.
pub const FORMAT: u32 = 2;

/// The largest `structure.state` a daemon reads or writes.
pub const MAX_FILE: u64 = 32 << 20;

/// How many ids a document remembers having gone, to say what took them.
const REMEMBERED: usize = 256;

/// What took ids that are no longer in a document, the most recent
/// [`REMEMBERED`] of them: so an edit naming one is refused with what
/// happened (`that pane was closed on desktop`), never silently.
#[derive(Debug, Clone, Default)]
pub struct Gone {
    recent: VecDeque<(u64, &'static str, String)>,
}

impl Gone {
    /// `id`, a `kind` (`pane`, `tab`, `split`, `pin`, `group`), went:
    /// `how` says so after "that pane" (`was closed on desktop`).
    pub fn note(&mut self, id: u64, kind: &'static str, how: String) {
        self.recent.retain(|(i, _, _)| *i != id);
        if self.recent.len() >= REMEMBERED {
            self.recent.pop_front();
        }
        self.recent.push_back((id, kind, how));
    }

    /// The refusal for an edit that names `id`, a `kind` the document
    /// doesn't have (in `place`: a session's name, or "this machine's pins").
    fn missing(&self, kind: &str, id: u64, place: &str) -> anyhow::Error {
        match self.recent.iter().rev().find(|(i, _, _)| *i == id) {
            Some((_, was, how)) => anyhow!("that {was} {how}"),
            None => anyhow!("there is no {kind} {} in {place}", id_address(id)),
        }
    }
}

/// Who an edit is from and what it may name: the session's name, a listed
/// terminal's address by id (`None`: not one of this session's listed
/// terminals), where the edit was made (a device's name, or this
/// machine's: `closed on desktop`), and the session's tabs kept unseen,
/// whose ids and terminals no edit may take.
pub struct Editing<'a> {
    pub session: &'a str,
    pub terminal: &'a dyn Fn(u64) -> Option<String>,
    pub on: &'a str,
    pub kept: &'a KeptTabs,
}

impl Editing<'_> {
    fn terminal(&self, id: u64) -> Result<String> {
        (self.terminal)(id).ok_or_else(|| anyhow!("there is no terminal {} in {}", id_address(id), self.session))
    }
}

impl Daemon {
    /// `Arrange`: one edit to a session's structure,
    /// from an Owner or an Editor of it; a Viewer is refused, saying so.
    /// The role is the one the grant gives now, read under the sessions'
    /// lock as the edit is applied. Answered only once the connection's
    /// subscription has been sent the change (if it subscribed), so the
    /// answer never overtakes it.
    pub(crate) async fn arrange(&self, conn: &Conn, session: &str, edit: &Arrange) -> Result<()> {
        let (id, _) = self.session_of(conn, session)?;
        self.not_handing_over()?;
        let on = self.place_of(conn);
        let grant = &conn.grant;
        let may = |name: &str| match grant.role_in(id) {
            Some(role) if role.can_drive() => Ok(role),
            Some(_) => bail!("only owners and editors change {name}'s layout"),
            None => bail!("no session called {session:?}"),
        };
        self.sessions.lock().unwrap().arrange(id, edit, &on, may)?;
        self.told_first(conn).await;
        Ok(())
    }

    /// Wait until `conn`'s subscription has been sent every change made so
    /// far (an edit's among them): the answer that follows comes after it.
    pub(crate) async fn told_first(&self, conn: &Conn) {
        let (_, seq) = self.events.now();
        crate::events::listed_first(&self.events, conn.id, seq).await;
    }

    /// `EditPins`: one edit to this machine's pins, from an
    /// Owner of the machine. A new pin's folder is resolved here (symlinks
    /// followed), off the async threads, and must be a folder.
    pub(crate) async fn edit_pins(&self, conn: &Conn, edit: PinEdit) -> Result<()> {
        if !conn.grant.owns_machine() {
            bail!("only an owner of this machine can pin its folders");
        }
        self.not_handing_over()?;
        let edit = match edit {
            PinEdit::Pin { pin, path, before } => {
                let home = self.config.places.home.clone();
                let path = tokio::task::spawn_blocking(move || files::folder(&path, &home)).await??;
                PinEdit::Pin { pin, path, before }
            }
            other => other,
        };
        self.stops.in_pinning().await;
        let on = self.place_of(conn);
        self.sessions.lock().unwrap().edit_pins(&edit, &on)?;
        self.told_first(conn).await;
        Ok(())
    }

    /// Where `conn`'s edits are made, as refusals say it (`closed on
    /// desktop`): a network connection's device, by its name here, or this
    /// machine.
    fn place_of(&self, conn: &Conn) -> String {
        if conn.peer.is_network() { conn.name.clone() } else { self.identity.name().to_string() }
    }
}

#[cfg(test)]
mod tests;
