//! The record of a terminal a daemon takes over. The token each
//! terminal's program carries (its holder's word, or for a holder of
//! legacy, which never says it, the program's own processes) is checked
//! against the record, or the record rebuilt from it when the terminals
//! file lost it: a call from inside the terminal then acts as its starter,
//! never as the owner for want of a record. A terminal whose token can't
//! be known at all has its program's Unix session refused instead.

use crate::grant::RecordedStarter;
use crate::holder::sweep::{Session, TokenHash, program_token};
use crate::link::Link;
use crate::log::log;
use crate::state::{TerminalEntry, TerminalRecord};
use crate::terminal::Terminal;
use crate::{Daemon, holder, test_hooks};
use std::collections::BTreeMap;
use std::sync::Arc;
use yori_proto::holder::Held;

impl Daemon {
    /// Who started terminal `h` of `link`'s holder, which this daemon takes
    /// over (or reaches again), `kept` being the sessions file's entry for
    /// it, if it has one. Its record is set right first. The token its
    /// program carries is believed over the record: a record with another
    /// takes the holder's, and a terminal with no record (the terminals
    /// file lost, damaged or left alone, its record kept whole as one this
    /// release can't hold, or its start given up as a hand-over overtook
    /// it) has one rebuilt, from the holder's word or, for a holder that
    /// says none, `program_token` ([`Daemon::programs_tokens`]). With no
    /// record and no token to be had, nobody this daemon can know started
    /// it.
    pub(crate) fn adopted_starter(
        &self,
        link: &Link,
        h: &Held,
        kept: Option<&TerminalEntry>,
        program_token: Option<&str>,
    ) -> RecordedStarter {
        let key = (link.hello.instance, h.id);
        if let Some(token) = said_token(h) {
            self.record_as_held(link, h, token, kept);
        } else if !self.records.lock().unwrap().contains_key(&key) {
            self.record_from_program(link, h, kept, program_token);
        }
        self.recorded_starter(key, kept.map_or(RecordedStarter::Unnamed, |e| e.started_by))
    }

    /// Terminal `t`, listed while its holder wasn't answering, is the one
    /// that holder now lists as `h`: who started it is set from the token
    /// its program carries, as for one adopted ([`Daemon::adopted_starter`]),
    /// with its sessions entry, kept meanwhile, checked against that. A
    /// record made again says where the terminal is, as an adopted one's
    /// does; the caller saves the records.
    pub(crate) fn reached_starter(&self, link: &Link, h: &Held, t: &Arc<Terminal>, program_token: Option<&str>) {
        let entry = t.entry();
        let starter = self.adopted_starter(link, h, Some(&entry), program_token);
        self.rerecord(std::slice::from_ref(t));
        t.set_started_by(starter);
        t.set_token_hash(self.adopted_token_hash((link.hello.instance, h.id), Some(&entry)));
        t.show_starter(self.starter_shown(starter, entry.started_name));
    }

    /// The hash of the token adopted terminal `key`'s program carries, for
    /// its sessions entry: as its record has it, else as that entry
    /// (`kept`) said, kept until a holder's word checks it.
    pub(crate) fn adopted_token_hash(&self, key: (u64, u64), kept: Option<&TerminalEntry>) -> Option<TokenHash> {
        let recorded = self.records.lock().unwrap().get(&key).map(|r| TokenHash::of(&r.token));
        recorded.or_else(|| kept.and_then(|e| e.token_hash))
    }

    /// Whether process `pid`, which carries no token of a terminal here,
    /// is in the Unix session of a program whose token can't be known
    /// ([`Daemon::record_from_program`]): its call is refused rather than
    /// taken for one from outside every terminal.
    pub(crate) async fn in_unknown_program(&self, pid: u32) -> bool {
        let unknown: Vec<Session> = self.unknown_programs.lock().unwrap().values().copied().collect();
        if unknown.is_empty() {
            return false;
        }
        let inside = tokio::task::spawn_blocking(move || unknown.iter().any(|s| s.has(pid))).await;
        // A look that failed can't clear the call.
        inside.unwrap_or(true)
    }

    /// Terminal `key` is gone: its program's session is no longer looked
    /// at for calls.
    pub(crate) fn forget_unknown_program(&self, key: (u64, u64)) {
        self.unknown_programs.lock().unwrap().remove(&key);
    }

    /// The record of adopted terminal `h` carries `token`, as its holder
    /// says: rebuilt if it has none ([`rebuilt`]). Said in the log, and
    /// written down.
    fn record_as_held(&self, link: &Link, h: &Held, token: &str, kept: Option<&TerminalEntry>) {
        let mut records = self.records.lock().unwrap();
        let said = match records.get_mut(&(link.hello.instance, h.id)) {
            Some(r) if r.token == token => return,
            Some(r) => {
                r.token = token.to_string();
                "its record carried another token than its holder says its program has: it takes the holder's"
                    .to_string()
            }
            None => {
                let r = rebuilt(link, h, token, kept);
                let acts_as = match r.starter {
                    RecordedStarter::Named(_) => "the one the sessions file says started it",
                    RecordedStarter::Unnamed => "this machine's owner, as the sessions file names nobody",
                    RecordedStarter::Unknown => {
                        "no one: no sessions entry at its address carries its token's hash, so it is refused"
                    }
                };
                records.insert((link.hello.instance, h.id), r);
                format!(
                    "it had no record: one was made again from the token its program carries; a call from inside it acts as {acts_as}"
                )
            }
        };
        drop(records);
        log!(self.config.log, "yori: terminal {}: {said}", h.name);
        self.save_records();
    }

