//! The terminals' records (`terminals.state`): loaded on start and
//! reconciled with the holders found, each terminal recorded where it
//! belongs as it starts, and swept with a holder that is gone.

use crate::file_body::say_replaced;
use crate::grant::{RecordedStarter, Starter};
use crate::log::{Log, log};
use crate::state::{InSession, TerminalRecord};
use crate::terminal::Terminal;
use crate::{Daemon, holder, platform, state, terminal, test_hooks};
use anyhow::{Context as _, Result, bail};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

impl Daemon {
    /// On start: the terminals' records the last daemon kept.
    pub(crate) async fn load_records(&self, home: &Path) {
        let reading = home.to_path_buf();
        let loaded = tokio::task::spawn_blocking(move || state::load_terminals(&reading)).await;
        let mut migrated = Vec::new();
        match loaded.map_err(anyhow::Error::from).and_then(|r| r) {
            Ok(state::Loaded::None) => {}
            Ok(state::Loaded::Read { value: (t, sessions), kept, .. }) => {
                self.take_records(t);
                self.say_not_understood(&state::terminals_file(home), kept.not_understood());
                for why in kept.skipped() {
                    log!(self.config.log, "yori: a terminal's record this release can't hold is kept as it is: {why}");
                }
                *self.state_files.records.kept.lock().unwrap() = kept;
                // A legacy format 4 file held the sessions themselves.
                migrated = sessions;
            }
            Ok(state::Loaded::LeftAlone(file)) => {
                self.state_files.records.left_alone.store(true, Ordering::SeqCst);
                let why = self.note_left_alone(file);
                log!(
                    self.config.log,
                    "yori: {} is left as it is ({why}), so if a running terminal's holder dies, what its program \
                     started can't be ended",
                    state::terminals_file(home).display()
                );
            }
            // Damaged: moved aside (never written over: the tokens of
            // running terminals may be in it), and this daemon starts afresh.
            Err(e) => match state::set_aside(&state::terminals_file(home)) {
                Ok(aside) => {
                    self.note_set_aside(&state::terminals_kind().kind, Some(&aside));
                    log!(
                        self.config.log,
                        "yori: the terminals' records can't be read ({e:#}); moved them to {} and carrying on \
                         without them",
                        aside.display()
                    )
                }
                Err(moving) => {
                    self.note_set_aside(&state::terminals_kind().kind, None);
                    self.state_files.records.left_alone.store(true, Ordering::SeqCst);
                    log!(
                        self.config.log,
                        "yori: the terminals' records can't be read ({e:#}) nor moved aside ({moving:#}); they \
                         are left as they are, and not written"
                    );
                }
            },
        }
        self.load_sessions(home, migrated).await;
    }

    /// On start: the records, and the ended terminals' tokens, the last
    /// daemon kept, its token key checked against this daemon's.
    fn take_records(&self, t: state::Terminals) {
        if t.token_key_fingerprint.is_some_and(|f| f != self.token_key.fingerprint()) {
            log!(
                self.config.log,
                "yori: the terminals' tokens were signed with another key than {} holds now (it was replaced, \
                 removed or couldn't be read): a call carrying a token the old key signed, of a terminal this \
                 daemon doesn't know, is taken as from outside every terminal: it acts as this machine's owner",
                crate::terminal_token::KEY_FILE
            );
        }
        // The sessions and terminals these come back as keep their ids:
        // nothing new takes one.
        let ids = t.records.iter().filter_map(|r| r.session.as_ref()).flat_map(|s| [s.session, s.id]);
        self.sessions.lock().unwrap().reserve(ids);
        *self.records.lock().unwrap() = t.records.into_iter().map(|r| ((r.instance, r.terminal), r)).collect();
        // The newest, as many as this daemon keeps.
        let at_most = test_hooks::settings::ended_tokens_at_most(&self.config, MAX_ENDED_TOKENS);
        let skip = t.ended.len().saturating_sub(at_most);
        *self.ended_tokens.lock().unwrap() = t.ended.into_iter().skip(skip).collect();
    }

    /// On start: `items` of the state file at `path` are a later release's
    /// that this one can't understand, kept as they are and never acted on.
    pub(crate) fn say_not_understood(&self, path: &Path, items: usize) {
        if items > 0 {
            let items = crate::file_body::not_understood_items(items);
            log!(self.config.log, "yori: {} holds {items}: kept as they are, never acted on", path.display());
        }
    }

