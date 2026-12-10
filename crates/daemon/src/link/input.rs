//! Input: each terminal's input sent in pieces within its holder's bounds
//! and latched while it waits to be written, keys held while the connection
//! is cut, and bracketed pastes followed so one cut short is ended.

use super::{INPUT_FLOOR, Inner, LetGo, Link, MAX_HELD_INPUT, MAX_HOLDER_INPUT, MAX_WAITING_INPUT};
use yori_proto::holder::{self as hp, ToHolder};

/// A bracketed paste's start and end. The daemon sends the end itself when
/// it refuses input to a program inside one, so it never stays in paste mode.
pub(super) const PASTE_START: &[u8] = b"\x1b[200~";
pub(super) const PASTE_END: &[u8] = b"\x1b[201~";

/// What became of a driver's input ([`Link::input`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputTaken {
    /// It is on its way to the program: sent, or held to be sent once its
    /// holder is reached again.
    Sent,
    /// None of it was sent: the terminal's latch is closed, and refuses all
    /// input until it is let go ([`Inner::let_go`]), so what the program
    /// reads is always what was sent, in order, up to the first refusal.
    /// The first refusal of this connection's input since the latch
    /// closed: tell it (about this terminal only, never why another's
    /// input counted).
    Refused,
    /// Only this input was refused (nothing of the program's own waits, and
    /// only the holder's bound is in the way): no latch closes, and later
    /// input that fits is delivered. Tell this connection, each time.
    RefusedOnce,
    /// Refused, and this connection has been told already.
    StillRefused,
}

/// A terminal's input waiting in its holder.
#[derive(Debug, Default)]
pub(super) struct Waiting {
    /// Sent and not yet written to its PTY.
    bytes: u64,
    /// The latch is closed: refusing until it is let go ([`Inner::let_go`]),
    /// once its own program has read what waits for it.
    pub(super) refusing: bool,
    /// The connections told of this latch, so each is told once, and told
    /// again when it is let go.
    pub(super) told: std::collections::BTreeSet<u64>,
    /// Those told of the last latch, let go, whose notice of it hasn't
    /// reached their channel yet ([`Link::taken_again_owed`]).
    owed: std::collections::BTreeSet<u64>,
    /// Whether what was sent leaves the program inside a bracketed paste.
    paste: PasteScan,
}

/// Keys typed into one terminal while this connection is cut (it broke,
/// or the daemon let go of it), held for the connection that reaches its
/// holder again ([`Link::take_held`]). The same latch as [`Waiting`]'s,
/// bounded by [`MAX_HELD_INPUT`].
#[derive(Debug, Default)]
pub(super) struct Holding {
    /// Each input held, in the order it came, with the connection it came
    /// from (0: the daemon's own, a paste's end).
    keys: Vec<(u64, Vec<u8>)>,
    /// Their bytes together.
    bytes: u64,
    /// The latch is closed: refusing until the keys held are sent (or dropped).
    refusing: bool,
    /// The connections told of this latch, each once.
    told: std::collections::BTreeSet<u64>,
    /// Whether what was sent and then held leaves the program inside a
    /// bracketed paste.
    paste: PasteScan,
}

/// The keys held for one terminal while its holder was reached again
/// ([`Link::take_held`]).
#[derive(Debug, Default)]
pub struct HeldKeys {
    /// Each input held, in order, with the connection it came from.
    pub keys: Vec<(u64, Vec<u8>)>,
    /// The connections whose input was refused past the bound meanwhile.
    pub told: std::collections::BTreeSet<u64>,
}

impl HeldKeys {
    /// Everyone to tell if they are dropped: whoever typed them, and whoever
    /// was refused meanwhile.
    pub fn typists(&self) -> std::collections::BTreeSet<u64> {
        self.keys.iter().map(|(from, _)| *from).filter(|from| *from != 0).chain(self.told.iter().copied()).collect()
    }
}

