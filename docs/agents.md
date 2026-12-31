# Agents

Status: **Draft**

Coding agents are the main thing people run in Yori. The daemon knows
whether each agent is working, needs a person, or has finished, because the
agent says so. Yori never guesses status from screen text.

For kept panes, see [reopening a chat after reboot](kept-chats.md)
and the optional local `yori remember-chat` hook.

## Status reporting

Status: **Built** (`crates/vt/src/status.rs`, `crates/daemon/src/agent.rs`):
the daemon reads reports and answers the query, keeps the latest report per
`id` and counts turns, tells attached clients (protocol.md,
`AgentStatus`), and lists each terminal's own record, with who started
it and how long its state has held, to everyone who may see the terminal
(protocol.md, version 23); the app sounds from them. Each person's
**seen** turn, the state words and colours in the agents section, the pane bar and the
rail, the Agents view, and the sounds' "until seen" from the daemon's
seen are **built** (protocol.md, version 24),
and so are notifications (from the same listing: no
protocol change).

Agents report status with the open **Program Status Protocol** terminal
sequence (`OSC 7501`), which several agents and terminals already speak.
Yori's VT parser in the daemon reads it:

- `state`: `idle`, `working`, `done`, `blocked`, `error` (and `clear`).
- `kind` when blocked: `permission`, `question`, `auth`.
- Optional `progress` (0–100), `app` (stable agent name), `title` and `msg`
  (short text, base64), `id` (a path, for sub-records).
- Programs may query support (`ESC ] 7501 ; ? ST`); the daemon's screen
  for the terminal answers, with libghostty-vt's fixed reply (`?`, then
  the states and kinds it accepts), written to the program's input
  whether or not anyone is attached. It is the only query a daemon's
  screen answers; the app's panes never answer it. A query
  in output written before this daemon had the terminal (what its holder
  replays after a crash or a reconnect) isn't answered: the program
  stopped waiting long ago, and a late answer would reach it as if typed.

The daemon keeps each terminal's records, one per `id` (empty: the
program's own), each report replacing its record whole; `clear` removes a
record and every record beneath it (all, for an empty id); at most 256,
the one updated longest ago going first. It counts **turns**: a turn ends
each time the program's own state leaves `working`. A planned restart
keeps them (`restart.state`, state format 10; 11 from M7), and
what each person has seen of them (`terminals.state`, format 12). Of a
sub-task's record only the state, `kind` and `app` are kept. The
program's own record also keeps its `title` (at most 120 characters) and
`msg` (at most 300), as libghostty-vt decoded them from base64 (text
that doesn't decode comes empty), every control and format character
dropped, cut on a character and ended with `…` when longer, and its
`progress` (0–100); when its state began (a report of the same state
doesn't move it); and which program wrote it.

**Everyone who may see the terminal** is told its own record in the
machine's listing, with who started the terminal and how many seconds
its state has held by the machine's clock as it is sent (protocol.md,
`TerminalInfo::agent`, `started_by`): the machine's owners and the members
of its session, attached or not, and nobody else (D18). A change reaches the
listing at most ten times a second per terminal, the latest always going.
Its words changing changes only the listing; `AgentStatus` on an attached
channel stays as it is.

**Records go with the program that wrote them**. The
program ending clears its records, as before. So does the program that
last wrote the terminal's own record leaving for good, when it was
another program than the terminal's own (a tool run from the shell,
leading its own process group): as a report is read the daemon reads
what leads the terminal's foreground (`tpgid` of the terminal's
program, from `/proc/<pid>/stat` on Linux, `proc_pidinfo` on macOS) and
keeps that leader, with when it started, as the record's writer; once
that process no longer runs (looked at as the terminal's output comes,
the shell's prompt after it among it, and as its holder says the
foreground program changed) every record goes; a report read once it
has gone, with nothing else of the terminal's in the foreground, was its
last, and goes with it; and another program's report once it has gone
starts afresh. A report from the
terminal's own program (a shell's prompt hook, or an agent started as
the terminal's program) has no writer of its own, and stays while that
program runs, whatever of its programs come and go, and makes it the
writer of the record no more. Known limits: a program that reports and ends
before the daemon has read its first report counts as the shell's, and its
record stays; a shell's own report read in the same output as a gone
writer's last goes with it, until the shell reports again; and a terminal
whose program runs others without job control (no process group of their
own) has every report as its own program's.

