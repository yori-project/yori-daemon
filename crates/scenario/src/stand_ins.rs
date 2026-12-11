//! The stand-ins for catalog programs that every process machine has in
//! its home's `.bin/`, first on its `PATH`: nothing
//! runs a real agent, editor or tool.

use anyhow::{Context as _, Result};
use std::path::{Path, PathBuf};

/// The folder in a machine's home that holds the stand-ins for catalog
/// programs, first on its `PATH`.
pub(crate) const STAND_INS: &str = ".bin";

/// The stand-in for a catalog agent: it says it's ready
/// and echoes what it's told, until Ctrl-C or the end of its input. The
/// test catalog (`app::TEST_CATALOG`) names it; nothing runs a real agent,
/// and nothing in it looks like another product's screens (D12). Started
/// with a conversation (`--session-id <id>` or `--resume
/// <id>`), it says so (`fake agent conversation: --resume <id>`).
///
/// Started as `yori-fake-agent status` (`Program::ReportingAgent`), it
/// speaks the status protocol as agents do: it asks the terminal
/// whether it takes reports (`ESC ] 7501 ; ? ST`) and says whether it was
/// answered (`fake agent status: answered`); answered, it reports itself idle,
/// and every line it hears that isn't one of its words below starts a **turn**:
/// it reports `working`, prints `fake agent heard: <line>`, and after its delay
/// (0.2 s) reports `done` (`idle`, after `idle-ends`). Its words:
///
/// - `report <body>`: sends `ESC ] 7501 ; <body> ST` as it is (`report
///   state=working`), saying so (`fake agent reported: <body>`);
/// - `slow <secs>`: its turns take that long;
/// - `ask permission|question|auth`: reports `blocked` with that kind and
///   waits for a line `y` (`fake agent asked: <kind>`), then works and
///   ends its turn;
/// - `fail`: reports `error`;
/// - `title <text>`, `msg <text>`: from then on its reports carry that
///   text, base64'd as the protocol has it; it reports its state again
///   with them at once (`fake agent titled: <text>`, `fake agent says:
///   <text>`);
/// - `idle-ends`: its turns end `idle`;
/// - `exit <n>`: it ends with that code (`fake agent exits <n>`);
/// - `helper <args>`: runs `yori run <args>` from inside its terminal, so
///   it starts a helper of it, and says how that ended
///   (`fake agent ran: <exit code>`);
/// - `wait <args>`: runs `yori wait --json <args>` and says how that
///   ended, with its object (`fake agent waited: <exit code> <json>`).
///
/// Every report carries `app=yori-fake-agent`. `bell` rings the bell, in
/// either way of starting it; without `status`, every other line is only
/// echoed (it never reports). Its `yori` is the machine's own
/// ([`install_stand_ins`]), on its `PATH`.
pub const FAKE_AGENT: &str = "yori-fake-agent";

const FAKE_AGENT_SCRIPT: &str = r#"# The scenarios' stand-in for a catalog agent, its status reported as agents do.
trap 'echo "fake agent ended"; exit 130' INT
echo "fake agent ready in $(pwd)"
case "$1" in --session-id|--resume) echo "fake agent conversation: $1 $2" ;; esac
report() { printf '\033]7501;%s\033\\' "$1"; }
answered=no state=idle ends=done delay=0.2 title= msg=
b64() { printf '%s' "$1" | base64 | tr -d '\n'; }
say() {
  state=$1
  [ "$answered" = yes ] || return 0
  body="state=$1"
  [ -n "$2" ] && body="$body:kind=$2"
  body="$body:app=yori-fake-agent"
  [ -n "$title" ] && body="$body:title=$(b64 "$title")"
  [ -n "$msg" ] && body="$body:msg=$(b64 "$msg")"
  report "$body"
}
if [ "$1" = status ]; then
  old=$(stty -g); stty -echo -icanon min 0 time 30
  printf '\033]7501;?\033\\'
  answer=$(dd bs=4096 count=1 2>/dev/null)
  stty "$old"
  case "$answer" in
    *'7501;?'*) echo "fake agent status: answered"; answered=yes; say idle ;;
    *) echo "fake agent status: unanswered" ;;
  esac