    /// Terminal `h`, which has no record and whose holder says no token (a
    /// holder of legacy: one whose start a hand-over from 0.1.1 overtook,
    /// say): its record rebuilt from `token`, the one its running program
    /// carries ([`Daemon::programs_tokens`]), unless another record carries
    /// that one (a pid reused). Else nothing tells a call from it apart
    /// from any process's:
    /// those from its program's Unix session are refused while the
    /// terminal lasts.
    fn record_from_program(&self, link: &Link, h: &Held, kept: Option<&TerminalEntry>, token: Option<&str>) {
        if h.exited.is_some() {
            return;
        }
        let token = token.filter(|t| !self.records.lock().unwrap().values().any(|r| r.token == *t));
        if let Some(token) = token {
            self.record_as_held(link, h, token, kept);
            return;
        }
        log!(
            self.config.log,
            "yori: terminal {}: it has no record, and no token is to be had: calls from its program's Unix session are refused",
            h.name
        );
        self.unknown_programs.lock().unwrap().insert((link.hello.instance, h.id), Session::of_program(h.pid));
    }

    /// The tokens the programs of `held`, terminals of `link`'s holder,
    /// carry, by their ids there: of each running one that has no record
    /// and whose holder says no token (one of legacy), read from the
    /// processes themselves ([`program_token::token_of_program`]), off the
    /// async threads.
    pub(crate) async fn programs_tokens(&self, link: &Link, held: &[Held]) -> BTreeMap<u64, String> {
        let unrecorded: Vec<(u64, u32)> = {
            let records = self.records.lock().unwrap();
            let unknown = |h: &&Held| said_token(h).is_none() && !records.contains_key(&(link.hello.instance, h.id));
            held.iter().filter(|h| h.exited.is_none()).filter(unknown).map(|h| (h.id, h.pid)).collect()
        };
        if unrecorded.is_empty() {
            return BTreeMap::new();
        }
        let missed = test_hooks::settings::program_reads_missed(&self.config);
        let reading =
            move || unrecorded.into_iter().filter_map(|(id, pid)| Some((id, program_token(pid, missed)?))).collect();
        tokio::task::spawn_blocking(reading).await.unwrap_or_else(|e| {
            log!(self.config.log, "yori: the tokens of holder {}'s programs couldn't be read: {e}", link.hello.pid);
            BTreeMap::new()
        })
    }

    /// Who started adopted terminal `key`: as its record says, written
    /// before its program started, so a terminal not kept, or one whose
    /// start a restart overtook, still acts as its starter. A record naming
    /// nobody (legacy's kept none) takes what the sessions file says
    /// (`kept`), its entry being the one the record names; so from then on
    /// the record alone says who a call from inside it acts as. With no
    /// record, nobody this daemon can know.
    fn recorded_starter(&self, key: (u64, u64), kept: RecordedStarter) -> RecordedStarter {
        let mut records = self.records.lock().unwrap();
        let Some(r) = records.get_mut(&key) else { return RecordedStarter::Unknown };
        if r.starter == RecordedStarter::Unnamed {
            r.starter = kept;
        }
        r.starter
    }
}

/// The record of adopted terminal `h`, which had none, from its program's
/// `token` and the sessions file's entry found at its address (`kept`):
/// started by whom that entry says only if the entry carries the hash of
/// `token`, which shows it is this terminal's and not another's at the
/// same address (one that came back renamed, say). Otherwise, and for an
/// entry of a build before that kept no hash, by nobody this daemon can
/// know, whose calls are refused rather than taken for the owner's. Its
/// program's Unix session and cgroup aren't known again: if its holder
/// dies, its token alone finds what it started.
fn rebuilt(link: &Link, h: &Held, token: &str, kept: Option<&TerminalEntry>) -> TerminalRecord {
    let hash = TokenHash::of(token);
    let starter = kept.filter(|e| e.token_hash == Some(hash)).map_or(RecordedStarter::Unknown, |e| e.started_by);
    TerminalRecord {
        socket: link.socket_name(),
        instance: link.hello.instance,
        terminal: h.id,
        name: h.name.clone(),
        token: token.to_string(),
        program_session: None,
        cgroup: None,
        // Given as it is placed ([`Daemon::rerecord`]).
        session: None,
        seen: Vec::new(),
        turns: 0,
        conversation: kept.and_then(|e| e.conversation.clone()),
        holder_major: link.speaks.major(),
        starter,
        ending_by: None,
    }
}

/// The token `h`'s holder says its program carries, if it says one.
fn said_token(h: &Held) -> Option<&str> {
    h.token.as_deref().filter(|t| holder::sweep::is_token(t))
}

/// The token program `pid` carries ([`program_token::token_of_program`]),
/// the first `missed` reads of its own environment taken as reading none
/// (a hook of tests; none otherwise).
fn program_token(pid: u32, missed: usize) -> Option<String> {
    let mut left = missed;
    let mut read = |p: u32| {
        if p == pid && left > 0 {
            left -= 1;
            return None;
        }
        holder::sweep::token_of(p)
    };
    program_token::token_of_program(pid, &mut read)
}
