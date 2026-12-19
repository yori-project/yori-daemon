//! An agent's **conversation**: the daemon
//! keeps it with the terminal whose program runs it, and decides when one
//! may start.
//!
//! - **Checked**: its id at most [`MAX_CONVERSATION_ID`] characters
//!   of printable ASCII without spaces, its program a catalog-shaped id
//!   (lower-case letters, digits and `-`, at most
//!   [`MAX_CONVERSATION_PROGRAM`]), and its id one whole argument of the
//!   command, so the value and the command never disagree. Each refused
//!   with an `Error` in the daemon's own words.
//! - **Once on the machine**: a `Create` or `Start` of a conversation
//!   that runs in a terminal here (listed, or only recorded: one whose
//!   holder hasn't answered yet since a crash), or is being started, is
//!   refused ("that conversation is running in api/2"). The check and
//!   the start's place are taken in one step under the sessions' lock, as a member's
//!   terminal count is, so two starts at once start one
//!   terminal: the place holds its conversation ([`Starts`]) until it is
//!   listed or refused.
//! - **Kept** with the terminal (its record in `terminals.state`) across a
//!   planned restart, and ended with its program: a kept terminal that
//!   comes back as a shell comes back without it.
//! - **Recorded** on the history's `TerminalStarted`, with the folder
//!   its holder started the program in, as the holder says it with the
//!   start: the one asked for if it is a folder, else the holder's home,
//!   else `/`. A holder of legacy before revision 9 doesn't say, and then
//!   no folder is recorded (so its start has no Resume).

use crate::Daemon;
use crate::session::Sessions;
use crate::start_terminal::Begun;
use crate::state::TerminalEntry;
use crate::terminal::{Place, Terminal};
use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::sync::{Mutex, Weak};
use yori_proto::{Conversation, Happened, MAX_CONVERSATION_ID, MAX_CONVERSATION_PROGRAM, Person};

/// The conversations being started, by the id of the place each holds,
/// with that place's address: held from the check until the terminal is
/// listed or refused ([`Start`]). Taken after the sessions' lock.
#[derive(Default)]
pub(crate) struct Starts(Mutex<BTreeMap<u64, (Conversation, String)>>);

/// A conversation's start in progress, held in [`Starts`] until dropped.
pub(crate) struct Start {
    daemon: Weak<Daemon>,
    id: u64,
}

impl Drop for Start {
    fn drop(&mut self) {
        if let Some(d) = self.daemon.upgrade() {
            d.conversation_starts.0.lock().unwrap().remove(&self.id);
        }
    }
}

impl Daemon {
    /// Begin a terminal's place with `begin`, under the sessions' lock,
    /// only while `conversation` (when given) runs in no terminal here and
    /// no other start of it is in progress: checked and held in one
    /// step. The [`Begun`] returned holds the place in its session, and
    /// the [`Start`] the conversation, each until it is dropped.
    pub(crate) fn begin_conversation<T>(
        &self,
        conversation: Option<Conversation>,
        begin: impl FnOnce(&mut Sessions) -> Result<(Place, T)>,
    ) -> Result<(Place, T, Begun, Option<Start>)> {
        self.reserve_conversation(conversation, None, begin)
    }

    /// A dead terminal's own record survives until reconciliation. It
    /// cannot conflict with itself, but all other records still count.
    pub(crate) fn reserve_conversation<T>(
        &self,
        conversation: Option<Conversation>,
        lost: Option<(u64, crate::holder::sweep::TokenHash)>,
        begin: impl FnOnce(&mut Sessions) -> Result<(Place, T)>,
    ) -> Result<(Place, T, Begun, Option<Start>)> {
        let mut sessions = self.sessions.lock().unwrap();
        let Some(conversation) = conversation else {
            let (place, held) = begin(&mut sessions)?;
            let begun = self.begun(&place);
            return Ok((place, held, begun, None));
        };
        let starting = self.conversation_starts.0.lock().unwrap().values().cloned().collect::<Vec<_>>();
        let running = sessions.running().into_iter().filter_map(|t| Some((t.conversation()?, t.address())));
        // A terminal whose holder hasn't answered yet since a crash isn't
        // listed, but its record says what it runs.
        let recorded: Vec<(Conversation, String)> = self
            .records
            .lock()
            .unwrap()
            .values()
            .filter(|r| {
                !lost.is_some_and(|(id, hash)| {
                    r.session.as_ref().is_some_and(|s| s.id == id)
                        && crate::holder::sweep::TokenHash::of(&r.token) == hash
                })
            })
            .filter_map(|r| Some((r.conversation.clone()?, r.name.clone())))
            .collect();
        if let Some((_, at)) = running.chain(starting).chain(recorded).find(|(c, _)| *c == conversation) {
            bail!("that conversation is running in {at}");
        }
        let (place, held) = begin(&mut sessions)?;
        let begun = self.begun(&place);
        self.conversation_starts.0.lock().unwrap().insert(place.id, (conversation, address(&place)));
        let start = Start { daemon: self.me.clone(), id: place.id };
        Ok((place, held, begun, Some(start)))
    }

