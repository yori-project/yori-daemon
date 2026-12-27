# Design T10g.1–3 — Agent tools

Gate [M10g](../gates/M10g.md) · Status **Reviewed** (2026-12-27)

## Promises

1. Only a local machine Owner can ask. An inherited token binds the request
   to the live terminal's starter. Only listening machine Owners receive it.
2. A successful reply counts deliveries into queues. Opens never enter the
   session log, snapshots, history or diagnostic messages.
3. The CLI and MCP use the same typed operations. Without a verified live
   caller MCP has no tools, and execution, typing and reading screens need
   explicit opt-in. MCP never treats arguments as input streams.
4. Setup is explicit, isolated by agent and reversible for managed content.
   No stored token values, implicit approvals or scratch writes to real homes.

## State

The daemon keeps one opt-in and an eight-entry FIFO per listening connection,
independent of numbered events. Two monotonic token buckets limit opens,
four per terminal and sixteen per machine, refilling at one and four a second
respectively. Forget full idle buckets. No handover state. The SDK remembers
interest across reconnects, with bounded live delivery to each reader.
MCP holds a startup caller and at most 32 pending request ids, one MiB per
input line. Only explicit setup writes disk, in existing agents' native
Markdown, JSON and TOML formats described by the embedded catalog.

## Messages

In client major 1, capability agent-tools (0.1.43), channel zero,
WatchAppActions (461) gets Done, OpenInApp (460) gets OpenedInApp (460,
count) or refusal. OpenAsked (461, id zero) carries the same file or
Changes target plus optional daemon-derived terminal id. Paths are UTF-8
absolute text up to 4096 bytes without NUL. File positions are one-based,
a range requires its start. Placement and focus are hints. Older clients
never opt in. The SDK skips watching older daemons and names the necessary
release before an unsupported open.

## Transitions

1. Verify transport, live starter and machine grant before file lookup.
   Reject unknown tokens for these operations without changing other calls.
   Check for a regular file or existing Changes folder on a blocking worker, allow a deleted file
   selection within Changes. Recheck authority after I/O and at delivery,
   including revocation for keyed Owners. Serialize rate accounting and
   fan-out. Drop excess requests on each full queue without Missed.
2. CLI resolves against cwd and tries literal names before position suffixes.
   MCP negotiates initialize over newline JSON-RPC, answers ping and checks
   Caller at startup and before list/call. Reject a missing token.
   No reconnect may replace a verified connection during an operation.
   Default tools are open_file, open_changes, list_agents and list_ports.
   Only --orchestrate adds run_helper, send_text, send_keys, read_terminal
   and wait_terminal. Zero deliveries is success with no listener, and
   timed out waits report still_running. Fail closed on
   daemon errors. Dispatch only advertised tools, require absolute paths,
   cap waits at 45 seconds. One writer, cancellation by request id.
3. Check real home and all Yori defaults before discovery. Isolated library
   tests supply their own root and bypass ambient agent directories.
   Confine isolated writes including symlink targets to that root. Require
   paired Yori markers or a yori command with mcp arguments on removal too.
   Preserve approvals and foreign entries.
   Detect installed directories and required executable, read through
   symlinks, merge only balanced managed blocks and recognisable entries.
   Retain working binary paths, disabled flags and unrelated keys. Dry run
   and unchanged files stop here. Sync a private sibling with original mode,
   recheck target, mtime and bytes, then atomically rename. Remove only
   managed content. Report each outcome independently.

## How it fails

| Threat or interruption | Result |
|---|---|
| Network sender, session Owner, ended caller, removed device | Refuse or drop, no path disclosed. Local socket trust remains D3's. |
| Hostile input or helper flood | Validate typed fields, bound frames, calls, queue lengths and both rates. |
| Seal, crash, disconnect, delayed or lost delivery | No replay. A new connection opts in again. No evidence of display. |
| Stripped token or prompt requesting execution | Empty tool list without Caller. Default dispatch excludes orchestration even by direct name. |
| Cancel or EOF | No interleaved output. Cancellation cannot undo a daemon operation already sent. |
| Broken file, JSON comments, foreign entry or changed target | Leave it alone, continue elsewhere. |
| Kill or disk failure | Each file stays old or becomes complete. A temporary sibling may remain after a kill. Rerun to finish. No multi-file transaction. |
| Simultaneous edits | Detect changes through the final comparison. Filesystems lack portable atomic compare-and-rename against an uncooperative writer in the remaining syscall window. |

## Questions for the owner

None outstanding.

## Review

Independent design reviewer, 2026-12-27. Clarified caller continuity, tool
results and ownership checks for removal and isolated paths.
