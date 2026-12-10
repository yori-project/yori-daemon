//! Keeping the daemon running there: started under a user unit, a launch
//! agent or detached; restarted onto a new build, its unit or agent brought
//! to this build's first; and lingering, turned on only on a yes.

use super::{AGENT, UNIT, agent, unit};

/// How the daemon is kept running there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeping {
    /// A systemd user unit, enabled and started.
    Unit,
    /// A launch agent, loaded.
    Agent,
    /// Started detached: no user manager (a container). It won't survive a reboot.
    Detached,
}

/// Start the daemon, kept running as `keeping` says, and wait for its
/// socket. A start command that fails (`systemctl`, `launchctl`, `yori
/// net`) ends the script at once, saying which and its exit status after
/// what it said itself: nothing would make the socket appear.
pub fn start_script(keeping: Keeping) -> String {
    let wait = r#"i=0
while [ ! -S "$HOME/.yori/daemon.sock" ]; do
  i=$((i + 1))
  if [ "$i" -gt 100 ]; then echo "its daemon didn't start within 10 s; see ~/.yori/daemon.log" >&2; exit 5; fi
  sleep 0.1
done
"#;
    match keeping {
        Keeping::Unit => format!(
            "set -u\nmkdir -p \"$HOME/.config/systemd/user\"\n\
             cat > \"$HOME/.config/systemd/user/{UNIT}\" <<'YORI_UNIT'\n{}YORI_UNIT\n\
             systemctl --user daemon-reload\n\
             systemctl --user enable --now {UNIT} || {{ s=$?; echo \"\\`systemctl --user enable --now {UNIT}\\` \
             failed (exit $s)\" >&2; exit 5; }}\n{wait}",
            unit::file()
        ),
        Keeping::Agent => format!(
            "set -u\nmkdir -p \"$HOME/Library/LaunchAgents\"\nf=\"$HOME/Library/LaunchAgents/{AGENT}.plist\"\n\
             cat > \"$f\" <<YORI_AGENT\n{}YORI_AGENT\n\
             launchctl bootstrap \"gui/$(id -u)\" \"$f\" 2>/dev/null || launchctl load -w \"$f\" || {{ s=$?; \
             echo \"\\`launchctl load -w $f\\` failed (exit $s)\" >&2; exit 5; }}\n{wait}",
            agent::file()
        ),
        Keeping::Detached => format!(
            "set -u\n\"$HOME/.local/bin/yori\" net >/dev/null || {{ s=$?; echo \"\\`yori net\\` failed (exit $s)\" >&2; \
             exit 5; }}\n{wait}"
        ),
    }
}

/// `yori restart` there, onto the build just installed, keeping every
/// terminal (in place, when its unit or agent started the daemon). First
/// its unit ([`unit::update_script`]) or agent ([`agent::update_script`])
/// is brought to this build's, so the daemon its manager starts next
/// restarts in place too. The running daemon is never restarted through
/// its manager.
pub fn restart_script() -> String {
    format!("set -u\n{}{}\"$HOME/.local/bin/yori\" restart\n", unit::update_script(), agent::update_script())
}

