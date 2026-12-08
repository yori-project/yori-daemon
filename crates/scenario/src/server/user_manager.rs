//! A stand-in systemd user manager on a server, for the stories that check how
//! `yori connect` installs its daemon as a user unit.

use super::Server;
use anyhow::{Result, bail};

impl Server {
    /// Give it a stand-in for a systemd user manager (the container has
    /// none): `systemctl --user` answers as
    /// one would (`enable --now` runs the unit's `ExecStart`, `%h` its
    /// home, in a session of its own, and keeps its pid as the unit's main
    /// process in `/run/yori-fake/mainpid`, its output in
    /// `/run/yori-fake/daemon.log`), and `loginctl` keeps alice's
    /// lingering, off at first. Both write down every call
    /// ([`Server::user_manager_calls`]).
    pub async fn fakes_a_user_manager(&self) -> Result<()> {
        let what = "has a stand-in for a systemd user manager (systemctl --user, loginctl), lingering off".to_string();
        let result = async {
            let systemctl = r#"#!/bin/sh
# A stand-in for a systemd user manager (the harness's).
echo "systemctl $*" >> /run/yori-fake/calls
[ "$1" = --user ] || exit 1
shift
case "$1" in
  show-environment) echo "HOME=$HOME" ;;
  daemon-reload|disable) ;;
  enable)
    if [ "$2" = --now ]; then
      c=$(sed -n 's/^ExecStart=//p' "$HOME/.config/systemd/user/$3" | sed "s|%h|$HOME|g")
      setsid $c </dev/null >>/run/yori-fake/daemon.log 2>&1 &
      echo $! > /run/yori-fake/mainpid
    fi ;;
  *) exit 1 ;;
esac
"#;
            let loginctl = "#!/bin/sh\n# A stand-in for logind's lingering (the harness's).\n\
                echo \"loginctl $*\" >> /run/yori-fake/calls\n\
                case \"$1\" in\n  show-user) cat /run/yori-fake/linger ;;\n  \
                enable-linger) echo yes > /run/yori-fake/linger ;;\n  *) exit 1 ;;\nesac\n";
            let script = format!(
                "set -e\nmkdir -p /run/yori-fake\necho no > /run/yori-fake/linger\n: > /run/yori-fake/calls\n\
                 : > /run/yori-fake/mainpid\n: > /run/yori-fake/daemon.log\n\
                 chmod 666 /run/yori-fake/linger /run/yori-fake/calls /run/yori-fake/mainpid /run/yori-fake/daemon.log\n\
                 cat > /usr/local/bin/systemctl <<'EOF'\n{systemctl}EOF\n\
                 cat > /usr/local/bin/loginctl <<'EOF'\n{loginctl}EOF\n\
                 chmod 755 /usr/local/bin/systemctl /usr/local/bin/loginctl\n"
            );
            self.sh_as_root(&script).await.map(drop)
        }
        .await;
        self.record_now(what, result)
    }

    /// Every call its stand-in user manager had, one a line.
    pub async fn user_manager_calls(&self) -> Result<String> {
        self.sh_as_root("cat /run/yori-fake/calls").await
    }

    /// Its daemon (the pid its `yori holders` names) is the process its
    /// stand-in user manager started for the unit ([`Server::fakes_a_user_manager`]):
    /// the unit's main process, `yori daemon --service`, after an update
    /// too.
    pub async fn runs_its_daemon_as_the_units_main_process(&self) -> Result<()> {
        let what = "runs its daemon as its user unit's main process (the pid its user manager started)".to_string();
        let result = async {
            let main = self.sh_as_root("cat /run/yori-fake/mainpid").await?.trim().to_string();
            let holders = self.sh(".local/bin/yori holders").await?;
            let first = holders.lines().next().unwrap_or_default();
            let pid = first.rsplit_once("(pid ").and_then(|(_, p)| p.strip_suffix(')')).unwrap_or_default();
            if main.is_empty() || !main.chars().all(|c| c.is_ascii_digit()) {
                bail!("the user manager on {} started no unit (its main pid: {main:?})", self.0.name);
            }
            if pid != main {
                let log = self.sh_as_root("tail -n 20 /run/yori-fake/daemon.log").await.unwrap_or_default();
                bail!(
                    "{}'s daemon is pid {pid:?}, not the unit's main process {main}: `yori holders` says \
                     {first:?}; the unit's log:\n{log}",
                    self.0.name
                );
            }
            let args = self.sh_as_root(&format!("tr '\\0' ' ' < /proc/{main}/cmdline")).await?;
            if !args.contains(" daemon --service") {
                bail!("the unit's main process on {} runs {args:?}, not `yori daemon --service`", self.0.name);
            }
            Ok(())
        }
        .await;
        self.record_now(what, result)
    }
}
