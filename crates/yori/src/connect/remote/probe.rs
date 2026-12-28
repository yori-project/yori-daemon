//! What the server is like before anything is changed: the probe script
//! `yori connect` runs there first, and how its answer is read.

use super::FOLDERS;
use anyhow::{Result, bail};

/// What the server is like, before anything is changed: [`PROBE`]'s answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// `uname -s` and `uname -m`.
    pub os: String,
    pub arch: String,
    pub home: String,
    pub user: String,
    /// The SHA-256 of a `~/.local/bin/yori` there, if there is one.
    pub yori: Option<String>,
    /// Its daemon runs: `yori holders`'s first line (`daemon 0.1.0 (build …) (pid 7)`).
    pub daemon: Option<String>,
    /// What its `yori --version` says when its daemon isn't running
    /// (`0.1.0`: no build, which only a daemon reads).
    pub version: Option<String>,
    /// The daemon's key, as `yori key --json` says, when it runs.
    pub key: Option<String>,
    /// Its terminals still running, by address (`pair/1`), when it runs.
    pub running: Vec<String>,
    /// Folders that don't exist there yet, of those the bootstrap may make.
    pub missing: Vec<String>,
    /// `~/.yori` is there already, and what is in it (its top level).
    pub yori_home: bool,
    pub yori_entries: Vec<String>,
    /// A systemd user manager answers, and whether lingering is on.
    pub systemd: bool,
    pub linger: Option<bool>,
    /// The bootstrap's user unit, or launch agent, is installed.
    pub unit: bool,
    /// Folders an earlier bootstrap made (`~/.yori/connect-made`).
    pub made: Vec<String>,
    /// A SHA-256 tool there (`sha256sum`, or `shasum`).
    pub can_hash: bool,
    /// What it fetches a release with (`curl`, else `wget`), if either is
    /// there.
    pub fetcher: Option<String>,
    /// `~/.local/bin/yori` is there but is a symbolic link, or not a file.
    pub odd_binary: Option<String>,
    /// A Yori daemon runs for this home that isn't `~/.local/bin/yori`'s to
    /// ask (its command line): Yori installed some other way.
    pub elsewhere: Option<String>,
    /// What the server will call itself: its daemon's name if it runs,
    /// else `config.toml`'s `name`, else its host name.
    pub name: Option<String>,
}

/// Look, changing nothing: never starts a daemon (`yori holders` doesn't),
/// and asks one for its terminals and key only if it already runs.
pub const PROBE: &str = r#"set -u
echo "os=$(uname -s)"
echo "arch=$(uname -m)"
echo "home=$HOME"
echo "user=$(id -un)"
hash() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1"; else shasum -a 256 "$1"; fi 2>/dev/null | cut -d " " -f 1; }
if command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1; then echo "can_hash=1"; fi
if command -v curl >/dev/null 2>&1; then echo "fetcher=curl"; elif command -v wget >/dev/null 2>&1; then echo "fetcher=wget"; fi
args_of() { if [ -r "/proc/$1/cmdline" ]; then tr '\0' ' ' < "/proc/$1/cmdline"; else ps -o args= -p "$1" 2>/dev/null; fi; }
y="$HOME/.local/bin/yori"
y_ours=0
if [ -L "$y" ] && [ "$(readlink "$y" 2>/dev/null)" = "$HOME/.yori/bin/yori" ]; then y_ours=1; fi
if [ -L "$y" ] && [ "$y_ours" = 0 ]; then echo "odd_binary=a symbolic link"; elif [ ! -L "$y" ] && [ -e "$y" ] && [ ! -f "$y" ]; then echo "odd_binary=not a file"; fi
if [ -f "$y" ] && [ ! -L "$y" ]; then echo "yori=$(hash "$y")"; fi
for d in .local .local/bin .config .config/systemd .config/systemd/user; do [ -d "$HOME/$d" ] || echo "missing=$d"; done
if [ -d "$HOME/.yori" ]; then
  echo "yori_home=1"
  for e in "$HOME"/.yori/* "$HOME"/.yori/.[!.]*; do [ -e "$e" ] && echo "yori_entry=${e##*/}"; done
fi
if [ -f "$HOME/.yori/connect-made" ]; then sed "s/^/made=/" "$HOME/.yori/connect-made"; fi
if [ -f "$HOME/.config/systemd/user/yori-daemon.service" ] || [ -f "$HOME/Library/LaunchAgents/yori-daemon.plist" ]; then echo "unit=1"; fi
if [ "$(uname -s)" = Linux ] && systemctl --user show-environment >/dev/null 2>&1; then
  echo "systemd=1"
  echo "linger=$(loginctl show-user "$(id -un)" --property=Linger --value 2>/dev/null)"