A program that never reports, and isn't in the agent catalog, is a plain
terminal, not an agent: an **agent** is a catalog program running in a
terminal, or any program that reports its status (product.md; both halves).
The catalog says nothing of the status protocol (its `status` field is
gone): a record decides a terminal's state whenever it has one. The app
shows a reporter outside the catalog with our generic agent mark (our spark,
in a quiet grey) and the name it reports (`app`), and groups agents by their
reported state. One that reported while its program ran and ended so stays
listed, exited, as a catalog agent does; this the app remembers while it
runs.

## Who can answer an agent

An agent that is blocked on a permission ("run the migration?") is
answered by typing, so only the terminal's **driver** can answer. The
Agents view shows who drives each agent and offers "Ask to drive" when it
isn't you. Owners can take control to answer.

## Orchestration

Status: **Built**. Agents use the `yori`
command line from inside their terminal. The daemon finds the calling
terminal itself, from the connecting process's peer credentials and the
terminal token in its environment, never from what the command says,
and acts as that terminal's **starter** (sharing-and-security.md,
"A call from inside a terminal"). Every command's exit code and `--json`
object are command-line.md's ("The command line: orchestration").

- `yori run [--name N] [--cwd F] [--outlive] [--task TEXT] [--json] --
  cmd…`: start a **helper** of the terminal it runs in: a terminal
  in the same session, started by its starter, in no tab, its **parent**
  that terminal (listed: `TerminalInfo::parent`). Outside every terminal
  it is refused (exit 2: use `yori new`). With `--task`, the text is sent
  as `yori send` sends it once the program first reports a state other
  than `working` (it is ready), within `--ready-timeout` (60 s; exit 124
  if not, the helper running on). At most 32 running helpers per parent
  and 256 per session; never kept. A helper ends when its parent's
  program does (exits, is ended or is lost), as `yori kill` ends one, and
  its own helpers with it, unless started with `--outlive`; exited
  helpers stay listed and are removed with their parent. A planned
  restart or a crash keeps each one's parent (`sessions.state`).