    /// On start, once every holder has been tried: a record of a terminal
    /// whose holder still has it running (`holding`, whether this daemon
    /// could show it or not) or isn't answering yet is kept; one of a
    /// holder that answered but no longer has it is dropped (it ended, and
    /// its holder ended what it started); one whose holder is gone is a
    /// terminal whose holder died, and what it started is ended. So a
    /// record goes only once its terminal's processes have ended.
    pub(crate) fn reconcile_records(&self, home: &Path, holding: &BTreeSet<(u64, u64)>) {
        let all = self.sessions.lock().unwrap().running();
        let live: BTreeSet<(u64, u64)> = all.iter().map(|t| (t.link().hello.instance, t.holder_id())).collect();
        let answered: BTreeSet<u64> = self.holders.links.lock().unwrap().iter().map(|l| l.hello.instance).collect();
        let waiting: BTreeSet<PathBuf> = self.holders.unanswered.lock().unwrap().keys().cloned().collect();
        let dir = holder::dir(home);
        let waits = |r: &TerminalRecord| r.socket.as_ref().is_some_and(|n| waiting.contains(&dir.join(n)));
        let kept = |key: &(u64, u64), r: &TerminalRecord| live.contains(key) || holding.contains(key) || waits(r);
        self.records.lock().unwrap().retain(|key, r| kept(key, r) || !answered.contains(&r.instance));
        self.sweep_records(|r| !kept(&(r.instance, r.terminal), r));
        self.save_records();
    }

    /// Terminal `t` started as `id` of holder `instance` with `token`, its
    /// record kept from before its program started
    /// ([`Daemon::record_start`]): the record has its program's Unix
    /// session, its cgroup and its conversation too. The caller writes it
    /// down ([`Daemon::records_written`]). An error if its record is gone
    /// (its holder's sweep took it: its connection broke): the start
    /// failed, since nothing would say whose a call from it is.
    pub(crate) fn record(
        &self,
        (instance, id): (u64, u64),
        token: &str,
        t: &Terminal,
        program_session: holder::sweep::Session,
        cgroup: Option<PathBuf>,
    ) -> Result<()> {
        let mut records = self.records.lock().unwrap();
        let Some(r) = records.get_mut(&(instance, id)).filter(|r| r.token == token) else {
            bail!("its record went before it was listed (its holder's connection broke)");
        };
        r.program_session = Some(program_session);
        r.cgroup = cgroup;
        r.conversation = t.conversation();
        Ok(())
    }

    /// Who started a terminal, as its listing names them: by
    /// `name`, the name they were known by here when they started it, else
    /// (a terminal of a build that didn't keep it) by the name the trust
    /// store gives their key now, or this machine's user for its own
    /// socket (the name its local members go by); with their key's
    /// fingerprint; and as the person they are (D26): this machine's
    /// owners for its socket and its devices, else their key. `None` when
    /// it names nobody (a build before M4, or nobody the daemon can know):
    /// never shown as anyone, the owners included.
    pub(crate) fn starter_shown(&self, starter: RecordedStarter, name: Option<String>) -> Option<terminal::StartedBy> {
        let starter = starter.starter()?;
        let (fingerprint, known, person) = match starter {
            Starter::ThisMachine => {
                let user = std::env::var("USER").ok().filter(|u| !u.is_empty());
                (None, user.unwrap_or_else(|| self.identity.name().to_string()), terminal::Person::Owner)
            }
            Starter::Key(bytes) => {
                let key = yori_net::PublicKey::from_bytes(bytes).ok();
                let trusted = key.and_then(|k| {
                    self.identity
                        .read(|t| (t.name_of(&k).map(str::to_string), t.device(&k).is_some_and(|d| d.lets_in())))
                });
                let fingerprint = yori_net::fingerprint(&bytes);
                let (known, device) = trusted.unwrap_or((None, false));
                let person = if device { terminal::Person::Owner } else { terminal::Person::Key(bytes) };
                (Some(fingerprint), known.unwrap_or_else(|| fingerprint.short()), person)
            }
        };
        Some(terminal::StartedBy { name: name.unwrap_or(known), fingerprint, person })
    }

