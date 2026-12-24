# Design T9f.3: the usage ID

Gate: [M9f](../gates/M9f.md) · Status: **Built** (2026-12-23)

The daemon keeps one random ID for its machine and gives it to the
machine's owners when their app asks, so the app's usage counts can count the machine once.
The answer also says which system the daemon was built for (0.1.31), so they
can count machines by system.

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
6. The system is one of three words, `macos`, `linux` or `windows`: never
   its version, distribution, processor or the machine's model. The same
   owners are told it, with the ID or without one.

## State

| Who | What | Where | Written | Forgotten | Bound |
|---|---|---|---|---|---|
| Daemon | The usage ID | `usage.id` in the home: 16 raw bytes, 0600 | when first asked for, atomically, never over a file that is there (`yori_net::fs::write_new`, as `terminal-tokens.key`) | never by the daemon; deleting the file gives the machine a new one at the next start | 16 bytes |
| Daemon | The same, once read | memory | when first asked for | when it stops | one |

## Messages

Major 1, additions only, shaped as `LastUpdate` and its report are.

- Capability `usage-id` (`client`), registered with the release it ships in.
- `GetUsageId {}`, from an owner's client.
- `UsageIdReport { optional bytes id = 1; optional string system = 2; }`,
  its answer. `id`: none when the daemon can't keep one. A receiver takes
  any length but 16 as none. `system` (0.1.31): the system the daemon was
  built for, left out when it is none of the three. A receiver takes any
  other word as none.
- A client that isn't an owner is refused, as for `LastUpdate`.
- `Client::usage_facts()` asks, and gives the ID or none and the system or
  none. It sends nothing to a daemon that doesn't list `usage-id`.
  `Client::usage_id()` gives the ID alone, by the same ask.

A daemon before 0.1.29 is never asked, and an older client never asks. Legacy
bytes are unchanged: a legacy client's request can't carry it. The system
needs no capability of its own: a daemon of 0.1.29 or 0.1.30 leaves it out,
which is none, and a client of those releases passes it over.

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
- **An in-process daemon with no home:** has no ID and answers none, with
  its system.
- **A hostile daemon:** it can say another of the three words, but no text of
  its own reaches the app.

## Tests

- The same ID after a restart; a new one, the old file set aside and a log
  line when the file is too short and when it is too long; none, and the
  file untouched, when it can't be read.
- No file exists until an owner asks. A member is refused and none is made.
- Two owners asking at once get one ID.
- An owner is told the system, with an ID and when none can be kept. A word
  that isn't one of the three is read as none, and the ID still read.
- The client crate asks nothing of a daemon without `usage-id`.
- The schema check passes; the older golden bytes are unchanged, and an answer
  with each system has its own, in 0.1.31's folder.

## Questions for the owner

None.

## Review

Independent review, 2026-12-23. A file longer than 16 bytes would never have
been replaced, and the replacement itself couldn't work as written: now set
aside and made again. The ID would have been made for owners with reporting
off, because it was told to every owner on connecting: now it is asked for.
Merged people on cloned machines are said. The author checked the changes.