    /// The conversation the start at place `id` holds, if it holds one.
    pub(crate) fn starting_conversation(&self, id: u64) -> Option<Conversation> {
        self.conversation_starts.0.lock().unwrap().get(&id).map(|(c, _)| c.clone())
    }

    /// `t` (terminal `id` of holder instance `instance`), adopted, runs
    /// the conversation its record kept, else the one its sessions file
    /// entry (`entry`) was written down with before its start: a planned
    /// restart carries it on, even one that overtook its start.
    pub(crate) fn restore_conversation_of(&self, t: &Terminal, instance: u64, id: u64, entry: Option<&TerminalEntry>) {
        let recorded = self.records.lock().unwrap().get(&(instance, id)).and_then(|r| r.conversation.clone());
        t.set_conversation(recorded.or_else(|| entry.and_then(|e| e.conversation.clone())));
    }

    /// `t` was adopted with its sessions file entry still `pending`: it
    /// was written down before its start, and nothing said since that it
    /// started, so a planned restart may have overtaken that start before
    /// its history said so. Unless the history has its start, it is
    /// recorded now as the old daemon would have recorded it: a helper's
    /// as its parent's (`HelperStarted`), any other by its starter with its
    /// conversation and `folder`, the folder its holder said it started in.
    /// Once only: a start the old daemon recorded is never recorded again.
    pub(crate) fn record_adopted_start(&self, t: &Terminal, pending: bool, folder: Option<String>) {
        if !pending {
            return;
        }
        let id = t.id();
        let its_start = |e: &yori_proto::HistoryEntry| match &e.what {
            Happened::TerminalStarted { terminal, .. } | Happened::HelperStarted { terminal, .. } => *terminal == id,
            _ => false,
        };
        let recorded = self.history.page_readable(t.session(), None, 1, its_start);
        if recorded.is_some_and(|(found, _)| !found.is_empty()) {
            return;
        }
        let what = match (t.parent(), t.starter_person()) {
            (Some((parent, _)), Some(by)) => Happened::HelperStarted {
                terminal: id,
                address: t.address(),
                parent,
                parent_address: self.address_of(parent),
                by,
            },
            (_, by) => started(t, by, folder),
        };
        self.history.record(t.session(), &t.session_name(), what);
    }

    /// Terminal `id`'s address: as listed, or, for one not adopted yet (a
    /// holder's terminals come in no order of parents first), as the
    /// sessions file has it; else by its id, which always names it.
    fn address_of(&self, id: u64) -> String {
        if let Some(t) = self.terminal_by_id(id) {
            return t.address();
        }
        let kept = self.kept_terminals.lock().unwrap().get(&id).cloned();
        let session = kept.as_ref().and_then(|(s, _)| self.kept_sessions.lock().unwrap().get(s).cloned());
        match (kept, session) {
            (Some((_, e)), Some((_, name))) => {
                format!("{name}/{}", e.name.clone().unwrap_or_else(|| e.number.to_string()))
            }
            _ => yori_proto::id_address(id),
        }
    }
}

