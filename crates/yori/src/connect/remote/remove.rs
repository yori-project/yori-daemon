//! Taking Yori away from the server: its terminals, daemon, unit or agent,
//! binary and the folders the bootstrap made, and its home when asked.

/// Take Yori away. `$1` is `home` to remove `~/.yori` too, or `keep` to
/// keep it: after the folders, `--keep` and the names of what was in it
/// before this run (the rest goes), or `--keep-all`. `$2`
/// is `stop` to end every terminal there (each session's, by id), stop the
/// daemon and wait for it and its holders to exit, and remove the unit or
/// agent (or `leave`: none of that, for a take-back after nothing was
/// started). Then the binary, any copy left part way, and each folder named
/// after those two (from the home) that is empty by then.
///
/// A process is only ever signalled once this home's own daemon named it
/// (`yori holders`, over its socket), or, for a holder, once its command
/// line says it is a holder of this home; never by a pid from a file alone,
/// which may be anyone's by now. SIGKILL only after the same check again.
pub const REMOVE: &str = r#"set -u
y="$HOME/.local/bin/yori"
h="$HOME/.yori"
what="$1"
stop="$2"
shift 2
folders=""
kept=""
keeping=""
for a in "$@"; do
  case "$keeping$a" in
    --keep) keeping=list ;;
    --keep-all) keeping=all ;;
    list*) kept="$kept $a" ;;
    all*) ;;
    *) folders="$folders $a" ;;
  esac
done
args_of() { if [ -r "/proc/$1/cmdline" ]; then tr '\0' ' ' < "/proc/$1/cmdline"; else ps -o args= -p "$1" 2>/dev/null; fi; }
ours() {
  case "$2" in
    daemon) case "$(args_of "$1")" in *yori*" daemon"*) return 0 ;; esac ;;
    holder) case "$(args_of "$1")" in *yori*" holder --home $h "*) return 0 ;; esac ;;
  esac
  return 1
}
exited() {
  # Gone, or a zombie its parent hasn't reaped yet: it runs nothing.
  kill -0 "$1" 2>/dev/null || return 0
  case "$(ps -o stat= -p "$1" 2>/dev/null || awk '{ print $3 }' "/proc/$1/stat" 2>/dev/null)" in Z*) return 0 ;; esac
  return 1
}
gone() {
  i=0
  while ! exited "$1"; do
    i=$((i + 1))
    if [ "$i" -gt 100 ]; then
      if ours "$1" "$2"; then kill -KILL "$1" 2>/dev/null; fi
      return
    fi
    sleep 0.1
  done
}
if [ "$stop" = stop ]; then
  daemon=""
  holders=""
  if [ -x "$y" ] && [ ! -L "$y" ]; then
    said=$("$y" holders 2>/dev/null || true)
    case "$said" in
      daemon\ *)
        daemon=$(printf '%s\n' "$said" | head -n 1 | sed -n 's/.*(pid \([0-9][0-9]*\))$/\1/p')
        holders=$(printf '%s\n' "$said" | awk -F '\t' '/^holder / { sub(/^pid /, "", $2); print $2 }')
        for s in $("$y" ls 2>/dev/null | awk -F '\t' '$0 !~ /^ / && NF > 1 { print $NF }'); do
          "$y" kill --all "$s" >/dev/null 2>&1 || true
        done
        ;;
    esac
  fi
  if [ -f "$HOME/.config/systemd/user/yori-daemon.service" ]; then
    systemctl --user disable --now yori-daemon.service >/dev/null 2>&1 || true
    rm -f "$HOME/.config/systemd/user/yori-daemon.service"
    systemctl --user daemon-reload >/dev/null 2>&1 || true
  fi
  if [ -f "$HOME/Library/LaunchAgents/yori-daemon.plist" ]; then
    launchctl bootout "gui/$(id -u)/yori-daemon" >/dev/null 2>&1 || launchctl unload "$HOME/Library/LaunchAgents/yori-daemon.plist" >/dev/null 2>&1 || true
    rm -f "$HOME/Library/LaunchAgents/yori-daemon.plist"
  fi
  if [ -n "$daemon" ] && kill -0 "$daemon" 2>/dev/null && ours "$daemon" daemon; then
    kill -INT "$daemon"
    gone "$daemon" daemon
  fi
  # Holders by their sockets too, unless a daemon this didn't stop still
  # runs for the home (Yori installed some other way): they are its.
  other=""
  if [ -z "$daemon" ] && [ -f "$h/daemon.lock" ]; then
    p=$(tr -dc 0-9 < "$h/daemon.lock")
    if [ -n "$p" ] && kill -0 "$p" 2>/dev/null && ours "$p" daemon; then other=1; fi
  fi
  if [ -z "$other" ]; then
    for s in "$h"/holders/*.sock; do
      [ -e "$s" ] || continue
      p="${s##*/}"; p="${p%.sock}"
      holders="$holders $p"
    done
  fi
  for p in $holders; do
    case "$p" in ''|*[!0-9]*) continue ;; esac
    if ours "$p" holder; then gone "$p" holder; fi
  done
fi
if [ "$what" = home ]; then rm -rf "$h"; fi
if [ "$what" = keep ] && [ "$keeping" = list ] && [ -d "$h" ]; then
  for e in "$h"/* "$h"/.[!.]*; do
    [ -e "$e" ] || continue
    n="${e##*/}"
    case " $kept " in *" $n "*) ;; *) rm -rf "$e" ;; esac
  done
fi
if [ -f "$y" ] && [ ! -L "$y" ]; then rm -f "$y"; fi
rm -f "$HOME"/.local/bin/.yori-connect-*.part
for d in $folders; do
  case "$d" in .local|.local/bin|.config|.config/systemd|.config/systemd/user) ;; *) continue ;; esac
  printf '%s\n' "$d"
done | sort -r | while read -r d; do rmdir "$HOME/$d" 2>/dev/null || true; done
"#;