fi
answered=""
if [ -x "$y" ] && [ ! -L "$y" ]; then
  d=$("$y" holders 2>/dev/null | head -n 1)
  case "$d" in
    daemon\ *)
      answered=1
      echo "daemon=$d"
      "$y" key --json 2>/dev/null | sed "s/^/key=/"
      "$y" ls 2>/dev/null | sed "s/^/ls=/"
      ;;
  esac
fi
if [ -z "$answered" ] && [ -x "$y" ] && [ ! -L "$y" ]; then
  echo "version=$("$y" --version 2>/dev/null | head -n 1)"
fi
if [ -z "$answered" ] && [ -f "$HOME/.yori/daemon.lock" ]; then
  p=$(tr -dc 0-9 < "$HOME/.yori/daemon.lock")
  if [ -n "$p" ] && kill -0 "$p" 2>/dev/null; then
    a=$(args_of "$p")
    case "$a" in *yori*" daemon"*) echo "elsewhere=$a" ;; esac
  fi
fi
if [ -f "$HOME/.yori/config.toml" ]; then
  sed -n 's/^name *= *"\([^"]*\)".*/config_name=\1/p' "$HOME/.yori/config.toml" | head -n 1
fi
echo "hostname=$(uname -n)"
"#;

impl Facts {
    /// Read [`PROBE`]'s `key=value` lines.
    pub fn read(said: &str) -> Result<Facts> {
        let mut f = Facts::default();
        for (key, value) in said.lines().filter_map(|line| line.split_once('=')) {
            if let Some((_, read)) = READERS.iter().find(|(k, _)| *k == key) {
                read(&mut f, value);
            }
        }
        if f.os.is_empty() || f.home.is_empty() || f.user.is_empty() {
            bail!("the server didn't say what it is (its uname, home and user)");
        }
        Ok(f)
    }

    /// Its daemon's build, from `yori holders` (`0.1.0 (build …)`).
    pub fn daemon_build(&self) -> Option<&str> {
        let d = self.daemon.as_deref()?.strip_prefix("daemon ")?;
        Some(d.rsplit_once(" (pid").map_or(d, |(b, _)| b))
    }
}

/// How one of [`PROBE`]'s values is read into [`Facts`].
type Reader = fn(&mut Facts, &str);

/// How each of [`PROBE`]'s keys is read into [`Facts`], line by line in
/// the order it says them; a key not here is passed over.
const READERS: &[(&str, Reader)] = &[
    ("os", |f, v| f.os = v.into()),
    ("arch", |f, v| f.arch = v.into()),
    ("home", |f, v| f.home = v.into()),
    ("user", |f, v| f.user = v.into()),
    ("yori", |f, v| {
        if !v.is_empty() {
            f.yori = Some(v.into());
        }
    }),
    ("daemon", |f, v| f.daemon = Some(v.into())),
    ("version", read_version),
    ("key", read_key),
    ("odd_binary", |f, v| f.odd_binary = Some(v.into())),
    ("elsewhere", |f, v| f.elsewhere = Some(v.trim().into())),
    ("config_name", name_unless_said),
    ("hostname", name_unless_said),
    ("ls", |f, v| f.running.extend(running_terminal(v))),
    ("missing", |f, v| f.missing.push(v.into())),
    ("yori_home", |f, _| f.yori_home = true),
    ("yori_entry", |f, v| f.yori_entries.push(v.into())),
    ("made", |f, v| {
        if FOLDERS.contains(&v) {
            f.made.push(v.into());
        }
    }),
    ("unit", |f, _| f.unit = true),
    ("systemd", |f, _| f.systemd = true),
    ("linger", |f, v| f.linger = Some(v.trim() == "yes")),
    ("can_hash", |f, _| f.can_hash = true),
    ("fetcher", |f, v| {
        if matches!(v, "curl" | "wget") {
            f.fetcher = Some(v.into());
        }
    }),
];

/// `yori --version`'s line, without its `yori `: nothing when it said none.
fn read_version(f: &mut Facts, value: &str) {
    let v = value.trim().strip_prefix("yori ").unwrap_or(value.trim());
    if !v.is_empty() {
        f.version = Some(v.to_string());
    }
}