fi
while read -r line; do
  case "$line" in
    'report '*) [ "$1" = status ] && report "${line#report }"; echo "fake agent reported: ${line#report }" ;;
    bell) printf '\a'; echo "fake agent rang" ;;
    *) if [ "$1" != status ]; then echo "fake agent heard: $line"; continue; fi
       case "$line" in
         'slow '*) delay=${line#slow }; echo "fake agent turns take ${delay}s" ;;
         'ask '*) kind=${line#ask }; say blocked "$kind"; echo "fake agent asked: $kind"
                  while read -r answer; do [ "$answer" = y ] && break; done
                  say working; sleep "$delay"; say "$ends"; echo "fake agent was answered" ;;
         fail) say error; echo "fake agent failed" ;;
         'title '*) title=${line#title }; say "$state"; echo "fake agent titled: $title" ;;
         'msg '*) msg=${line#msg }; say "$state"; echo "fake agent says: $msg" ;;
         idle-ends) ends=idle; echo "fake agent's turns end idle" ;;
         'exit '*) echo "fake agent exits ${line#exit }"; exit "${line#exit }" ;;
         'helper '*) yori run ${line#helper }; echo "fake agent ran: $?" ;;
         'wait '*) out=$(yori wait --json ${line#wait }); code=$?; echo "fake agent waited: $code $out" ;;
         *) say working; echo "fake agent heard: $line"; sleep "$delay"; say "$ends"; echo "fake agent done: $line" ;;
       esac ;;
  esac
done
"#;

/// The stand-in for the catalog's editor: it notes the
/// folder it was asked to open, one line each time, in `<home>/editor.opened`
/// ([`EDITOR_OPENED`]), and ends. Nothing starts a real editor.
pub const FAKE_EDITOR: &str = "yori-fake-editor";

/// Where the stand-in editor notes what it opened, in the machine's home.
pub const EDITOR_OPENED: &str = "editor.opened";

const FAKE_EDITOR_SCRIPT: &str = "\
# The scenarios' stand-in for the catalog's editor: each\n\
# argument bracketed, so one split or merged shows.\n\
for a; do printf '[%s]' \"$a\"; done >> \"$(dirname \"$0\")/../editor.opened\"\n\
echo >> \"$(dirname \"$0\")/../editor.opened\"\n";

/// The stand-in for a catalog tool run in a terminal:
/// `node <secs>` runs that long, or until Ctrl-C, and ends. Named as
/// Node.js is, so it shows Node's packaged mark wherever a running program
/// does; nothing runs a real Node.js.
const FAKE_NODE: &str = "node";

/// `sleep` runs as its child, never `exec`'d: the stand-in stays the
/// program its terminal runs, by its own name.
const FAKE_NODE_SCRIPT: &str = "\
# The scenarios' stand-in for Node.js.\n\
sleep \"$1\"\n";

/// The stand-in for a server a person runs in a terminal: it listens on a
/// free TCP port of `127.0.0.1`, says so with its pid (`fake server <pid>
/// listening on 127.0.0.1:<port>`), and takes connections until it is
/// ended. Perl, which every system the scenarios run on has, so nothing
/// runs a real server.
pub const FAKE_SERVER: &str = "yori-fake-server";

/// `exec`'d, so the server is the process the shell started, by its pid.
const FAKE_SERVER_SCRIPT: &str = r#"# The scenarios' stand-in for a server.
exec perl -MIO::Socket::INET -e '
my $s = IO::Socket::INET->new(LocalAddr => "127.0.0.1", LocalPort => 0, Listen => 5) or die "fake server: $!
";
$| = 1;
print "fake server $$ listening on 127.0.0.1:", $s->sockport, "
";
while (my $c = $s->accept) { close $c }
'
"#;

/// The folder in [`STAND_INS`] that holds each stand-in's shell on macOS,
/// a link to `/bin/sh` named after the stand-in ([`shell_for`]).
const SHELLS: &str = ".sh";

/// Put the stand-ins in `<home>/.bin/` (executable, the user's only), with
/// `yori` beside them (a link to the run's build, `yori`), so a program in
/// a terminal reaches its machine's daemon as `yori`.
pub(crate) fn install_stand_ins(home: &Path, yori: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = home.join(STAND_INS);
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    std::os::unix::fs::symlink(yori, dir.join("yori"))
        .with_context(|| format!("linking yori into {}", dir.display()))?;
    for (name, script) in [
        (FAKE_AGENT, FAKE_AGENT_SCRIPT),
        (FAKE_EDITOR, FAKE_EDITOR_SCRIPT),
        (FAKE_NODE, FAKE_NODE_SCRIPT),
        (FAKE_SERVER, FAKE_SERVER_SCRIPT),
    ] {
        let shell = shell_for(&dir, name)?;
        let path = dir.join(name);
        let script = format!("#!{}\n{script}", shell.display());
        std::fs::write(&path, script).with_context(|| format!("writing {}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("making {} executable", path.display()))?;
    }
    Ok(())
}

/// The shell stand-in `name`'s script runs in, so that it is named as a
/// catalog program is on every system. Linux names a script by its own
/// file: there it is `/bin/sh` itself. macOS names it by the interpreter
/// it runs in (`argv[0]`), which would be
/// `sh`: there it is a link to `/bin/sh` named after the stand-in, in
/// `dir`'s [`SHELLS`]. No system program is run by another name where it
/// needn't be: one built as a multicall binary refuses to run so.
fn shell_for(dir: &Path, name: &str) -> Result<PathBuf> {
    let system = PathBuf::from("/bin/sh");
    if !cfg!(target_os = "macos") {
        return Ok(system);
    }
    let shells = dir.join(SHELLS);
    std::fs::create_dir_all(&shells).with_context(|| format!("making {}", shells.display()))?;
    let shell = shells.join(name);
    std::os::unix::fs::symlink(&system, &shell)
        .with_context(|| format!("linking {} to {}", shell.display(), system.display()))?;
    Ok(shell)
}