    /// Tell `t` its program's pid (the leader of its Unix session), as its
    /// record (terminal `id` of holder instance `instance`) keeps it: its
    /// foreground then says which program wrote a report.
    pub(crate) fn knows_program_of(&self, t: &Terminal, instance: u64, id: u64) {
        let pid = self.records.lock().unwrap().get(&(instance, id)).and_then(|r| r.program_session).map(|s| s.id);
        if let Some(pid) = pid {
            t.knows_program(pid);
        }
    }

    /// Where `t` belongs, as its record keeps it (its session itself is in
    /// `sessions.state`).
    fn in_session(&self, t: &Terminal) -> Option<InSession> {
        Some(InSession { session: t.session(), id: t.id(), number: t.number(), name: t.name() })
    }

    /// The records of `terminals` say where they belong (once adopted: one
    /// of a build from before sessions has a session now). The caller
    /// saves them.
    pub(crate) fn rerecord(&self, terminals: &[Arc<Terminal>]) {
        let placed: Vec<_> = terminals
            .iter()
            .map(|t| ((t.link().hello.instance, t.holder_id()), t.address(), self.in_session(t)))
            .collect();
        let mut records = self.records.lock().unwrap();
        for (key, address, session) in placed {
            if let Some(r) = records.get_mut(&key) {
                r.name = address;
                r.session = session;
            }
        }
    }

    /// The terminal ended (its holder ended what it started): drop its record.
    pub(crate) fn unrecord(&self, instance: u64, id: u64) {
        // Its token is the ended terminal's before it leaves the records,
        // so a call looking at both in turn always finds it.
        let record = self.records.lock().unwrap().get(&(instance, id)).cloned();
        if let Some(r) = record {
            self.ended_token(&r);
        }
        if self.records.lock().unwrap().remove(&(instance, id)).is_some() {
            self.save_records();
        }
        self.forget_unknown_program((instance, id));
    }

    /// Terminal record `r` goes as its program ended (or as its start was
    /// given up once its program may have run): its token still names its
    /// starter, as the record has it, so a process of its that outlived it
    /// (one the sweep didn't end) acts as that starter still, after the
    /// terminal is removed too. The newest [`MAX_ENDED_TOKENS`] are kept,
    /// and written down with the records, so a restart or a hand-over
    /// keeps them: the caller saves the records. Once that many terminals
    /// have ended since, the token names none; one this daemon made is
    /// still known for its own ([`crate::terminal_token`]), and a call
    /// carrying it is refused.
    pub(crate) fn ended_token(&self, r: &TerminalRecord) {
        let Some(id) = r.session.as_ref().map(|s| s.id) else { return };
        let mut ended = self.ended_tokens.lock().unwrap();
        ended.retain(|e| e.token != r.token);
        ended.push_back(state::EndedToken { token: r.token.clone(), terminal: id, starter: r.starter });
        let at_most = test_hooks::settings::ended_tokens_at_most(&self.config, MAX_ENDED_TOKENS);
        while ended.len() > at_most {
            ended.pop_front();
        }
    }

    /// The holder of the terminals matching `which` is gone: end every
    /// process still carrying their tokens ([`holder::sweep`], off the
    /// async threads), never this daemon or a holder it knows, and then
    /// drop their records (kept until then, so a daemon that stops
    /// meanwhile leaves them to the next).
    pub(crate) fn sweep_records(&self, which: impl Fn(&TerminalRecord) -> bool) {
        let swept: Vec<TerminalRecord> = self.records.lock().unwrap().values().filter(|r| which(r)).cloned().collect();
        if swept.is_empty() {
            return;
        }
        let mut spare: Vec<u32> = self.holders.links.lock().unwrap().iter().map(|l| l.hello.pid).collect();
        spare.extend(self.holders.unanswered.lock().unwrap().values().filter_map(|u| u.info.pid));
        let (me, log) = (self.me.clone(), self.config.log.clone());
        tokio::task::spawn_blocking(move || {
            for r in &swept {
                end_what_it_started(r, &spare, &log);
            }
            let Some(d) = me.upgrade() else { return };
            d.stops.before_sweeping_records();
            for r in &swept {
                d.ended_token(r);
            }
            d.forget_swept(&swept);
            d.save_records_now();
            d.stops.records_swept();
        });
    }

    /// Drop the records of `swept`: only those swept, as a start since
    /// may have taken one's key, with a token of its own.
    fn forget_swept(&self, swept: &[TerminalRecord]) {
        let mut records = self.records.lock().unwrap();
        for r in swept {
            let key = (r.instance, r.terminal);
            if records.get(&key).is_some_and(|now| now.token == r.token) {
                records.remove(&key);
            }
        }
    }

