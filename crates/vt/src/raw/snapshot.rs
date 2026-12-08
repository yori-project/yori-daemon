//! A terminal saved as libghostty-vt's snapshot, and one decoded back from it.

use super::{Raw, check, take_buffer};
use crate::ffi;
use anyhow::{Result, bail};
use std::ffi::{c_int, c_void};
use std::ptr;

impl Raw {
    /// A full copy of this terminal (both screens, scrollback, modes,
    /// parser state), through the library's snapshot encoder. Callbacks
    /// aren't copied.
    pub fn snapshot_copy(&self) -> Result<Raw> {
        Raw::from_snapshot(&self.snapshot()?, crate::redraw::MAX_CONTINUATION)
    }

    /// The library's snapshot of this terminal, as bytes.
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        let (mut out, mut len) = (ptr::null_mut(), 0);
        // SAFETY: live handle; out pointers are valid.
        check(
            unsafe { ffi::ghostty_snapshot_encode_alloc(self.ptr(), ptr::null(), &mut out, &mut len) },
            "saving a snapshot",
        )?;
        // SAFETY: returned by encode_alloc with the default allocator.
        Ok(unsafe { take_buffer(out, len) })
    }

    /// A terminal decoded from snapshot `bytes`, which may be anything:
    /// the library checks every record (CRC, order, completeness) and
    /// fails cleanly. An unfinished sequence longer than `max_continuation`
    /// is refused; the continuation is kept, so the restored terminal can
    /// be redrawn and snapshotted again; its history is stored compressed.
    pub fn from_snapshot(bytes: &[u8], max_continuation: usize) -> Result<Raw> {
        let mut decoder = ptr::null_mut();
        // SAFETY: `bytes` outlives the decoder, which is freed below.
        check(
            unsafe { ffi::ghostty_snapshot_decoder_new_buf(ptr::null(), &mut decoder, bytes.as_ptr(), bytes.len()) },
            "reading a snapshot",
        )?;
        if decoder.is_null() {
            bail!("libghostty-vt returned no snapshot decoder");
        }
        let decoded = (|| {
            let retain = true;
            let compress = true;
            let options: [(c_int, *const c_void); 3] = [
                (ffi::SNAPSHOT_OPT_MAX_CONTINUATION_BYTES, (&raw const max_continuation).cast()),
                (ffi::SNAPSHOT_OPT_RETAIN_CONTINUATION, (&raw const retain).cast()),
                (ffi::SNAPSHOT_OPT_COMPRESS_HISTORY, (&raw const compress).cast()),
            ];
            for (option, value) in options {
                // SAFETY: the decoder is live and unused yet; `value` points
                // at the type each option documents, alive for the call.
                check(unsafe { ffi::ghostty_snapshot_decoder_set(decoder, option, value) }, "setting up a decoder")?;
            }
            let mut terminal = ptr::null_mut();
            // SAFETY: decoder live; decode runs to the end of the snapshot.
            // On failure the decoder is poisoned and only freed (below).
            check(unsafe { ffi::ghostty_snapshot_decoder_decode(decoder, &mut terminal) }, "restoring a snapshot")?;
            Raw::adopt(terminal)
        })();
        // SAFETY: created above, freed once, never touched after; the
        // decoded terminal (if any) is ours either way.
        unsafe { ffi::ghostty_snapshot_decoder_free(decoder) };
        decoded
    }
}
