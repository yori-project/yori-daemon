//! Channels and what is read through them: a subscription, a terminal
//! attached on a channel of its own, each message on a channel, what a
//! connection says it looks at, and a session's history.

use crate::Daemon;
use crate::catch_up::Member;
use crate::catch_up::send_events;
use crate::conn::{Channel, Conn, Lane};
use crate::credit::Credit;
use crate::events::Begun;
use crate::forward::forward;
use crate::task_guard::TaskGuard;
use crate::terminal::{Ending, Joining, Terminal, held_size, unreachable_why};
use anyhow::{Result, bail};
use std::sync::Arc;
use yori_proto::{self as proto, ClientMsg, ServerMsg};

/// Build the opening messages sent on a newly attached terminal channel.
fn opening_messages(
    id: u64,
    found: &Terminal,
    (cols, rows): (u16, u16),
    screen: bytes::Bytes,
    (approximate, unreachable, agent): (bool, bool, Option<yori_proto::AgentStatus>),
) -> Vec<ServerMsg> {
    let mut opening =
        vec![ServerMsg::Attached { id, terminal: found.address(), cols, rows, screen, terminal_id: Some(found.id()) }];
    if approximate {
        opening.push(ServerMsg::ScreenApproximate);
    }
    if unreachable {
        opening.push(ServerMsg::Error { id: None, message: unreachable_why(&found.address()) });
    }
    if let Some(agent) = agent {
        opening.push(ServerMsg::AgentStatus(agent));
    }
    opening
}

impl Daemon {
    /// `Subscribe`: a snapshot of the sessions `conn` may see (or only
    /// `session`) and the seq it reflects, or with `after` the events since
    /// that seq if they are still kept (else `Missed` and a snapshot); then
    /// every change, in order, from a sender of its own. Replaces the
    /// subscription the connection had.
    pub(crate) async fn subscribe(
        &self,
        conn: &Conn,
        id: u64,
        session: Option<String>,
        after: Option<proto::Resume>,
    ) -> Result<()> {
        let only = match session {
            Some(name) => Some(self.session_of(conn, &name)?.0),
            None => None,
        };
        // The one before sends nothing more: none of its events come after
        // this one's answer.
        let before = conn.subscription.lock().unwrap().take();
        if let Some(mut before) = before {
            before.stop().await;
        }
        let who = conn.subscriber();
        let (wake, begun) = self.events.subscribe_as(who, only, after);
        let answer = match begun {
            Begun::Resumed { seq } => vec![ServerMsg::Resumed { id, seq }],
            Begun::Snapshot { missed, epoch, seq, sessions, pins } => {
                let snapshot = ServerMsg::Snapshot { id: Some(id), epoch, seq, sessions, pins };
                if missed { vec![ServerMsg::Missed, snapshot] } else { vec![snapshot] }
            }
        };
        for msg in answer {
            conn.out.send((0, msg)).await?;
        }
        // Only now, so its events come after the answer.
        let sending = send_events(self.events.clone(), conn.id, wake, conn.out.clone());
        *conn.subscription.lock().unwrap() = Some(TaskGuard::spawn(sending));
        Ok(())
    }

