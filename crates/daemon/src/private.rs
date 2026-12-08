//! The private move: a session's Owner takes a
//! terminal of a **shared** session out of it into a new session of this
//! machine of their own, the one case where a terminal changes session
//! (sessions.md, Sessions).
//!
//! - **Who:** an Owner of the session, by the role the connection's grant
//!   gives there (D3, D18); anyone else is refused in the daemon's words,
//!   and so is a terminal of a solo session (the session's shared fact,
//!   [`crate::session::Sessions::is_shared`], as the listing says it).
//! - **Where:** a new session, named after the old one with the first free
//!   number (`api-2`), with only the mover's person as a member: this
//!   machine's owners see every session anyway, and a grant of some
//!   sessions that let an Owner move it is given the new one too. Nothing
//!   is written to the trust store: no member has a role there.
//! - **What the others see:** nothing but the terminal leaving: its pane
//!   goes from the shared layout, and no one else sees the new session.
//!   In one step under the sessions' lock and the terminal's, every watcher who
//!   may not see the new session stops watching it and hears nothing more
//!   of it, control of it ends (whoever drove; said only to those who
//!   stay), its pane leaves the shared session's tabs, and the event log
//!   hears of it ([`crate::events::Events::taken_private`]): to them, a
//!   terminal removed. Then each of their channels on it is closed, with
//!   no word of why or of who moved it.
//! - **Never closing a tab:** a terminal that is its tab's only pane is
//!   refused, as a session's only terminal is; and
//!   so is an agent any of whose helpers is its tab's only pane, or whose
//!   going with its helpers would empty a tab, the whole move, nothing
//!   moved. One in no tab goes.
//! - **The terminal itself** keeps its id, number, name, holder, PTY,
//!   screen and scrollback; nothing of its program is touched.
//! - **Written down** before it is applied: the terminal's record first (a
//!   crash then brings it back in the new session, never in the shared
//!   one), then the sessions file with the change made in memory under its
//!   write lock ([`Daemon::persist`]). Either refused, nothing changes.
//! - **Session history:** records nothing of it.
//! - **Helpers go with their parent**: an agent's
//!   helpers, and theirs, move with it in the same step, each by the same
//!   rules (the others' channels closed, control ended); one that has
//!   ended goes too, with its last screen.
//!   A helper alone is refused: its parent decides.

mod moving;

use crate::grant::Grant;
use crate::state::{InSession, SessionRecord, SessionsFile, TerminalEntry};
use crate::terminal::Terminal;
use crate::{Conn, Daemon, flush_wait};
use anyhow::{Context as _, Result, bail};
use moving::Moving;
use std::sync::Arc;
use yori_proto::{self as proto, Role, ServerMsg};

