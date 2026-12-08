//! What `yori connect` runs on the server, and what
//! it reads back. Every step is a short `sh` script fed on the session's
//! stdin (`sh -s -- <safe words>`), so the server's login shell, whatever
//! it is, only ever reads `sh -s`, and nothing is quoted for it. The two
//! steps that need data (the binary, this machine's key and name) have a
//! fixed command line every shell reads alike, and their data on stdin.
//!
//! Nothing here runs `sudo` or touches anything outside the user's home
//! (unit tests check every script). Files go in as `~/.local/bin/yori`, a
//! user unit or launch agent, and the daemon's own `~/.yori`; the folders
//! the bootstrap made are written down in `~/.yori/connect-made`, so
//! removing Yori removes exactly those, if they're empty by then.

mod agent;
pub mod build;
pub mod install;
pub mod keeping;
pub mod probe;
pub mod remove;
mod unit;

/// The user unit's name.
pub const UNIT: &str = "yori-daemon.service";

/// The launch agent's label, and its file's name without `.plist`.
pub const AGENT: &str = "yori-daemon";

/// Where the binary goes, from the home.
pub const BINARY: &str = ".local/bin/yori";

/// The folders the bootstrap may make, from the home, parents first.
pub const FOLDERS: &[&str] = &[".local", ".local/bin", ".config", ".config/systemd", ".config/systemd/user"];

/// The fixed command line that trusts this machine there: its key and its
/// name arrive on stdin, one line each (`--device - --name -`), and the
/// server's key, name and port come back as JSON.
pub const TRUST: &str = "sh -c '\"$HOME/.local/bin/yori\" trust add --device - --name - --json'";

/// Stop trusting this machine there (`$1`, its key): a fresh install taken
/// back after `yori trust add` had run, keeping a `~/.yori` that was there.
pub const UNTRUST: &str = "set -u\n\"$HOME/.local/bin/yori\" trust rm \"$1\" --yes >/dev/null\n";

#[cfg(test)]
mod tests {
    use super::install::{INSTALL, REMEMBER, upload_command};
    use super::keeping::{Keeping, LINGER, restart_script, start_script};
    use super::probe::PROBE;
    use super::remove::REMOVE;
    use super::*;

    fn every_script() -> Vec<String> {
        let mut all = vec![
            PROBE.to_string(),
            INSTALL.to_string(),
            REMEMBER.to_string(),
            TRUST.to_string(),
            restart_script(),
            LINGER.to_string(),
            REMOVE.to_string(),
            UNTRUST.to_string(),
            upload_command("0123abcd"),
        ];
        all.extend([Keeping::Unit, Keeping::Agent, Keeping::Detached].map(start_script));
        all
    }

    #[test]
    fn no_script_runs_sudo_or_reaches_outside_the_home() {
        for s in every_script() {
            assert!(!s.contains("sudo") && !s.contains("su "), "{s}");
            // The launch agent's XML lines hold no path but $HOME's.
            let shell: Vec<&str> = s.lines().filter(|l| !l.starts_with('<')).collect();
            for w in shell.join("\n").split_whitespace() {
                // No absolute path but /dev/null and /proc (read): every
                // file is under $HOME.
                let w = w.trim_start_matches(|c: char| c.is_ascii_digit()).trim_matches(|c| "\"'();<>|&".contains(c));
                if w.starts_with('/') && w[1..].contains('/') {
                    assert!(w == "/dev/null" || w.starts_with("/proc/"), "{w} in\n{s}");
                }
            }
        }
    }

    #[test]
    fn the_two_fixed_command_lines_are_read_alike_by_every_shell() {
        // Single quotes around it all, nothing a login shell expands
        // inside them (no newline, no `!` for csh, no single quote).
        for c in [upload_command("0123abcd"), TRUST.to_string()] {
            let inner = c.strip_prefix("sh -c '").and_then(|c| c.strip_suffix('\'')).unwrap();
            assert!(!inner.contains('\'') && !inner.contains('\n') && !inner.contains('!'), "{c}");
        }
    }

    #[test]
    fn lingering_is_its_own_step() {
        for s in every_script().iter().filter(|s| s.as_str() != LINGER) {
            assert!(!s.contains("enable-linger"), "only LINGER turns lingering on:\n{s}");
        }
    }
}