- `yori send <terminal> <text|->` and `yori keys <terminal> <key>…`: type as
  the starter, never taking control (D26). Delivered while that person
  drives the terminal, or nobody does and they may drive; refused while
  another person drives ("kai drives api/2: nothing was sent", exit 1), for
  a Viewer, an exited or unreachable terminal, or while its input latch is
  closed. The daemon waits until no person has typed into it for 1 s, at
  most 30 s ("someone is typing in api/2"). Text (at most 1 MiB, `-` reads
  stdin) is pasted as the program asked (bracketed while it turned bracketed
  paste on), then Enter unless `--no-enter`; keys are named as `keys.toml`
  names them (`enter`, `esc`, `tab`, `backspace`, `up`, `pageup`, `f5`,
  `space`, `ctrl-c`, `alt-x`, `shift-tab`), read by the client crate and
  encoded by the daemon's screen in the terminal's modes now, `alt` as Alt
  on every machine (a Mac's too, whatever its Option key does). An unknown
  key sends nothing (exit 2).
- `yori read <terminal> [--history N]`: its screen as plain text,
  the last N lines of history first (at most 10,000), without attaching:
  nothing of presence changes. Anyone who may watch it may read it.
- `yori wait <terminal>… | --helpers [--timeout S]`: the daemon
  notes, per terminal, its turns when something was last sent to it
  (`asked_at`, and whether its state has moved since); `wait` returns
  once the program isn't working and a turn has ended since then, or its
  state has moved into `done` or `idle` since (exit 0), or as soon as it needs you (3) or failed (4) since then, its
  program ends (5), or the timeout passes (124; 600 s by default, at most
  86,400). A program that doesn't report is waited on until it ends
  (said on stderr). Several terminals, or `--helpers` (every running
  helper of the calling terminal), wait until each is done, or return as
  soon as one needs you or failed. The waiting is the client crate's, on
  the listing's events: no polling, no request of its own.
- `yori agents [--all | --on M] [--mine]` lists every agent, most
  urgent first, from the client crate's model (`yori_client::agents`),
  which an Agents view lists from too; `yori ls` says each terminal's
  agent state and its parent.

**Other machines**: from inside a terminal the commands act on its
machine only; `--on` there is refused ("an agent orchestrates its own
machine", exit 2). From outside every terminal, `send`, `keys`, `read`,
`wait` and `agents` take `--on`, as every command does.

No reports are typed into a parent agent: the daemon never types into a
terminal, and an agent learns about its helpers from `yori wait`'s
output. The session history records each helper started
(by which terminal, for which person) and each `send` and `keys`, never
what: one entry per caller, terminal and minute, counted ("api/1
(alice) typed into api/2 (12 times)"), and typing entries kept apart,
the newest 500 a session, so they never push out joins, roles and
invites (sessions.md, The session history).

## Multi-user rules

- Helpers inherit the session's members and roles; there is no separate ACL.
- `yori send` from an agent counts as input from the agent's own terminal,
  which acts with the authority of whoever started it. An agent can't send
  to a terminal its starter couldn't drive, and its keys never take
  control: refused while another person drives. Built.
- The session history records which terminal (and which person's
  agent) typed into which, how many times a minute, never what. Built.

## Agent tools

Run `yori open` and `yori diff` on the machine holding the files. For a paired server
this means inside a terminal on that server. Each listening Owner app
receives the request over its own connection and decides where to display
it. The optional terminal id lets the app place a split beside the agent.
A reported delivery counts an app connection that accepted the request
into its queue. Nothing confirms that a viewer appeared.

### Window layouts

Run `yori layout` on the machine whose window you want to change. The
commands talk directly to the local app over `app.sock` in the app's state
folder (`YORI_APP_HOME`). They never forward a request to a paired machine.
Each command accepts `--json`.

| Command | Default MCP tool | Result |
|---|---|---|
| `yori layout list` | `list_layouts` | Built-in and custom names, the layout showing, and the layouts folder, guide and schema paths. MCP also reports `app_running`. |
| `yori layout guide` | `layout_guide` | The full guide. JSON and MCP give `text`, `path` and `schema_path`. Use `--path` on the command line to locate the guide without reading it. |
| `yori layout check <name-or-path>` | `check_layout` | Validation notices or a diagnostic. Give MCP exactly one of `name`, absolute `path` or inline JSON `text`. The CLI also accepts relative paths ending in `.json`. |
| `yori layout switch <name>` | `switch_layout` | Ask the running app to switch by `name`. A lost reply can follow a successful switch. Check what is showing before asking again. |

To create a layout, read `guide-1.md` and `layout-schema-1.json` in the
configuration folder's `layouts` directory (`YORI_CONFIG_HOME/layouts`).
Write your own `<name>/layout.json` there and check it. Use a single folder
name with no leading dot. The running app looks up names in its own
configuration folder. To check a draft elsewhere, give its path. Custom
layouts reload on edit. Built-ins are read-only. The commands and tools
never write layout files.

Without the app, listing shows the built-ins and custom layouts on disk
with the current layout unknown. It scans up to 1,024 entries and lists
up to 256 custom layouts, skipping unreadable entries and names reserved
for built-ins. Launch Yori once to create the guide and schema.
An offline check is partial. It checks UTF-8 JSON, format 1 and a
root object with a string `type`. Run it again with the app open for full
validation. An invalid layout gives a nonzero exit status and keeps the
app's diagnostic in JSON and MCP. A refusal or broken reply never turns
into an offline success. Layout and guide files must be regular files up
to 4 MiB. An app exchange has three seconds and a 1 MiB reply limit.

### MCP

Use `yori mcp` over stdio from the terminal. It speaks one JSON-RPC 2.0
object per line. Initialize negotiates 2025-11-25, 2025-06-18
or 2024-11-05, offering the newest supported version for an unknown one.
The server accepts the initialized notification, ping, tools/list,
tools/call and cancellation by request id. Up to 32 calls can be pending.
A line over 1 MiB is discarded with an invalid request error. Other calls
continue. Keep ids unique and match answers by id. Cancelling a call
cannot undo work the daemon already accepted.

Without a live terminal the list is empty and calls are refused, including
with `--orchestrate`. Initialize and ping work independently of the daemon.
The server never starts a daemon or creates a home. It uses the default
home when `YORI_HOME` is unset and refuses empty, relative or unexpanded
paths. Without a terminal token it makes no connection. After a disconnect,
the next list or call can reconnect only to a running daemon that identifies
the same live terminal. Calls already sent are never replayed.

Alongside the four [window layout tools](#window-layouts), the default
tools are `open_file` (absolute path, optional line, end_line
and column), `open_changes` (absolute folder, optional absolute file),
`list_agents` and `list_ports`. Both opens accept placement (`split` or
`tab`) and focus (true or false). A successful call returns structured
content and a text copy. A failed tool reports `isError`.

Only enable `yori mcp --orchestrate` for an agent you trust to run
commands and read screens. It adds `run_helper` (command as an argument
array, optional name and absolute cwd), `read_terminal` (optional history),
`send_text` (literal text including `-`, enter defaults to true),
`send_keys` (array of key names) and `wait_terminal`. The latter four take
a terminal address. Wait again on `still_running: true`. Each timeout is
in seconds, capped at 45. The same daemon permissions apply as in the CLI.

### Setup

Status: **Built** in the daemon, the command line (`yori-setup`,
`yori_daemon::setup`), and the app's setup screen.

An owner of the machine agrees once, with `yori setup-agents` or in the app.
Yori's browser tools ship as a pinned, signed package (`yori browser tools`)
with no system Node.js required (on Linux, glibc 2.28 or newer is required;
musl/Alpine is unsupported for browser tools). Inside every Yori terminal,
`yori` is already on `PATH` automatically; the optional `command` setup step
links `~/.local/bin/yori` for shells outside Yori.
The daemon keeps the answer in `state/setup.state` and does the work, so it
is known on every device, and keeps what it wrote up to date after each
update. Until then no file of any agent is touched. `--dry-run` shows the
exact text that would be written to each file and what would be left alone, and
`--remove` takes all of it out.

| Agent | Tools and browser | How to use them | Reopens its exact chat | Other |
|---|---|---|---|---|
| Claude Code | yes | yes | yes | |
| Codex | yes | yes | yes, once its `/hooks` allows it | |
| Gemini CLI | yes | yes | no | |
| Antigravity | yes | yes | yes | its chat's title in its tab, where `jq` is installed |
| OpenCode | not yet | yes | no | |

An agent is found by its program, on the `PATH` an interactive login shell
has, or by its settings folder. `yori setup-agents` also goes by its own
`PATH` and variables such as `CLAUDE_CONFIG_DIR`, for that run. Where such a
variable names another folder than the login shell does, the login shell's is
set up as well, soon after, and is the one kept up to date from then on; the
command says so and names its files, and a removal takes out both. One installed later is set up by itself and
told about in the app.

- What a person takes out of a file by hand, or deletes with the file, stays
  out until they ask for setup again. An agent whose whole settings folder is
  gone was uninstalled: it is set up again if it comes back.
- An entry named `yori` or `yori-browser` that doesn't run `yori` is theirs,
  and is left alone. So is a JSON file with comments, which rewriting would
  lose.
- Other keys, their order, comments in TOML, file modes and symbolic links
  stay. A file is replaced whole, and not if it changed meanwhile.
- Entries run `YORI_HOME/bin/yori`, which stays when Yori is updated. No
  token and no home's path is written.
- A scratch or preview home never sets up anybody's agents.

**Adding an agent:** describe it in `crates/setup/src/agents/agents.toml`,
whose head says what each key means. Check each part against the real
program first. A file with a new shape needs that shape in its part's module.

**Adding another kind of setup step:** implement `yori_setup::Step` and
`Parts`, every call safe to repeat, and add its line in
`crates/daemon/src/setup/steps.rs`. The app shows it with no change, in
English until its language files have its words. Raise a step's revision only
when it does something people haven't agreed to: they are then asked again.
