# Design T10b.1 — Recover kept conversations

Gate [M10b](../gates/M10b.md) · Reviewed 2026-12-19

## Promises

1. Only restore when the usual startup checks find a kept, started,
   unended terminal with no live or uncertain holder. Require a known
   machine owner, readable trust, a solo session and no parent.
2. Reconstruct only a fixed interactive resume form from an allowlist.
   Never interpret a saved command line, replay prompts, use latest, pass
   permission options, or inspect transcripts. Reopen the agent picker
   without an ID only where it supports one.
3. A process that has returned to its shell loses eligibility. A normal
   handover adopts the live process. All other terminals retain the
   existing recovery behaviour.

## State and messages

The existing holder prober already observes the terminal's foreground
group. On a changed process image or group, recognise a supported agent
by its name or interpreter script. Inspect bounded argv locally to
distinguish interactive starts from batch commands and extract only
an explicit UUID argument. Keep provider forms at the adapter boundary.
Store only agent kind, PID, process start time and optional UUID under
the machine's private state directory. Use the existing token hash from
the sessions file as the per-launch key. No raw token, transcript, args,
title or executable path is saved here. Remove eligibility on foreground
change and delete both files on ordinary exit.

An optional local CLI hook consumes bounded JSON, selecting just the
session or conversation UUID, skipping subagents. Bind to the process
group of its controlling terminal and the inherited terminal token.
Store a second report tagged with the same process identity. A matching
hook report can update a conversation switched inside an agent. Old
reports from the same pane cannot match a different process. Keep both
files private, atomic, at most 1 KiB each. No network call, wire or
sessions format change. Supply opt-in configuration snippets, preserving
users' existing settings. Old holders without these records restore
shells, old daemons ignore the files.

## Transitions and failures

At startup load recovery evidence off the async thread only for eligible
entries. Require a usable original folder and find the fixed agent name
only on absolute machine search paths or the user's local bin directory.
Pass each argument literally. Reserve exact conversations through the
same lock and start guard as new ones. Exclude only the same lost
terminal's obsolete record from conflict checks. While a second device
could not yet connect, already adopted, starting and unreachable
conversations still count. Record resumed starts and keep their IDs
across further restarts. Refusal, missing tools or ambiguous state fall
back to the normal shell. Once started, an agent that exits is exited.
No loop. Cleanup the lost launch's private files.

Only a locally running program can supply hook input. An untrusted report
cannot choose an executable, supply arbitrary argv or name another
terminal. It must match a separately observed foreground process. Validate
IDs and agent kind again at recovery. A shared or revoked starter never
authorizes recovery. A crashed writer leaves the last complete observation
or none. Disk failures and power loss between probes can lose a change,
as with the last known folder. No new polling or work on attach.

## Verification

Exercise the reboot harness with local stand-ins, including two distinct
IDs in one folder, normal exit, shell fallback and adoption. Unit test
the allowlist, hook validation, stale reports and access decisions.

## Review

Independent review, 2026-12-19. Reject trust set aside as damaged,
unreadable trust, unnamed starters, stale device grants and truncated or
relative folders. Require a strict working directory at spawn. Ignore only
the matching dead terminal ID and token hash when reserving. Prune orphans
after adoption and reject stale or ambiguous reports.
