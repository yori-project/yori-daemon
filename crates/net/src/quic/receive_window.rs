//! A connection's receive window: what it lets the other end send that
//! it hasn't read. Set in one place, so asking the other end for an
//! acknowledgement leaves it as it is.

use std::sync::Mutex;

/// A connection's receive window now: its transport's, until a forward
/// connection's machine end lets the forwards in
/// ([`Connection::let_forwards_in`](super::Connection::let_forwards_in)).
#[derive(Debug)]
pub(super) struct ReceiveWindow(Mutex<u32>);

impl ReceiveWindow {
    /// The window a connection's transport gave it.
    pub(super) fn new(window: u32) -> ReceiveWindow {
        ReceiveWindow(Mutex::new(window))
    }

    /// From now on, `window`.
    pub(super) fn set(&self, conn: &quinn::Connection, window: u32) {
        let mut now = self.0.lock().unwrap_or_else(|e| e.into_inner());
        conn.set_receive_window(quinn::VarInt::from_u32(window));
        *now = window;
    }

    /// Ask the other end for an acknowledgement. quinn has no ping to ask
    /// for; a byte more of the receive window is a `MAX_DATA` frame, which
    /// the other end must acknowledge. The byte is held back from the next
    /// credit, so the window stays as it was: quinn never shrinks credit it
    /// gave, only what it gives after, so a window set to any other than
    /// the connection's own would hold it to that from then on. Each call
    /// also wakes the connection.
    pub(super) fn ask_for_an_ack(&self, conn: &quinn::Connection) {
        let window = self.0.lock().unwrap_or_else(|e| e.into_inner());
        conn.set_receive_window(quinn::VarInt::from_u32(*window - 1));
        conn.set_receive_window(quinn::VarInt::from_u32(*window));
    }
}
