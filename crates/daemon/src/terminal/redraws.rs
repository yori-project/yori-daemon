//! Redraws and histories of its screen: each built once per screen state,
//! within one message, and shared by every receiver.

use super::State;
use bytes::Bytes;
use std::sync::{Arc, Mutex};
use yori_vt::Screen;

/// The most a redraw may take in one message: a frame (protocol.md) less
/// room for the rest of the message.
pub(super) const SCREEN_BUDGET: usize = yori_proto::MAX_FRAME - 64 * 1024;

/// Which state of a screen a redraw is of: every change moves one of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScreenState {
    applied: u64,
    size: (u16, u16),
    resizes: u64,
}

/// A redraw of the screen at `at`: its bytes, shared by every receiver
/// rather than copied, or why it can't be sent (too big for a message).
pub(super) struct Cached {
    at: ScreenState,
    redraw: Redraw,
}

/// A redraw, or why it can't be sent. Cloning it shares the bytes.
pub type Redraw = std::result::Result<Bytes, Arc<str>>;

/// The history of the screen at `at`, as `lines` asked for it (one of
/// [`HISTORY_SIZES`]).
pub(super) struct CachedHistory {
    at: ScreenState,
    history: PendingHistory,
}

/// The numbers of lines a history is built for: one asked for is rounded
/// up to the next, so attaches at one screen state share at most this
/// many builds however many lines each asks for. The
/// app asks for the most.
pub const HISTORY_SIZES: [usize; 3] = [100, 1_000, yori_proto::MAX_HISTORY_LINES as usize];

/// `lines` rounded up to one of [`HISTORY_SIZES`]; none stays none.
pub fn history_size(lines: usize) -> usize {
    if lines == 0 {
        return 0;
    }
    HISTORY_SIZES.into_iter().find(|&size| lines <= size).unwrap_or(HISTORY_SIZES[HISTORY_SIZES.len() - 1])
}

/// A history of one screen state, being built or built: written out once,
/// from a snapshot of the screen taken under the terminal's lock, on a
/// blocking thread (it takes tens of milliseconds), and shared by every
/// joiner who asked for as many lines at that state.
#[derive(Clone)]
pub struct PendingHistory(Arc<HistoryBuild>);

struct HistoryBuild {
    lines: usize,
    /// The snapshot it is built from, until it is built.
    from: Mutex<Option<Arc<Vec<u8>>>>,
    built: tokio::sync::OnceCell<Bytes>,
    /// The terminal's count of histories built.
    builds: Arc<std::sync::atomic::AtomicU64>,
}

impl PendingHistory {
    fn ready(bytes: Bytes) -> PendingHistory {
        let builds = Arc::default();
        let built = tokio::sync::OnceCell::new_with(Some(bytes));
        PendingHistory(Arc::new(HistoryBuild { lines: 0, from: Mutex::new(None), built, builds }))
    }

    /// Its bytes: built now if nobody has yet (or the one building gave
    /// up waiting). Empty if the library can't write it out (an unusable
    /// screen): a pane then starts without history, as before.
    pub async fn bytes(&self) -> Bytes {
        let b = &self.0;
        let bytes = b
            .built
            .get_or_init(|| async {
                let Some(from) = b.from.lock().unwrap().clone() else { return Bytes::new() };
                let (lines, builds) = (b.lines, b.builds.clone());
                tokio::task::spawn_blocking(move || {
                    builds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let screen = Screen::from_snapshot(&from);
                    match screen.and_then(|s| s.history(lines, yori_proto::MAX_HISTORY_BYTES)) {
                        Ok(history) => Bytes::from(history.bytes),
                        Err(_) => Bytes::new(),
                    }
                })
                .await
                .unwrap_or_default()
            })
            .await
            .clone();
        b.from.lock().unwrap().take();
        bytes
    }
}

impl State {
    fn at(&self) -> ScreenState {
        ScreenState { applied: self.applied, size: self.screen.size(), resizes: self.resizes }
    }

    /// The redraw of the screen as it is now, within one message
    /// ([`Screen::redraw_within`]: without the primary screen behind an
    /// alternate one if it must, else why it can't be sent). Built now if
    /// nobody needed it at this state yet, under the terminal lock (so it and
    /// the events after it agree), and kept for the next who does.
    pub(super) fn redraw(&mut self) -> Redraw {
        let at = self.at();
        if let Some(cached) = self.redraw.as_ref().filter(|c| c.at == at) {
            return cached.redraw.clone();
        }
        let redraw = match self.screen.redraw_within(SCREEN_BUDGET) {
            // Without an OSC the clipboard filter holds back or drops, so a
            // joiner gets exactly what everyone here was sent.
            Ok(bytes) => Ok(Bytes::from(self.clipboard.redraw(bytes, self.screen.continuation().as_deref()))),
            Err(e) => Err(Arc::from(format!("{e:#}"))),
        };
        self.redraws_built += 1;
        self.redraw = Some(Cached { at, redraw: redraw.clone() });
        redraw
    }

    /// The newest `lines` rows of the screen's history (rounded up to one
    /// of [`HISTORY_SIZES`]), at most [`yori_proto::MAX_HISTORY_BYTES`], of the
    /// screen as it is now, so it, the redraw and the events after them agree.
    /// Only a snapshot of the screen is taken here, under the terminal lock, if
    /// nobody asked for as many at this state yet; the history is written out
    /// from it elsewhere ([`PendingHistory::bytes`]), and kept for the next who
    /// asks.
    pub(super) fn history(&mut self, lines: usize) -> PendingHistory {
        let lines = history_size(lines);
        if lines == 0 {
            return PendingHistory::ready(Bytes::new());
        }
        let at = self.at();
        self.histories.retain(|c| c.at == at);
        if let Some(cached) = self.histories.iter().find(|c| c.history.0.lines == lines) {
            return cached.history.clone();
        }
        let history = match self.screen.snapshot() {
            Ok(snapshot) => PendingHistory(Arc::new(HistoryBuild {
                lines,
                from: Mutex::new(Some(Arc::new(snapshot))),
                built: tokio::sync::OnceCell::new(),
                builds: self.histories_built.clone(),
            })),
            Err(_) => PendingHistory::ready(Bytes::new()),
        };
        self.histories.push(CachedHistory { at, history: history.clone() });
        history
    }
}
