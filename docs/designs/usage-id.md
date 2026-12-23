# Design T9f.3: the usage ID

Gate: [M9f](../gates/M9f.md) · Status: **Built** (2026-12-23)

The daemon keeps one random ID for its machine and gives it to the
machine's owners when their app asks, so the app's usage counts can count the machine once.

## Promises

1. The ID is 16 bytes from the system's random source, and nothing else
   goes into it. The daemon uses it for nothing and sends it to no host.
2. It is made the first time an owner's client asks for it. The app asks
   only when it is about to report, so a machine whose owners have usage
   reporting off never has one.
3. It stays the same across restarts, crashes, updates and hand-overs.
4. Only a connection that owns the machine (`owns_machine`) is given it. A
   member is refused, and no ID is made for them.
5. A failure with it affects nothing but its own answer, which says there
   is none. The log says why, once.

## State

| Who | What | Where | Written | Forgotten | Bound |
|---|---|---|---|---|---|
| Daemon | The usage ID | `usage.id` in the home: 16 raw bytes, 0600 | when first asked for, atomically, never over a file that is there (`yori_net::fs::write_new`, as `terminal-tokens.key`) | never by the daemon; deleting the file gives the machine a new one at the next start | 16 bytes |
| Daemon | The same, once read | memory | when first asked for | when it stops | one |

## Messages

Major 1, additions only, shaped as `LastUpdate` and its report are.

- Capability `usage-id` (`client`), registered with the release it ships in.
- `GetUsageId {}`, from an owner's client.
- `UsageIdReport { optional bytes id = 1; }`, its answer: none when the
  daemon can't keep one. A receiver takes any length but 16 as none.
- A client that isn't an owner is refused, as for `LastUpdate`.
- `Client::usage_id()` asks, and gives the ID or none. It sends nothing to a
  daemon that doesn't list `usage-id`.

An older daemon is never asked, and an older client never asks. Legacy bytes
are unchanged: a legacy client's request can't carry it.

## Transitions

1. An owner's client asks. If the ID is in memory, it is the answer.
2. Otherwise `usage.id` is read. 16 bytes: kept in memory and answered.
3. Missing: 16 random bytes are written (**to disk**), then answered. If
   the file appeared meanwhile, that one is read instead.
4. A regular file of any other length, shorter or longer, is damaged: it is
   moved aside (`yori_net::fs::set_aside`), the log says so, and step 3
   makes a new one.
5. Unreadable for another reason (permissions, a symlink, not a regular
   file): left as it is, the log says why, the answer is none.

One lock covers steps 1 to 5, so two owners asking at once get the same ID.
They run off the daemon's async threads: a slow disk holds up this answer
alone.

## How it fails

- **Killed during the write:** the file is whole or absent. A leftover temp
  is cleaned as for the home's other files.
- **The disk refuses the write:** the answer is none, so an ID that would
  change at the next start is never reported.
- **Hand-over:** the next daemon reads the same file. Only a missing file
  is made, and never over one that is there, so both agree.
- **A hostile owner's client:** it can learn the ID, which is meant for it,
  and make false reports with it. The collector's totals are estimates.
- **A member who can type in a shared terminal:** the daemon refuses them,
  but they run commands as the machine's user, so can read `usage.id`, as
  they can anything in the home. They can do with it what a hostile owner's
  client can.
- **A home copied to another machine** (a disk image, a restored backup):
  both have the same ID and count as one machine, and their owners as
  one person. Not covered: telling them
  apart would mean making the ID from something about the machine.
- **An in-process daemon with no home:** has no ID and answers none.

## Tests

- The same ID after a restart; a new one, the old file set aside and a log
  line when the file is too short and when it is too long; none, and the
  file untouched, when it can't be read.
- No file exists until an owner asks. A member is refused and none is made.
- Two owners asking at once get one ID.
- The client crate asks nothing of a daemon without `usage-id`.
- The schema check passes; the older golden bytes are unchanged.

## Questions for the owner

None.

## Review

Independent review, 2026-12-23. A file longer than 16 bytes would never have
been replaced, and the replacement itself couldn't work as written: now set
aside and made again. The ID would have been made for owners with reporting
off, because it was told to every owner on connecting: now it is asked for.
Merged people on cloned machines are said. The author checked the changes.
