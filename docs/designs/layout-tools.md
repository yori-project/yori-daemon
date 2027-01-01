# Design T5x.1: Window layout tools

Gate [M5x](../gates/M5x.md) · Status **Reviewed** (2026-12-31)

## Promises

1. The CLI and default MCP tools use the same local layouts and checks.
   MCP still verifies the live terminal on every list and call. A request
   never goes to another machine.
2. The app decides what is showing, whether a layout passes full validation
   and whether to switch. A local check always identifies its limits.
3. Only the existing setup step edits files. Refreshing its managed block
   is idempotent and removal preserves the person's own instructions.

## State

The app writes `guide-1.md` and `layout-schema-1.json` in the layouts
folder. Each custom layout has its own `<name>/layout.json`. No cache,
daemon state or new credentials. Every call takes a fresh snapshot.
MCP retains its 32-call and 1 MiB input line limits.

Use `YORI_APP_HOME` for state, otherwise `~/Library/Application Support/Yori`
on macOS, `%LOCALAPPDATA%\Yori\state` on Windows, and
`$XDG_STATE_HOME/yori` (default `~/.local/state/yori`) on Linux.
Use `YORI_CONFIG_HOME` for configuration, otherwise `%APPDATA%\Yori`
on Windows or `$XDG_CONFIG_HOME/yori` (default `~/.config/yori`).
Layouts live in `layouts` under configuration.

## Messages

Each Unix connection to `app.sock` in app state carries one newline-delimited
JSON request and reply. Limit the reply to 1 MiB and the exchange to three
seconds. The CLI's `--json` and MCP structured results carry the same facts.
Access to the app socket is local to the OS user. This channel carries
no daemon role or terminal token. The live terminal check authorizes use
of MCP and conveys no Owner grant to the app.

| CLI | MCP | Request and answer |
|---|---|---|
| list | list_layouts | `{"cmd":"layouts"}` gives ok, dir, guide, schema, showing, built_in and custom. MCP also reports app_running. |
| guide | layout_guide | Use the same paths. Return path, schema_path and the entire guide text. CLI --path needs no read. |
| check | check_layout | `{"cmd":"check-layout","name":"…"}` for a name or `{"cmd":"check-layout","text":"…"}` for a file or inline text. The reply gives ok, notices and any more_notices count, or error, path, line and column. |
| switch | switch_layout | `{"cmd":"do","command":"layout.switch","args":["name"]}` gives ok or error. |

## Transitions

1. List from the app when available. Otherwise report app_running false,
   showing unknown, the built-ins yori, focus, agents, scene, zen-cockpit,
   command-deck and glass, then sorted custom names. Scan at most 1,024
   entries for up to 256 readable layouts. Skip hidden folders, built-in
   names in any ASCII case and entries that disappear or cannot be opened.
   CLI JSON preserves the live reply exactly. MCP adds app_running true.
   Guide uses the live paths when available and the versioned paths otherwise.
2. Check exactly one MCP argument (name, absolute path or text). CLI paths
   ending in .json may be relative. Check and switch accept single folder
   names without a leading dot or separators. Send a name unchanged so
   the app can match folders case-insensitively in its own configuration
   folder and open files with `O_NOFOLLOW`. Offline checks resolve names
   locally and reject links escaping the layouts folder. For paths and
   inline text send the original text. Open local files without blocking
   on a pipe and require a regular file. Read up to 4 MiB plus one byte
   off the async runtime and reject oversized files before decoding UTF-8.
   Invalid layouts keep their structured diagnostic and fail the CLI.
   Human output skips empty locations and reports any extra notices.
   When offline, parse JSON, require an object with format 1 and a root
   object with string type, and warn about full validation.
3. Send a switch once. Only an affirmative reply means success. MCP marks
   switching as a non-destructive change to the window's active layout.

## How it fails

- Fall back to offline reads only when connecting returns `NotFound` or
  `ConnectionRefused`, or on platforms without Unix sockets. Switching
  then fails. A refusal from a running validator is final, including an
  older app rejecting a named check. Malformed, truncated or oversized
  replies cannot confirm a switch or a successful check.
  A lost reply or cancellation may follow an applied switch. Never replay.
- Missing folders give an empty custom list. An absent guide directs the
  caller to launch Yori. Report other read errors. Bound reads even if
  files grow. Concurrent edits may require checking again.
- Calls share no connection or mutable state. A crash leaves no layout
  writes. Setup keeps its existing atomic replacement and recovery rules.
  Daemon restarts retain the existing MCP caller verification.

## Questions for the owner

See the gate.

## Review

Independent design review, 2026-12-31. Clarified the app socket's authority,
preservation of live JSON, bounded guide reads and checks on opened files
and named folders.
