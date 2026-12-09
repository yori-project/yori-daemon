//! A program's pid as it printed it on a screen (`pid-$$`), which tells
//! whether the program running after a restart is the one before.

use anyhow::{Result, ensure};

/// The pid printed right after `marker` on `screen`: the digits there.
/// Read it once the line is whole on the screen (seen up to what the
/// program printed after it), or a pid still arriving reads short.
pub(super) fn pid_after(screen: &str, marker: &str) -> Result<String> {
    let after = screen.split(marker).nth(1).unwrap_or_default();
    let pid: String = after.chars().take_while(char::is_ascii_digit).collect();
    ensure!(!pid.is_empty(), "no pid after {marker:?} on the screen: {screen:?}");
    Ok(pid)
}
