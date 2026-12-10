//! How much a terminal's channel may be sent before its client gives
//! credit back: 0.1.1's daemon and clients each count it alike, so a
//! later release's must too.
//!
//! Frozen as 0.1.1 has them (at the root of `yori_proto` there).

/// The bytes of credit each terminal channel starts with, and the most it
/// ever has.
pub const CHANNEL_CREDIT: u32 = 1 << 20;

/// What each credited message costs besides its bytes.
pub const MESSAGE_CREDIT: usize = 64;

/// The credit a redraw or output of `bytes` takes: [`MESSAGE_CREDIT`] plus
/// its length.
pub fn credit_for(bytes: usize) -> usize {
    MESSAGE_CREDIT.saturating_add(bytes)
}