    /// `Attach`: open a channel for the terminal at `address`, whose first
    /// message is `Attached` with the request's id and the screen as it is
    /// now (its bytes count against the channel's credit, sent whole);
    /// then its notices and live output, within its credit. Refused on
    /// channel 0 with nothing opened: no such terminal (or one the grant
    /// doesn't show), one already attached on this connection, or every
    /// channel in use.
    ///
    /// With `history` (`AttachWithHistory`), the newest that
    /// many lines of the terminal's history (at most
    /// [`proto::MAX_HISTORY_LINES`]) come right after `Attached`, in
    /// pieces within the credit and before anything else; the redraw's
    /// credit is taken only after them, since the client applies the
    /// redraw after them. It is the terminal this connection may watch,
    /// decided here as for any attach (D3): history goes nowhere else.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn attach(
        &self,
        conn: &Conn,
        id: u64,
        address: &str,
        cols: u16,
        rows: u16,
        history: Option<u32>,
    ) -> Result<()> {
        let (cols, rows) = held_size(cols, rows)?;
        let found = self.terminal_at(conn, address)?;
        let role = conn.role_in(&found)?;
        // Requests are handled one at a time, so no other attach takes the
        // number meanwhile; the reader only ever closes channels.
        let channel = {
            let channels = conn.channels.lock().unwrap();
            let attached = |c: &Channel| c.terminal().is_some_and(|t| Arc::ptr_eq(t, &found));
            if let Some((n, _)) = channels.iter().find(|(_, c)| attached(c)) {
                bail!("{} is already attached on this connection, on channel {n}", found.address());
            }
            drop(channels);
            conn.free_channel()?
        };
        let lines = history.map(|lines| usize::try_from(lines.min(proto::MAX_HISTORY_LINES)).unwrap_or(0));
        // Only a snapshot of the screen for its history is taken here, under
        // the terminal's lock (writing the longest history out takes tens
        // of milliseconds): the channel's forwarder writes it out, on a
        // blocking thread, before it sends anything, so nothing between
        // watching and opening the channel waits.
        // (`watch` tells its watchers who is here and the size, under its
        // lock; joining the session tells the watchers of its other
        // terminals, if this connection is new there. A refused attach
        // changes neither.) Both under the sessions' lock, as a checked end
        // decides: it never finds a watcher its asker's listing doesn't
        // have as a member.
        let Joining { screen, history, size: (cols, rows), approximate, unreachable, ended, agent, input_mode, events } = {
            let mut sessions = self.sessions.lock().unwrap();
            let joining = found.watch(conn.id, conn.who(role), conn.person(), conn.keyed(), cols, rows, lines)?;
            self.stops.ending.before_joining();
            sessions.join(found.session(), conn.id, conn.who(role));
            joining
        };
        self.stops.after_join().await;
        let credit = Credit::new();
        // The redraw goes whole, even if it is bigger than the window; with
        // history, once that has gone.
        let history = history.map(|bytes| (bytes, proto::credit_for(screen.len())));
        if history.is_none() {
            credit.take_whole(proto::credit_for(screen.len()));
        }
        // Open before `Attached` goes: the client may answer it (credit,
        // input, `Close`) at once, and the reader must find the channel.
        let open = Channel { lane: Lane::Terminal(found.clone()), credit: credit.clone(), _task: None };
        conn.channels.lock().unwrap().insert(channel, open);
        let tell_input_mode = conn.listed(yori_proto::capability::INPUT_MODE);
        let member = Member {
            id: conn.id,
            person: conn.person(),
            input_mode: tell_input_mode,
            initial_mode: tell_input_mode.then_some(input_mode),
        };
        let opening = opening_messages(id, &found, (cols, rows), screen, (approximate, unreachable, agent));
        for msg in opening {
            if conn.out.send((channel, msg)).await.is_err() {
                conn.close(channel);
                bail!("the connection closed");
            }
        }
        // Only now, so its events come after `Attached`. A channel the
        // client closed meanwhile drops it again at once.
        let behind = self.stops.when_behind();
        let ended = ended.map(Ending::event);
        let forwarding = forward(
            found,
            member,
            channel,
            events,
            ended,
            history,
            credit,
            conn.out.clone(),
            behind,
            self.events.clone(),
        );
        let forwarder = TaskGuard::spawn(forwarding);
        if let Some(open) = conn.channels.lock().unwrap().get_mut(&channel) {
            open._task = Some(forwarder);
        }
        Ok(())
    }

    /// A message on a terminal's channel. Input to a channel that isn't
    /// open is dropped, as a watcher's is; a request on one is refused.
    pub(crate) async fn on_channel(&self, conn: &Conn, channel: u16, msg: ClientMsg) -> Result<()> {
        if let ClientMsg::Close = msg {
            return conn.close_as_asked(channel).await;
        }
        let invite = match conn.channels.lock().unwrap().get(&channel).map(|c| &c.lane) {
            Some(Lane::Invite(w)) => Some(w.invite()),
            _ => None,
        };
        if let Some(invite) = invite {
            // An invite's channel: who joins with it is confirmed here.
            let ClientMsg::ConfirmJoin { id, join, yes } = msg else {
                bail!("{} goes elsewhere: an invite's channel takes only ConfirmJoin and Close", msg.kind());
            };
            self.confirm_join(conn, invite, join, yes)?;
            conn.out.send((channel, ServerMsg::Done { id })).await?;
            return Ok(());
        }
        let open = conn.channels.lock().unwrap().get(&channel).map(|c| (c.terminal().cloned(), c.credit.clone()));
        let Some((t, credit)) = open else {
            // A report answers nothing, so one for a channel that isn't
            // open is dropped as input is.
            if matches!(
                msg,
                ClientMsg::Input(_)
                    | ClientMsg::Credit { .. }
                    | ClientMsg::Data(_)
                    | ClientMsg::Looking { .. }
                    | ClientMsg::Seen { .. }
            ) {
                return Ok(());
            }
            bail!("channel {channel} isn't open: attach a terminal first");
        };
        if let ClientMsg::Credit { bytes } = msg {
            credit.grant(bytes);
            return Ok(());
        }
        // A pairing's channel takes only the person's answer.
        let pairing = match conn.channels.lock().unwrap().get(&channel).map(|c| &c.lane) {
            Some(Lane::Pairing(answers)) => Some(answers.clone()),
            _ => None,
        };
        if let Some(answers) = pairing {
            let ClientMsg::PairConfirm { attempt, yes } = msg else {
                bail!("{} goes on channel 0, not a pairing's channel", msg.kind());
            };
            // A few answers wait at most; more meanwhile are dropped. One
            // for another attempt is passed over there.
            let _ = answers.try_send((attempt, yes));
            return Ok(());
        }
        if let ClientMsg::PairConfirm { .. } = msg {
            bail!("PairConfirm goes on a pairing's channel");
        }
        let Some(t) = t else {
            // A report for something that isn't a terminal: nothing to look at.
            if let ClientMsg::Looking { .. } | ClientMsg::Seen { .. } = msg {
                return Ok(());
            }
            // A transfer's channel (an exec, a read, a write, a put).
            let ClientMsg::Data(bytes) = msg else {
                bail!("{} goes on a terminal's channel, not a transfer's", msg.kind());
            };
            // Data for one that takes none (an exec, a read), or no more
            // (it ended), is dropped, as input to a channel that isn't open is.
            if let Some(Lane::Transfer(Some(up))) = conn.channels.lock().unwrap().get(&channel).map(|c| &c.lane) {
                up.take(bytes);
            }
            return Ok(());
        };
        if let ClientMsg::Data(_) = msg {
            bail!("Data goes on a write's or a put's channel, not a terminal's");
        }
        if let ClientMsg::Looking { looking } = msg {
            self.looking(conn, channel, &t, looking);
            return Ok(());
        }
        // What this connection's person has seen: a report,
        // never answered or refused. Each one taken raises their seen turn,
        // which is bounded by the turns counted, so it is told and written
        // down at most once a turn.
        if let ClientMsg::Seen { turn } = msg {
            if t.seen(conn.id, turn) {
                self.keep_seen(&t);
            }
            return Ok(());
        }
        let id = msg.id();
        match msg {
            // An error only if it can't be delivered (unreachable): a notice.
            ClientMsg::Input(bytes) => t.input(conn.id, &bytes)?,
            ClientMsg::Resize { cols, rows, .. } => {
                let (cols, rows) = held_size(cols, rows)?;
                t.resize(conn.id, cols, rows)?
            }
            ClientMsg::TakeControl { .. } => t.take_control(conn.id, false, self.config.ask_wait)?,
            ClientMsg::AskControl { .. } => t.take_control(conn.id, true, self.config.ask_wait)?,
            ClientMsg::ReleaseControl { .. } => t.release_control(conn.id),
            ClientMsg::HandBack { .. } => t.hand_back(conn.id),
            ClientMsg::GiveControl { to, .. } => t.give_control(conn.id, to)?,
            ClientMsg::TurnDown { by, .. } => t.turn_down(conn.id, by)?,
            ClientMsg::CancelAsk { .. } => t.cancel_ask(conn.id)?,
            other => bail!("{} goes on channel 0, not a terminal's channel", other.kind()),
        }
        if let Some(id) = id {
            conn.out.send((channel, ServerMsg::Done { id })).await?;
        }
        Ok(())
    }

    /// `conn` says whether it looks at `t`, attached on `channel`, now: taken
    /// at once while the connection is within [`proto::LOOKING_PER_SECOND`] a
    /// second, else kept (the latest for the channel) until there's room. Never
    /// answered, never refused.
    fn looking(&self, conn: &Conn, channel: u16, t: &Arc<Terminal>, looking: bool) {
        // Everything is decided and applied under the gate's lock (taken
        // before the channels' and any terminal's), so a report is never
        // left waiting with no timer to take it, and an older one is never
        // applied after a newer (the review of PR #101).
        let mut gate = conn.looking.lock().unwrap();
        let now = std::time::Instant::now();
        if gate.waiting.is_empty() && gate.room(now) {
            gate.taken.push_back(now);
            t.set_looking(conn.id, looking);
            return;
        }
        // The latest for its channel, kept with the terminal it was for.
        gate.waiting.insert(channel, (Arc::downgrade(t), looking));
        if gate.timing {
            return;
        }
        gate.timing = true;
        let (id, gates, channels) = (conn.id, Arc::downgrade(&conn.looking), Arc::downgrade(&conn.channels));
        gate.timer = Some(TaskGuard::spawn(async move {
            loop {
                let due = {
                    let Some(gates) = gates.upgrade() else { return };
                    let gate = gates.lock().unwrap();
                    gate.taken.front().map(|t| *t + proto::timers::get().looking_period)
                };
                if let Some(due) = due {
                    tokio::time::sleep_until(due.into()).await;
                }
                let (Some(gates), Some(channels)) = (gates.upgrade(), channels.upgrade()) else { return };
                let mut gate = gates.lock().unwrap();
                let now = std::time::Instant::now();
                while gate.room(now) {
                    let Some((channel, (terminal, looking))) = gate.waiting.pop_first() else { break };
                    gate.taken.push_back(now);
                    // Only to the terminal it was for, still attached on
                    // that channel (one closed meanwhile took it away).
                    let attached = channels.lock().unwrap().get(&channel).and_then(|c| c.terminal().cloned());
                    if let (Some(now_there), Some(was)) = (attached, terminal.upgrade())
                        && Arc::ptr_eq(&now_there, &was)
                    {
                        was.set_looking(id, looking);
                    }
                }
                // Ends only with nothing waiting, deciding so under the
                // lock a new report takes: one after this starts a timer.
                if gate.waiting.is_empty() {
                    gate.timing = false;
                    return;
                }
            }
        }));
    }

    /// `SessionHistory`: up to `limit` entries (at
    /// most [`proto::MAX_HISTORY_PAGE`]) of the history of the session
    /// `name` names (its name or `#id`, live, or the `#id` of one removed
    /// whose history is kept) before entry `before`, oldest first, and
    /// whether older ones are kept. Owners of the machine only: anyone else
    /// is refused as for a session they may not see, saying nothing of it.
    pub(crate) fn session_history(
        &self,
        conn: &Conn,
        name: &str,
        before: Option<u64>,
        limit: u32,
    ) -> Result<(Vec<proto::HistoryEntry>, bool)> {
        let unknown = || anyhow::anyhow!("no session called {name:?}");
        if !conn.grant.owns_machine() {
            return Err(unknown());
        }
        let live = self.sessions.lock().unwrap().find(name, |_| true).map(|s| s.id);
        let id = match live {
            Ok(id) => id,
            Err(e) => match proto::parse_id(name) {
                Some(id) if self.history.known(id).is_some_and(|(_, ended)| ended) => id,
                _ => return Err(e),
            },
        };
        let limit = usize::try_from(limit.min(proto::MAX_HISTORY_PAGE)).unwrap_or(0);
        Ok(self.history.page(id, before, limit).unwrap_or_default())
    }
}