/// Why `conversation` can't start with `command`, if it can't.
pub(crate) fn check(conversation: Option<&Conversation>, command: &Option<Vec<String>>) -> Result<()> {
    let Some(Conversation { program, id }) = conversation else { return Ok(()) };
    if !is_id(id) {
        bail!("a conversation's id is 1 to {MAX_CONVERSATION_ID} printable characters without spaces");
    }
    if !is_program(program) {
        bail!(
            "a conversation's program is a catalog id: 1 to {MAX_CONVERSATION_PROGRAM} lower-case letters, digits and -"
        );
    }
    if !command.iter().flatten().any(|argument| argument == id) {
        bail!("a conversation's id must be one whole argument of its command");
    }
    Ok(())
}

/// A conversation's id: 1 to [`MAX_CONVERSATION_ID`] printable ASCII
/// characters, none a space.
fn is_id(id: &str) -> bool {
    (1..=MAX_CONVERSATION_ID).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

/// A catalog id: 1 to [`MAX_CONVERSATION_PROGRAM`] lower-case letters,
/// digits and `-`.
fn is_program(program: &str) -> bool {
    let shaped = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=MAX_CONVERSATION_PROGRAM).contains(&program.len()) && program.bytes().all(shaped)
}

/// The history's entry for `t` starting, by `by`: with the
/// conversation its program runs, and then also the folder its holder
/// started it in (`folder`, as the holder said it: none from a holder of
/// legacy before revision 9).
pub(crate) fn started(t: &Terminal, by: Option<Person>, folder: Option<String>) -> Happened {
    let conversation = t.conversation();
    let folder = conversation.as_ref().and(folder);
    Happened::TerminalStarted {
        terminal: t.id(),
        address: t.address(),
        by,
        command: t.command().into(),
        conversation,
        folder,
    }
}

/// The address a terminal at `place` will have: by its name, else its
/// number.
fn address(place: &Place) -> String {
    let terminal = place.name.clone().unwrap_or_else(|| place.number.to_string());
    format!("{}/{terminal}", place.session_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agents(id: &str) -> Conversation {
        Conversation { program: "an-agent".into(), id: id.into() }
    }

    fn command(argv: &[&str]) -> Option<Vec<String>> {
        Some(argv.iter().map(|a| a.to_string()).collect())
    }

    fn refusal(conversation: &Conversation, argv: &[&str]) -> String {
        check(Some(conversation), &command(argv)).unwrap_err().to_string()
    }

    #[test]
    fn a_conversation_is_taken_only_when_its_id_is_one_whole_argument_of_its_command() {
        let c = agents("0f3a-9b");
        check(Some(&c), &command(&["/bin/sh", "-l", "-c", "exec \"$@\"", "sh", "agent", "--id", "0f3a-9b"])).unwrap();
        check(None, &None).unwrap();
        assert!(refusal(&c, &["agent", "--id=0f3a-9b"]).contains("one whole argument"));
        assert!(refusal(&c, &["agent", "0f3a"]).contains("one whole argument"));
        assert!(check(Some(&c), &None).unwrap_err().to_string().contains("one whole argument"));
    }

    #[test]
    fn a_conversations_id_and_program_are_bounded_and_shaped() {
        let long = "x".repeat(MAX_CONVERSATION_ID);
        check(Some(&agents(&long)), &command(&["a", &long])).unwrap();
        let longer = "x".repeat(MAX_CONVERSATION_ID + 1);
        for id in [longer.as_str(), "", "a b", "a\tb", "é", "a\u{7f}"] {
            assert!(refusal(&agents(id), &["a", id]).contains("printable characters"), "{id:?}");
        }
        let program = |p: &str| Conversation { program: p.into(), id: "c".into() };
        check(Some(&program(&"a".repeat(MAX_CONVERSATION_PROGRAM))), &command(&["a", "c"])).unwrap();
        let too_long = "a".repeat(MAX_CONVERSATION_PROGRAM + 1);
        for p in [too_long.as_str(), "", "An-agent", "an_agent", "an agent"] {
            assert!(refusal(&program(p), &["a", "c"]).contains("catalog id"), "{p:?}");
        }
    }

    #[test]
    fn a_places_address_is_by_its_name_else_its_number() {
        let place = |name: Option<&str>| Place {
            session: 1,
            session_name: "api".into(),
            id: 2,
            number: 3,
            name: name.map(String::from),
        };
        assert_eq!(address(&place(None)), "api/3");
        assert_eq!(address(&place(Some("tests"))), "api/tests");
    }
}
