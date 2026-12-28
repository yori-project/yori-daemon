# Reopen a chat after reboot

Enable **Keep terminal** for the pane or start it with `yori new --keep`.
Use a new terminal on the updated machine. A running holder from an
older build has no recovery record. A normal restart leaves a live
program running. If the machine reboots, the daemon tries to reopen
the conversation in that pane's last folder.

Recovery requires a private session and a terminal started by a machine
owner. It skips helpers and ended terminals. A missing folder or program,
unreadable trust, or a conversation already in use gives you a shell.
Once an agent starts, it handles its own login and any expired or deleted
conversation. Quitting it ends that restored terminal.

## Which starts work?

| Interactive command | With a known ID | Without an ID |
|---|---|---|
| `claude` | `claude --resume ID` | Resume picker |
| `codex` | `codex resume ID` | Resume picker |
| `agy` | `agy --resume ID` | Shell |

An explicit conversation UUID works without setup. This includes
`claude --session-id ID` from the menu, and guarded initial-prompt starts
(such as `claude --session-id ID -- <prompt>`, `codex -- <prompt>`, or
`agy --prompt-interactive <prompt>`), which resume without replaying the
prompt. Plain starts usually need a hook for the exact ID. Use hooks too if
you change conversations in the same program. Only the interactive forms in
the [built-in list](../crates/daemon/src/holder/program/kept_chat/agents.toml)
are recognised. Extra arguments, batch jobs and unknown commands fall
back to a shell. The daemon looks for the command in absolute directories
on its PATH and in `~/.local/bin`.

## Enable exact recovery for new chats

The simplest way is to agree once in Yori's setup screen or run
`yori setup-agents` on the **machine running the terminal**: Yori installs and
maintains the recovery hook alongside each agent's tools. To add the hook by
hand instead, use a trusted absolute path to the updated `yori` in place of
`/path/to/yori` and merge the entry into existing JSON, keeping your other
hooks. Review and enable the command in `/hooks` if the agent asks. Start a new
chat in a kept pane after adding the hook.

For `~/.codex/hooks.json` or `~/.claude/settings.json`, append the group
below to `hooks.SessionStart` if it already exists.

```json
{
  "hooks": {
    "SessionStart": [
      { "hooks": [{ "type": "command", "command": "/path/to/yori remember-chat" }] }
    ]
  }
}
```

For `~/.gemini/config/hooks.json`, add a named entry at the top level.

```json
{
  "yori-resume": {
    "SessionStart": [{ "type": "command", "command": "/path/to/yori remember-chat" }]
  }
}
```

To opt out of reporting, remove just the hook you added. To stop recovery
of a pane entirely, turn off Keep for that terminal.

## What Yori remembers

The holder's foreground check records the recognised agent and process
identity. The optional local hook reads up to 64 KiB of JSON on standard
input and stores only a validated conversation UUID and the agent and
process it came from. The two records must match the same terminal launch
and foreground agent. Yori never chooses the latest chat, reads a
transcript or resends a prompt.

These private records under `YORI_HOME/state/kept-chats` are cleared on
normal terminal exit and pruned after recovery. A process switch just
before power loss can precede the next foreground check, so recovery
uses the last recorded observation.