impl Daemon {
    /// `MovePrivate` from `conn` (request `id`): `address`'s terminal into
    /// a private session of `conn`'s person. One at a time (the caller
    /// holds [`Daemon`]'s `moving`).
    pub(crate) async fn move_private(&self, conn: &Conn, id: u64, address: &str) -> Result<ServerMsg> {
        let t = self.terminal_at(conn, address)?;
        let (from, from_name, at) = (t.session(), t.session_name(), t.address());
        if conn.role_in(&t)? != Role::Owner {
            bail!("only an owner of {from_name} can move {at} to a private session");
        }
        self.not_handing_over()?;
        // The shared fact, the one the listing says (`SessionInfo::shared`).
        if !self.sessions.lock().unwrap().is_shared(from) {
            bail!("{from_name} isn't shared: {at} is private already");
        }
        if !t.is_running() {
            bail!("{at} has ended: only a running terminal moves to a private session");
        }
        // It and its helpers (theirs too), in the order they go: it first.
        let moving = self.moving_with_its_helpers(&t, from)?;
        let (to, name) = self.sessions.lock().unwrap().begin_private(from)?;
        // Given up whole unless applied, however it ends (refused, or this
        // request dropped at any await).
        let mut held = Moving::begun(self, to);
        // Their records first: a crash from here on brings them back in the
        // new session, never in the shared one.
        self.records_moved(&moving, (to, &name), &mut held);
        if let Err(e) = self.records_written().await {
            held.refused(self).await;
            return Err(e.context("it wasn't moved"));
        }
        // A grant of some sessions that let an Owner move it (the harness's,
        // tests'; never the trust store's, which gives no Owner) sees it there.
        if let Grant::Sessions(g) = &conn.grant {
            g.give(to, Role::Owner);
            self.reshare();
            held.granted(g.clone());
        }
        let patch = moved_in_the_file(&moving, from, (to, name));
        let (me, by, mover) = (self.me.clone(), conn.who(Role::Owner), conn.id);
        let taken = moving.clone();
        // No session's history records it: the move is silent.
        let apply = move || {
            let d = me.upgrade().context("the daemon is stopping")?;
            d.sessions.lock().unwrap().take_private(&taken, to, &by, mover)
        };
        let evicted = match self.persist(patch, apply).await {
            Ok(evicted) => evicted,
            Err(e) => {
                held.refused(self).await;
                return Err(e.context("it wasn't moved"));
            }
        };
        held.applied();
        for (x, gone) in &evicted {
            self.close_taken(x, gone).await;
        }
        Ok(ServerMsg::MovedPrivate { id, session: to, terminal: t.address() })
    }

    /// `t` and its helpers, and theirs in turn, as they go to a private
    /// session together ("Helpers go with
    /// parent"), `t` first: only those in its session, and those
    /// that have ended too, with their last screens. Refused,
    /// changing nothing: `t` a helper itself (its parent decides), all of
    /// the session's terminals going (the last of a session can't
    /// leave it), and any tab of the shared layout left with no pane: `t`
    /// its tab's only pane, a helper its tab's only pane, or `t` and
    /// its helpers all of a tab's panes (a private move never closes a
    /// tab).
    fn moving_with_its_helpers(&self, t: &Arc<Terminal>, session: u64) -> Result<Vec<Arc<Terminal>>> {
        let sessions = self.sessions.lock().unwrap();
        let Some(s) = sessions.get(session) else { bail!("the session ended meanwhile") };
        if let Some((parent, _)) = t.parent() {
            let of = s.terminals().iter().find(|x| x.id() == parent).map(|x| x.address());
            let of = of.unwrap_or_else(|| proto::id_address(parent));
            bail!("{} is a helper of {of}: it moves only with it", t.address());
        }
        // A tab's only pane never leaves a shared session: taking it would
        // close a tab of the layout everyone shares ("No, never"). One in no
        // tab has no pane to close.
        let its_tab = s.tabs().iter().find(|tab| panes_of(tab).any(|shown| shown == t.id()));
        if its_tab.is_some_and(|tab| panes_of(tab).count() == 1) {
            bail!("{} is its tab's only pane: it can't leave {}", t.address(), s.name());
        }
        let mut moving = vec![t.clone()];
        let mut at = 0;
        while at < moving.len() {
            let parent = moving[at].id();
            for x in s.terminals() {
                if x.parent().map(|p| p.0) == Some(parent) && !moving.iter().any(|m| Arc::ptr_eq(m, x)) {
                    moving.push(x.clone());
                }
            }
            at += 1;
        }
        if moving.len() == s.terminals().len() {
            match moving.len() {
                1 => bail!("{} is the only terminal of {}: it can't leave it", t.address(), s.name()),
                _ => bail!("{} and its helpers are all of {}'s terminals: they can't leave it", t.address(), s.name()),
            }
        }
        // Nor does a helper's going close a tab: a private move never closes a tab of the
        // shared layout, so the whole move is refused, nothing moved,
        // where a tab would be left with no pane. Helpers in no tab go.
        let goes = |shown: u64| moving.iter().any(|m| m.id() == shown);
        if let Some(tab) = s.tabs().iter().find(|tab| panes_of(tab).all(goes)) {
            let (at, name) = (t.address(), s.name());
            let alone = panes_of(tab).next().filter(|_| panes_of(tab).count() == 1);
            match alone.and_then(|id| moving.iter().find(|m| m.id() == id)) {
                Some(helper) => {
                    bail!("{}, a helper of {at}, is its tab's only pane: {at} can't leave {name}", helper.address())
                }
                None => bail!("{at} and its helpers are all of a tab's panes: they can't leave {name}"),
            }
        }
        Ok(moving)
    }

