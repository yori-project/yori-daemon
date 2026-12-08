//! Programs' status reports (`OSC 7501`).

use super::{GhosttyString, GhosttyTerminal};
use std::ffi::{c_int, c_void};

// Programs' status reports (`OSC 7501`, `status.rs`).
pub const OPT_PROGRAM_STATUS: c_int = 46;
// GhosttyProgramStatusState.
pub const PROGRAM_STATUS_IDLE: c_int = 0;
pub const PROGRAM_STATUS_WORKING: c_int = 1;
pub const PROGRAM_STATUS_DONE: c_int = 2;
pub const PROGRAM_STATUS_BLOCKED: c_int = 3;
pub const PROGRAM_STATUS_ERROR: c_int = 4;
pub const PROGRAM_STATUS_CLEAR: c_int = 5;
// GhosttyProgramStatusKind.
pub const PROGRAM_STATUS_KIND_NONE: c_int = 0;
pub const PROGRAM_STATUS_KIND_PERMISSION: c_int = 1;
pub const PROGRAM_STATUS_KIND_QUESTION: c_int = 2;
pub const PROGRAM_STATUS_KIND_AUTH: c_int = 3;

/// `GhosttyTerminalProgramStatus`: one report, borrowed for the callback.
#[repr(C)]
pub struct GhosttyTerminalProgramStatus {
    pub size: usize,
    pub state: c_int,
    pub kind: c_int,
    pub progress: i8,
    pub id: GhosttyString,
    pub app: GhosttyString,
    pub title: GhosttyString,
    pub message: GhosttyString,
}

/// `GhosttyTerminalProgramStatusFn`.
pub type ProgramStatusFn =
    unsafe extern "C" fn(terminal: GhosttyTerminal, userdata: *mut c_void, report: *const GhosttyTerminalProgramStatus);