/// Follows bracketed pastes through the input sent to one program, in
/// whatever pieces it comes: inside one from `ESC [200~` until `ESC [201~`.
#[derive(Debug, Default, Clone)]
pub(super) struct PasteScan {
    pub(super) open: bool,
    /// The last bytes sent (fewer than a marker), for a marker split
    /// between two pieces.
    pub(super) tail: Vec<u8>,
}

impl PasteScan {
    pub(super) fn feed(&mut self, bytes: &[u8]) {
        // The last marker sent says: one wholly in `bytes` comes after any
        // that crosses into it from before.
        let keep = PASTE_END.len() - 1;
        let across = || {
            let mut joined = self.tail.clone();
            joined.extend_from_slice(&bytes[..bytes.len().min(keep)]);
            last_marker(&joined)
        };
        if let Some(open) = last_marker(bytes).or_else(across) {
            self.open = open;
        }
        if bytes.len() >= keep {
            self.tail = bytes[bytes.len() - keep..].to_vec();
        } else {
            self.tail.extend_from_slice(bytes);
            let cut = self.tail.len().saturating_sub(keep);
            self.tail.drain(..cut);
        }
    }
}

/// The last paste marker in `bytes`: `Some(true)` a start, `Some(false)` an end.
fn last_marker(bytes: &[u8]) -> Option<bool> {
    let mut end = bytes.len();
    while let Some(at) = bytes[..end].iter().rposition(|&b| b == 0x1b) {
        let rest = &bytes[at..];
        if rest.starts_with(PASTE_START) {
            return Some(true);
        }
        if rest.starts_with(PASTE_END) {
            return Some(false);
        }
        end = at;
    }
    None
}

impl Inner {
    /// All the input waiting in this holder.
    fn input_total(&self) -> u64 {
        self.input.values().map(|w| w.bytes).sum()
    }

    /// Let go of every latch that may be: its program has read all that
    /// waited for it, whatever other terminals (other sessions') have
    /// waiting. The terminals this daemon shows, with the connections told
    /// of each, to tell them input is taken again.
    pub(super) fn let_go(&mut self) -> LetGo {
        let mut ids = Vec::new();
        for (id, waiting) in &mut self.input {
            if waiting.refusing && waiting.bytes == 0 {
                waiting.refusing = false;
                waiting.owed.clone_from(&waiting.told);
                ids.push((*id, std::mem::take(&mut waiting.told).into_iter().collect()));
            }
        }
        self.shown(ids)
    }

    /// The terminals of `ids` that this daemon shows, with whom to tell.
    pub(super) fn shown(&self, ids: Vec<(u64, Vec<u64>)>) -> LetGo {
        ids.into_iter().filter_map(|(id, told)| Some((self.terminals.get(&id)?.clone(), told))).collect()
    }

    /// Hold connection `from`'s input to terminal `id` while this
    /// connection is cut, after what was held before, unless that would
    /// take it past [`MAX_HELD_INPUT`]: then the latch closes as
    /// [`Link::input`]'s does (ending a paste left open, 6 bytes past the
    /// bound), and refuses all input until the keys held are sent.
    fn hold(&mut self, id: u64, from: u64, bytes: &[u8]) -> InputTaken {
        // Held keys follow what was sent: a paste open then is open still.
        let paste = self.input.get(&id).map(|w| w.paste.clone()).unwrap_or_default();
        let held = self.held.entry(id).or_insert_with(|| Holding { paste, ..Holding::default() });
        if held.refusing {
            return if held.told.insert(from) { InputTaken::Refused } else { InputTaken::StillRefused };
        }
        let after = held.bytes.saturating_add(bytes.len() as u64);
        if after > MAX_HELD_INPUT {
            held.refusing = true;
            held.told = [from].into();
            if std::mem::take(&mut held.paste.open) {
                held.bytes += PASTE_END.len() as u64;
                held.paste.tail.clear();
                held.keys.push((0, PASTE_END.to_vec()));
            }
            return InputTaken::Refused;
        }
        held.bytes = after;
        held.paste.feed(bytes);
        held.keys.push((from, bytes.to_vec()));
        InputTaken::Sent
    }
}