/// Lingering on for this user, only once the person said yes. No root.
pub const LINGER: &str = "set -u\nloginctl enable-linger \"$(id -un)\"\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_keeps_the_daemon_and_never_its_terminals() {
        let unit = unit::file();
        // `--service`: an update restarts it in place, so the unit keeps it.
        assert!(unit.contains("ExecStart=%h/.local/bin/yori daemon --service\n"), "{unit}");
        assert!(unit.contains("KillMode=process") && unit.contains("WantedBy=default.target"), "{unit}");
        let agent = agent::file();
        let program = "<string>$HOME/.local/bin/yori</string><string>daemon</string><string>--service</string>";
        assert!(agent.contains(program), "{agent}");
        assert!(agent.contains(&format!("<key>Label</key><string>{AGENT}</string>")), "{agent}");
        assert!(start_script(Keeping::Unit).contains(&unit), "the unit written is the unit tested");
        assert!(!start_script(Keeping::Detached).contains("systemctl"));
        // An update writes them again as this build does (only if this
        // bootstrap wrote them), then restarts, never through the manager.
        let restart = restart_script();
        assert!(restart.contains(&unit) && restart.contains(&agent), "{restart}");
        assert!(restart.contains(&unit::update_script()) && restart.contains(&agent::before_service()), "{restart}");
        assert!(restart.ends_with("\"$HOME/.local/bin/yori\" restart\n"), "{restart}");
        assert!(!restart.contains("systemctl --user restart") && !restart.contains("launchctl"), "{restart}");
    }

    /// Run the start script for `keeping` with `sh` in the scratch home
    /// `home`, with stand-ins for `yori`, `systemctl` and `launchctl` that
    /// say `said` and exit `code`: its exit status and stderr.
    fn run_start_script(home: &std::path::Path, keeping: Keeping, said: &str, code: i32) -> (Option<i32>, String) {
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["yori", "systemctl", "launchctl"] {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\necho \"{said}\" >&2\nexit {code}\n")).unwrap();
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let out = yori_daemon::platform::command::new("sh")
            .arg("-c")
            .arg(start_script(keeping))
            .env_clear()
            .env("HOME", home)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    /// A start command that fails ends the script at once, saying what it
    /// said and which command failed, never waiting out the 10 s for a
    /// socket nothing will make (owner, 2026-11-13); one that succeeds
    /// still waits for the socket, which is there at once here.
    #[test]
    fn a_start_command_that_fails_ends_the_start_at_once_saying_why() {
        let home = scratch_home("start");
        for (keeping, command) in [
            (Keeping::Detached, "`yori net` failed (exit 1)"),
            (Keeping::Unit, &format!("`systemctl --user enable --now {UNIT}` failed (exit 1)")),
            (Keeping::Agent, "failed (exit 1)"),
        ] {
            let (code, stderr) = run_start_script(&home, keeping, "this build is broken", 1);
            assert_eq!(code, Some(5), "{keeping:?}: {stderr}");
            assert!(stderr.contains("this build is broken") && stderr.contains(command), "{keeping:?}: {stderr}");
            // It never got to the wait, which says this after its 10 s.
            assert!(!stderr.contains("didn't start within"), "{keeping:?} waited for the socket: {stderr}");
        }
        let yori = home.join(".yori");
        std::fs::create_dir_all(&yori).unwrap();
        let _socket = std::os::unix::net::UnixListener::bind(yori.join("daemon.sock")).unwrap();
        for keeping in [Keeping::Detached, Keeping::Unit, Keeping::Agent] {
            let (code, stderr) = run_start_script(&home, keeping, "", 0);
            assert_eq!(code, Some(0), "{keeping:?}: {stderr}");
        }
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Run the update script with `sh` in the scratch home `home`, with
    /// stand-ins for `yori`, `systemctl` and `launchctl` that write down
    /// their calls: what they were.
    fn run_restart_script(home: &std::path::Path) -> String {
        let bin = home.join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        for name in ["yori", "systemctl", "launchctl"] {
            let path = bin.join(name);
            std::fs::write(&path, format!("#!/bin/sh\necho \"{name} $*\" >> \"$HOME/calls\"\n")).unwrap();
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _ = std::fs::remove_file(home.join("calls"));
        let out = yori_daemon::platform::command::new("sh")
            .arg("-c")
            .arg(restart_script())
            .env_clear()
            .env("HOME", home)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(home.join("calls")).unwrap_or_default()
    }

    fn scratch_home(what: &str) -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!("yori-connect-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        home
    }

    /// The names in `dir`: no temp file of the script's is left.
    fn names(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect()
    }

    /// An update: a unit from before `--service` is written again as this
    /// build writes it (and the manager reloaded); one edited since has
    /// only its `ExecStart` line changed; anyone else's is left alone; and
    /// `yori restart` runs.
    #[test]
    fn an_update_gives_an_old_unit_service() {
        let home = scratch_home("unit");
        let units = home.join(".config/systemd/user");
        std::fs::create_dir_all(&units).unwrap();
        let unit = units.join(UNIT);
        std::fs::write(&unit, unit::before_service()).unwrap();
        assert_eq!(run_restart_script(&home), "systemctl --user daemon-reload\nyori restart\n");
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), unit::file());
        // As this build writes it already: nothing to reload.
        assert_eq!(run_restart_script(&home), "yori restart\n");
        // An earlier build's wording after the mark, from before
        // `--service` or after: written again as this build writes it.
        for then in [unit::before_service(), unit::file()] {
            std::fs::write(&unit, then.replacen(": this user's", " (an earlier note): this user's", 1)).unwrap();
            assert_eq!(run_restart_script(&home), "systemctl --user daemon-reload\nyori restart\n");
            assert_eq!(std::fs::read_to_string(&unit).unwrap(), unit::file());
        }
        // A first line without the mark isn't this bootstrap's.
        let unmarked = unit::file().replacen(unit::MARK, "# Copied by hand", 1);
        std::fs::write(&unit, &unmarked).unwrap();
        assert_eq!(run_restart_script(&home), "yori restart\n");
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), unmarked);
        // Edited since (a line of the owner's): only its ExecStart changes.
        let edited = unit::before_service().replace("[Service]\n", "[Service]\nNice=5\n");
        std::fs::write(&unit, &edited).unwrap();
        assert_eq!(run_restart_script(&home), "systemctl --user daemon-reload\nyori restart\n");
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), unit::file().replace("[Service]\n", "[Service]\nNice=5\n"));
        // Somebody else's unit by that name is theirs.
        let theirs = "[Service]\nExecStart=/opt/yori daemon\n";
        std::fs::write(&unit, theirs).unwrap();
        assert_eq!(run_restart_script(&home), "yori restart\n");
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), theirs);
        assert_eq!(names(&units), [UNIT], "no temp file is left");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// The same for a launch agent, with `$HOME` filled in as the
    /// bootstrap's own heredoc does; launchd isn't asked to reload it
    /// (it would stop the daemon it runs), so it reads it at the next login.
    #[test]
    fn an_update_gives_an_old_launch_agent_service() {
        let home = scratch_home("agent");
        let agents = home.join("Library/LaunchAgents");
        std::fs::create_dir_all(&agents).unwrap();
        let plist = agents.join(format!("{AGENT}.plist"));
        let filled = |text: String| text.replace("$HOME", &home.display().to_string());
        std::fs::write(&plist, filled(agent::before_service())).unwrap();
        assert_eq!(run_restart_script(&home), "yori restart\n");
        assert_eq!(std::fs::read_to_string(&plist).unwrap(), filled(agent::file()));
        assert!(std::fs::read_to_string(&plist).unwrap().contains("<string>daemon</string><string>--service</string>"));
        // As this build writes it already: unchanged.
        assert_eq!(run_restart_script(&home), "yori restart\n");
        assert_eq!(std::fs::read_to_string(&plist).unwrap(), filled(agent::file()));
        // Edited since: only its ProgramArguments change.
        let edited = filled(agent::before_service())
            .replace("<key>RunAtLoad</key>", "<key>Nice</key><integer>5</integer>\n<key>RunAtLoad</key>");
        std::fs::write(&plist, &edited).unwrap();
        run_restart_script(&home);
        let want = filled(agent::file())
            .replace("<key>RunAtLoad</key>", "<key>Nice</key><integer>5</integer>\n<key>RunAtLoad</key>");
        assert_eq!(std::fs::read_to_string(&plist).unwrap(), want);
        // Somebody else's agent by that name is theirs.
        let theirs = "<plist><dict><key>Label</key><string>yori-daemon</string></dict></plist>\n";
        std::fs::write(&plist, theirs).unwrap();
        run_restart_script(&home);
        assert_eq!(std::fs::read_to_string(&plist).unwrap(), theirs);
        assert_eq!(names(&agents), [format!("{AGENT}.plist")], "no temp file is left");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
