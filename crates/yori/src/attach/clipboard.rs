//! Clipboard reads by programs are never allowed.
//!
//! The daemon takes them out of what it sends every client; `yori attach`
//! takes them out again, as a second line, with the same filter
//! (`yori_vt::clipboard`): out of the bytes it passes straight through
//! ([`Reads`]), and a cropped window never gets them (`crop::passes`, with
//! [`is_read`]). Clipboard writes still pass.

pub use yori_vt::clipboard::{Reads, is_read};