/// `yori key --json`: the daemon's key, and the name it goes by.
fn read_key(f: &mut Facts, value: &str) {
    let json: serde_json::Value = serde_json::from_str(value).unwrap_or_default();
    f.key = json["key"].as_str().map(str::to_string);
    if let Some(name) = json["name"].as_str() {
        f.name = Some(name.into());
    }
}

/// A name the server goes by, unless it said one already.
fn name_unless_said(f: &mut Facts, value: &str) {
    if f.name.is_none() && !value.is_empty() {
        f.name = Some(value.into());
    }
}

/// A terminal still running, from one line of `yori ls` (its address), or
/// `None` for a session's line or an ended terminal.
fn running_terminal(line: &str) -> Option<String> {
    let rest = line.strip_prefix("  ")?;
    let mut fields = rest.split('\t');
    let address = fields.next()?.trim();
    let who = rest.split('\t').nth(3).unwrap_or_default();
    let ended = [", exited", ", lost"].iter().any(|w| who.contains(w));
    (!address.is_empty() && !ended).then(|| address.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_is_read_from_the_probe() {
        let said = "os=Linux\narch=x86_64\nhome=/home/alice\nuser=alice\ncan_hash=1\nyori=abc\nmissing=.config\n\
                    yori_home=1\nmade=.local\nmade=/etc\nsystemd=1\nlinger=no\n\
                    daemon=daemon 0.1.0 (build a02e6e94c91d) (pid 7)\n\
                    key={\"fingerprint\":\"6c9f\",\"key\":\"sbzel5\",\"name\":\"studio\"}\n\
                    ls=alice\t2 terminals\talice (owner)\t#9e3779b97f4a7c15\n\
                    ls=  alice/1\tsh\t80x24\tnobody attached\t#1\n\
                    ls=  alice/2\tsh\t80x24\tnobody attached, exited with code 0\t#2\n";
        let f = Facts::read(said).unwrap();
        assert_eq!(
            (f.os.as_str(), f.arch.as_str(), f.home.as_str(), f.user.as_str()),
            ("Linux", "x86_64", "/home/alice", "alice")
        );
        assert_eq!(f.yori.as_deref(), Some("abc"));
        assert_eq!(f.missing, [".config"]);
        assert_eq!(f.made, [".local"], "only folders the bootstrap makes are ever named");
        assert!(f.yori_home && f.systemd && f.can_hash && !f.unit);
        assert_eq!(f.linger, Some(false));
        assert_eq!(f.daemon_build(), Some("0.1.0 (build a02e6e94c91d)"));
        assert_eq!(f.key.as_deref(), Some("sbzel5"));
        assert_eq!(f.running, ["alice/1"]);
        assert!(Facts::read("arch=x86_64\n").is_err());
    }

    #[test]
    fn each_key_is_read_by_its_own_rule() {
        let base = "os=Darwin\narch=arm64\nhome=/Users/alice\nuser=alice\n";
        let f = Facts::read(&format!(
            "{base}yori=\nversion=yori 0.4.1\nfetcher=wget\nfetcher=ftp\nodd_binary=a symbolic link\n\
             elsewhere=/opt/yori daemon \nyori_entry=key\nyori_entry=logs\nunit=1\nconfig_name=\n\
             config_name=lab\nhostname=lab.local\nlinger=yes\nno equals sign\nunknown=1\n"
        ))
        .unwrap();
        assert_eq!(f.yori, None, "an empty hash is no yori");
        assert_eq!(f.version.as_deref(), Some("0.4.1"));
        assert_eq!(f.fetcher.as_deref(), Some("wget"), "only curl or wget fetch");
        assert_eq!(f.odd_binary.as_deref(), Some("a symbolic link"));
        assert_eq!(f.elsewhere.as_deref(), Some("/opt/yori daemon"));
        assert_eq!(f.yori_entries, ["key", "logs"]);
        assert!(f.unit);
        assert_eq!(f.linger, Some(true));
        assert_eq!(f.name.as_deref(), Some("lab"), "the first name said is kept, an empty one passed over");
        let f =
            Facts::read(&format!("{base}version=\nhostname=lab.local\nkey={{\"key\":\"k\",\"name\":\"studio\"}}\n"))
                .unwrap();
        assert_eq!(f.version, None);
        assert_eq!(f.name.as_deref(), Some("studio"), "the daemon's own name goes before any other");
    }
}