impl Link {
    /// Send terminal `id` connection `from`'s input, in pieces of at most
    /// [`hp::MAX_INPUT`], in order, unless that would take what waits for
    /// it past [`MAX_WAITING_INPUT`], or for its holder's programs together
    /// past [`MAX_HOLDER_INPUT`] (but for its first [`INPUT_FLOOR`]): then the terminal's latch closes, and
    /// refuses all input to it until it is let go. The daemon decides this,
    /// whatever its clients send. If what was sent left the program inside
    /// a bracketed paste, the daemon ends the paste (`ESC [201~`, past the
    /// bound by those 6 bytes) as the latch closes, so the program never
    /// waits in paste mode for an end the latch would refuse.
    ///
    /// Called under the terminal's lock, so no other input lands between
    /// the pieces; it takes this link's own lock only briefly (lock order:
    /// terminal, then link).
    ///
    /// Once this connection is cut (it broke, or the daemon let go of it)
    /// and until the daemon reaches the holder again, the input is held
    /// instead, decided under this link's lock, so none goes to a writer
    /// that is gone: at most [`MAX_HELD_INPUT`], past which the latch
    /// closes ([`Inner::hold`]). The daemon sends what was held through the
    /// new connection, first ([`Link::take_held`]), or drops it, saying so.
    pub fn input(&self, id: u64, from: u64, bytes: &[u8]) -> InputTaken {
        // Held while the pieces are queued, so they are in order with a
        // `Watch`, which starts the count again ([`Link::watch`]).
        let mut inner = self.inner.lock().unwrap();
        if inner.cut() {
            return inner.hold(id, from, bytes);
        }
        self.send_input(&mut inner, id, from, bytes)
    }

    /// [`Link::input`], but only while this connection is the holder's:
    /// `None`, nothing sent or held, once it is cut.
    pub fn input_while_connected(&self, id: u64, from: u64, bytes: &[u8]) -> Option<InputTaken> {
        let mut inner = self.inner.lock().unwrap();
        if inner.cut() {
            return None;
        }
        Some(self.send_input(&mut inner, id, from, bytes))
    }

    /// [`Link::input`] through this connection, under its lock.
    fn send_input(&self, inner: &mut Inner, id: u64, from: u64, bytes: &[u8]) -> InputTaken {
        if self.speaks.has(6) {
            let total = inner.input_total();
            let waiting = inner.input.entry(id).or_default();
            if waiting.refusing {
                // Whoever drives now (a new driver, or the same person
                // again), once each a latch.
                return if waiting.told.insert(from) { InputTaken::Refused } else { InputTaken::StillRefused };
            }
            let more = bytes.len() as u64;
            let after = waiting.bytes.saturating_add(more);
            // The holder's bound counts only past the floor, so typing into
            // a terminal with little waiting always gets through, whatever
            // other sessions' programs have waiting.
            let own_full = after > MAX_WAITING_INPUT;
            let holder_full = after > INPUT_FLOOR && total.saturating_add(more) > MAX_HOLDER_INPUT;
            if own_full || holder_full {
                // A latch closes only on what this program has waiting: one
                // with nothing of its own (more than the floor at once while
                // other programs fill the holder) is refused just this
                // input, so nothing another session does keeps it refusing.
                let latch = own_full || waiting.bytes > 0;
                if latch {
                    waiting.refusing = true;
                    waiting.told = [from].into();
                    waiting.owed.clear();
                }
                if std::mem::take(&mut waiting.paste.open) {
                    waiting.bytes += PASTE_END.len() as u64;
                    waiting.paste.tail.clear();
                    let _ = self.out.send(ToHolder::Input { id, bytes: PASTE_END.to_vec() });
                }
                return if latch { InputTaken::Refused } else { InputTaken::RefusedOnce };
            }
            waiting.bytes += more;
            waiting.paste.feed(bytes);
        }
        for chunk in bytes.chunks(hp::MAX_INPUT) {
            let _ = self.out.send(ToHolder::Input { id, bytes: chunk.to_vec() });
        }
        InputTaken::Sent
    }