    /// Write the terminals' records (off the async threads), unless this
    /// daemon has no home or the file is a later release's.
    pub(crate) fn save_records(&self) {
        if self.config.home.is_none()
            || self.state_files.records.left_alone.load(Ordering::SeqCst)
            || !test_hooks::settings::background_writes(&self.config)
        {
            return;
        }
        let me = self.me.clone();
        tokio::task::spawn_blocking(move || {
            if let Some(d) = me.upgrade() {
                d.save_records_now();
            }
        });
    }

    /// [`Daemon::save_records`], returning once it is written, or why it
    /// couldn't be (which it logs too). A later release's file, left alone,
    /// isn't an error: nothing is written to it, ever.
    pub(crate) async fn records_written(&self) -> Result<()> {
        let me = self.me.upgrade().context("the daemon is stopping")?;
        tokio::task::spawn_blocking(move || me.write_records()).await?
    }

    /// [`Daemon::save_records`], now: the newest records, one write at a time.
    pub(crate) fn save_records_now(&self) {
        let _ = self.write_records();
    }

    /// [`Daemon::save_records_now`], saying why it couldn't write them.
    /// Refused once this daemon has handed over.
    fn write_records(&self) -> Result<()> {
        if self.config.home.is_none() || self.state_files.records.left_alone.load(Ordering::SeqCst) {
            return Ok(());
        }
        let _writing = self.writes.begin().context("the daemon has stopped writing its state")?;
        let _one = self.state_files.records.writing.lock().unwrap();
        if self.state_files.records.sealed.load(Ordering::SeqCst) {
            bail!("this daemon has handed over to the next one, which keeps the terminals' records now");
        }
        self.write_records_locked()
    }

    /// A handing-over daemon writes the terminals' records for the last
    /// time: from now on the next daemon owns the file, and nothing more is
    /// written to it here (a start finished late, a holder's sweep, a seen
    /// turn). Only once the screens are saved, so a handover that fails
    /// before this writes on.
    pub(crate) fn seal_records(&self) {
        let Some(_writing) = self.writes.begin() else { return };
        let _one = self.state_files.records.writing.lock().unwrap();
        if !self.state_files.records.left_alone.load(Ordering::SeqCst) {
            let _ = self.write_records_locked();
        }
        self.state_files.records.sealed.store(true, Ordering::SeqCst);
    }

    /// The newest records written; the caller holds the write lock.
    fn write_records_locked(&self) -> Result<()> {
        let Some(home) = &self.config.home else { return Ok(()) };
        self.stops.before_writing_records();
        let records = state::Terminals {
            records: self.records.lock().unwrap().values().cloned().collect(),
            ended: self.ended_tokens.lock().unwrap().iter().cloned().collect(),
            token_key_fingerprint: Some(self.token_key.fingerprint()),
        };
        let saved = state::save_terminals(home, &records, &mut self.state_files.records.kept.lock().unwrap());
        match saved {
            Ok(replaced) => {
                say_replaced(&self.config.log, "the terminals' records", &replaced);
                Ok(())
            }
            Err(e) => {
                log!(self.config.log, "yori: the terminals' records couldn't be kept: {e:#}");
                Err(e)
            }
        }
    }
}

/// The most tokens of ended terminals a daemon keeps ([`Daemon::ended_token`]).
const MAX_ENDED_TOKENS: usize = 4096;

/// End every process terminal `r` started, never one of `spare`'s: its
/// cgroup first, which nothing in it can escape or outrun; then whatever
/// left it, by token and session.
fn end_what_it_started(r: &TerminalRecord, spare: &[u32], log: &Log) {
    if let Some(cgroup) = &r.cgroup {
        match platform::limits::kill_terminal_cgroup(cgroup) {
            Ok(true) => {}
            Ok(false) => log!(log, "yori: terminal {}'s cgroup still had processes after it was killed", r.name),
            Err(why) => log!(log, "yori: terminal {}'s cgroup wasn't killed: {why}", r.name),
        }
    }
    let ended = holder::sweep::end(Some(&r.token), r.program_session, spare);
    if ended > 0 {
        log!(log, "yori: terminal {}'s holder is gone; ended {ended} process(es) it had started", r.name);
    }
}
