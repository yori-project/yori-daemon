//! An owned libghostty-vt render state, freed on drop.

use crate::ffi;
use crate::raw::check;
use anyhow::{Context as _, Result};
use std::ptr::{self, NonNull};

/// An owned `GhosttyRenderState`.
pub(super) struct Handle(NonNull<ffi::RenderStateImpl>);

impl Handle {
    pub(super) fn new() -> Result<Self> {
        let mut state = ptr::null_mut();
        // SAFETY: NULL allocator; valid out pointer.
        check(unsafe { ffi::ghostty_render_state_new(ptr::null(), &mut state) }, "creating a render state")?;
        NonNull::new(state).map(Handle).context("libghostty-vt returned no render state")
    }

    pub(super) fn ptr(&self) -> ffi::GhosttyRenderState {
        self.0.as_ptr()
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own it and free it once.
        unsafe { ffi::ghostty_render_state_free(self.ptr()) }
    }
}