    /// Each of `moving`'s records says it is in session `to`, called
    /// `name`, from now on, `held` keeping what each said before.
    fn records_moved(&self, moving: &[Arc<Terminal>], (to, name): (u64, &str), held: &mut Moving) {
        for x in moving {
            let key = (x.link().hello.instance, x.holder_id());
            let placed = InSession { session: to, id: x.id(), number: x.number(), name: x.name() };
            let address = match x.name() {
                Some(n) => format!("{name}/{n}"),
                None => format!("{name}/{}", x.number()),
            };
            let mut records = self.records.lock().unwrap();
            held.record_was(key, records.get(&key).cloned());
            if let Some(r) = records.get_mut(&key) {
                r.session = Some(placed);
                r.name = address;
            }
        }
    }

    /// Close every channel on `t` of the connections in `evicted`, which no
    /// longer watch it: each is sent `Closed` and nothing else, neither why
    /// nor who moved it, as no one else sees the new session; its forwarder ended by
    /// itself at the move, and is let, for at most [`flush_wait`]. As a
    /// revoked session's channels are closed, each number held until its
    /// `Closed` is queued; one that doesn't take it within [`flush_wait`]
    /// is let be.
    async fn close_taken(&self, t: &Arc<Terminal>, evicted: &[u64]) {
        let conns: Vec<Conn> =
            self.conns.lock().unwrap().values().filter(|c| evicted.contains(&c.id)).cloned().collect();
        for conn in conns {
            let mut told = Vec::new();
            for channel in conn.close_held(|x| std::ptr::eq(x, Arc::as_ptr(t)), Some(flush_wait())).await {
                told.push((channel, ServerMsg::Closed));
            }
            let send_all = async {
                for msg in told {
                    let closed = matches!(msg.1, ServerMsg::Closed).then_some(msg.0);
                    if conn.out.send(msg).await.is_err() {
                        return;
                    }
                    if let Some(n) = closed {
                        conn.closed(n);
                    }
                }
            };
            let _ = tokio::time::timeout(flush_wait(), send_all).await;
        }
    }
}

/// The sessions file with `moving` taken out of session `from` into the
/// new session `to`, called `name`: each as the file had it, else as it is.
fn moved_in_the_file(
    moving: &[Arc<Terminal>],
    from: u64,
    (to, name): (u64, String),
) -> impl FnOnce(&mut SessionsFile) + Send + 'static {
    let entries: Vec<(u64, TerminalEntry)> = moving.iter().map(|x| (x.id(), x.entry())).collect();
    move |file: &mut SessionsFile| {
        let mut moved = Vec::new();
        for (gone, entry) in entries {
            let kept = file
                .sessions
                .iter_mut()
                .find(|s| s.id == from)
                .and_then(|s| s.terminals.iter().position(|e| e.id == gone).map(|at| s.terminals.remove(at)));
            moved.push(kept.unwrap_or(entry));
        }
        moved.sort_by_key(|e| e.number);
        match file.sessions.iter_mut().find(|s| s.id == to) {
            Some(s) => s.terminals = moved,
            None => file.sessions.push(SessionRecord { id: to, name, terminals: moved }),
        }
    }
}

/// The terminals `tab`'s panes show.
fn panes_of(tab: &proto::Tab) -> impl Iterator<Item = u64> + '_ {
    tab.parts.iter().filter_map(|p| match *p {
        proto::Part::Pane { terminal, .. } => Some(terminal),
        proto::Part::Split { .. } => None,
    })
}
