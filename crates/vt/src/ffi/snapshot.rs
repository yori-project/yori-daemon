//! Snapshots: a whole terminal encoded, and decoded back.

use super::{GhosttyAllocator, GhosttyResult, GhosttyTerminal};
use std::ffi::{c_int, c_void};
use std::marker::{PhantomData, PhantomPinned};

opaque!(SnapshotDecoderImpl);
pub type GhosttySnapshotDecoder = *mut SnapshotDecoderImpl;

// GhosttySnapshotDecoderOption (snapshot.h).
pub const SNAPSHOT_OPT_MAX_CONTINUATION_BYTES: c_int = 0;
pub const SNAPSHOT_OPT_RETAIN_CONTINUATION: c_int = 1;
pub const SNAPSHOT_OPT_COMPRESS_HISTORY: c_int = 2;

unsafe extern "C" {
    pub fn ghostty_snapshot_encode_alloc(
        terminal: GhosttyTerminal,
        allocator: GhosttyAllocator,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> GhosttyResult;
    pub fn ghostty_snapshot_decoder_new_buf(
        allocator: GhosttyAllocator,
        decoder: *mut GhosttySnapshotDecoder,
        ptr: *const u8,
        len: usize,
    ) -> GhosttyResult;
    pub fn ghostty_snapshot_decoder_decode(
        decoder: GhosttySnapshotDecoder,
        terminal: *mut GhosttyTerminal,
    ) -> GhosttyResult;
    pub fn ghostty_snapshot_decoder_free(decoder: GhosttySnapshotDecoder);
    pub fn ghostty_snapshot_decoder_set(
        decoder: GhosttySnapshotDecoder,
        option: c_int,
        value: *const c_void,
    ) -> GhosttyResult;
}