    /// The holder wrote `bytes` more of terminal `id`'s input to its PTY.
    /// Returns the terminals whose latch that let go, and whom to tell.
    pub(super) fn wrote(&self, id: u64, bytes: u64) -> LetGo {
        let mut inner = self.inner.lock().unwrap();
        let Some(waiting) = inner.input.get_mut(&id) else { return Vec::new() };
        // Saturating: a holder reached again also counts what it writes of
        // what an earlier connection sent.
        waiting.bytes = waiting.bytes.saturating_sub(bytes);
        inner.let_go()
    }

    /// Member `member` no longer watches terminal `id` (its channel closed,
    /// or its connection ended): nothing more is told it of this latch.
    pub fn forget_member(&self, id: u64, member: u64) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(w) = inner.input.get_mut(&id) {
            w.told.remove(&member);
            w.owed.remove(&member);
        }
        if let Some(h) = inner.held.get_mut(&id) {
            h.told.remove(&member);
        }
    }

    /// The keys held for terminal `id` since this connection was cut
    /// ([`Link::input`]), taken: to send through the connection that
    /// reached its holder again, or to drop. `None` if none were typed.
    pub fn take_held(&self, id: u64) -> Option<HeldKeys> {
        let held = self.inner.lock().unwrap().held.remove(&id)?;
        Some(HeldKeys { keys: held.keys, told: held.told })
    }

    /// How many bytes of keys are held for terminal `id` ([`Link::input`]).
    pub fn input_held(&self, id: u64) -> u64 {
        self.inner.lock().unwrap().held.get(&id).map_or(0, |h| h.bytes)
    }

    /// The connections `told` that terminal `id`'s input was refused while
    /// keys were held for it, now that they have been sent through this
    /// connection: those to tell its input is taken again now, unless
    /// its latch here closed as they were sent, which tells them once it
    /// lets go.
    pub fn taken_again_after_held(&self, id: u64, told: std::collections::BTreeSet<u64>) -> Vec<u64> {
        if told.is_empty() {
            return Vec::new();
        }
        let mut inner = self.inner.lock().unwrap();
        let waiting = inner.input.entry(id).or_default();
        if waiting.refusing {
            waiting.told.extend(told);
            return Vec::new();
        }
        waiting.owed.extend(told.iter().copied());
        told.into_iter().collect()
    }

    /// Member `member`'s channel of terminal `id` was sent the notice that
    /// its input is taken again: nothing more is owed it.
    pub fn taken_again_sent(&self, id: u64, member: u64) {
        if let Some(w) = self.inner.lock().unwrap().input.get_mut(&id) {
            w.owed.remove(&member);
        }
    }

    /// Whether member `member` is owed the notice that terminal `id`'s
    /// input is taken again (one its channel lost, falling so far behind it
    /// was redrawn): true once, then it counts as sent.
    pub fn taken_again_owed(&self, id: u64, member: u64) -> bool {
        self.inner.lock().unwrap().input.get_mut(&id).is_some_and(|w| w.owed.remove(&member))
    }

    /// How much of terminal `id`'s input waits to be written to its PTY,
    /// as far as this link knows (0 from a holder of legacy before revision 6).
    pub fn input_waiting(&self, id: u64) -> u64 {
        self.inner.lock().unwrap().input.get(&id).map_or(0, |w| w.bytes)
    }
}

/// Tell the connections told of each latch let go that input to its
/// terminal is taken again. Called without the link's lock.
pub(super) fn tell_let_go(tell: LetGo) {
    for (t, told) in tell {
        t.input_taken_again(&told);
    }
}
