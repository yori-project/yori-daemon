# Design T5w.1–T5w.3: Filesystem creation, rename, delete, and unbounded reads

Gate: [M5w](../gates/M5w.md) · Status: **Reviewed** (2026-12-27)

## Promises

1. Only an **Owner of the machine** may execute `CreateFile`, `CreateFolder`,
   `RenamePath`, `DeletePath`, `ReadFile`, or `WriteFile`. Any non-owner is
   refused: with `Refusal::NotAllowed` where its client lists `"file-ops"`,
   else in words, as before.
2. `CreateFile` creates an empty regular file exclusively (`O_CREAT | O_EXCL |
   O_NOFOLLOW`, mode `0644`, parent flushed); if any entry (including a broken
   symlink) exists at `path`, it refuses with `Refusal::AlreadyExists` without
   modifying disk.
3. `CreateFolder` creates a directory (mode `0755` less the umask); with
   `parents = false`, an existing entry returns `Refusal::AlreadyExists`. With
   `parents = true` every missing folder above gets the same mode and is
   flushed into its parent, a folder already there is as good as made, and
   anything else there returns `Refusal::AlreadyExists`.
4. `RenamePath` renames/moves without overwriting an existing destination
   (`renameat2(RENAME_NOREPLACE)` on Linux, `renamex_np(RENAME_EXCL)` on macOS,
   checked fallback if `ENOSYS`/`EINVAL`); an existing destination returns
   `Refusal::AlreadyExists`. A symlink at `from` is renamed itself, never its
   target.
5. `DeletePath` removes a file, symlink (itself, never its target), or empty
   folder (`recursive = false`; non-empty folder returns `Refusal::NotEmpty`).
   With `recursive = true`, it walks directories using `openat(O_DIRECTORY |
   O_NOFOLLOW)` and `unlinkat`, never following symlinks inside the tree.
   Deleting `/`, `$HOME`, `YORI_HOME` or any folder either is in is always
   refused before anything is touched: deleting a folder above a home deletes
   the home. Each is known as named and with symlinks followed, by path and by
   device and inode (a file system that ignores case gives one folder several
   names), and is checked again for each folder the walk enters.
6. `WriteFile { create_new: true }` refuses with `Refusal::AlreadyExists` if
   the target already exists at start or commit time: linked to its name via
   `linkat`, then its temporary name removed, or `RENAME_NOREPLACE` only where
   the file system has no links. At commit time the value is
   `TransferFailed.refusal`, beside the words. And
   `create_new: true` combined with `unchanged: Some(_)` is rejected.
7. `ReadFile` supports `optional uint64 max_bytes`: omitted defaults to legacy
   `MAX_READ` (8 MiB) for older peers; `Some(0)` streams the complete file
   without cutting, as big as it was when opened, so a log still being written
   to ends (a file that says no size, as in `/proc`, is read to its end, at
   most `MAX_READ`); `Some(n)` cuts at `n` bytes. For `"file-ops"` peers,
   streamed `WriteFile` writes directly to disk without the 8 MiB `MAX_WRITE`
   cap (`EditFile` retains its 8 MiB in-memory cap).
8. Older daemons lacking `"file-ops"` are detected before sending in
   `yori-client`, returning `Error::Unsupported`. A client asks beforehand
   with `Client::can(Feature::FileOps)`, the existing capability query (the
   gate's Q5 allows either). `read_file_full` holds the whole file in memory;
   `read_file_up_to` is the bounded read.
9. A recursive delete holds up nothing else on its connection.

## State

No new persistent state on disk. All operations are stateless filesystem
transactions executed on the daemon's blocking pool (`tokio::task::spawn_blocking`),
bounded by existing per-connection channel limits and `MAX_PATH` (4096 bytes).
A recursive delete runs in a task of its own, at most 4 at once in the daemon
(each holds a blocking thread): the connection's next request is handled as
soon as it is begun, and it is answered as it ends, out of turn. That is the
one request answered so, since only it may take minutes; the others stay in
order.

## Messages

Capability: `"file-ops"` (`protocol = "client"`) in `crates/proto/capabilities.toml`.

In `yori/client/m1/file_ops.proto` (envelope block **610–659** in
`envelope.proto`):
- `ToDaemon`: `CreateFile` (`610`), `CreateFolder` (`611`), `RenamePath` (`612`),
  `DeletePath` (`613`).
- `FromDaemon`: `CreatedFile` (`610`), `CreatedFolder` (`611`),
  `RenamedPath` (`612`). (`DeletePath` replies `Done`.)

In `yori/client/m1/files.proto`:
- `ReadFile`: add `optional uint64 max_bytes = 2;`.
- `WriteFile`: add `bool create_new = 4;`.

In `yori/client/m1/answers.proto`:
- `Refusal.why`: add `AlreadyExists already_exists = 13;` and
  `NotEmpty not_empty = 14;`, each carrying `bytes path = 1;`.

In `TransferFailed`: add `Refusal refusal = 2;`, sent only to a client that
lists `"file-ops"`. One that doesn't know the field skips it and has the
words; a case a later release adds is read as none.

## Transitions

1. Request arrives on channel 0 → verify the connection's grant is the
   machine's Owner's, else `NotAllowed`.
2. Validate path(s): non-empty, `<= MAX_PATH`, no NUL; the last part of the
   text not `.` or `..`; resolve relative paths against the user's home.
3. Open the entry's folder once, symlinks on the way followed. Everything
   after is relative to that descriptor, never by path again, so a folder
   swapped for a symlink meanwhile leads nowhere else.
4. Check the resolved path can be told (UTF-8, `<= MAX_PATH`) before changing
   anything.
5. Execute the blocking filesystem op:
   - `CreateFile`: `openat(O_WRONLY|O_CREAT|O_EXCL|O_NOFOLLOW, 0644)`, fsync
     the folder, return `FileInfo`.
   - `CreateFolder`: `mkdirat`, for each missing folder in turn when
     `parents = true`, each opened as itself for the next; return the path.
   - `RenamePath`: no-replace rename between the two folders, return the path.
   - `DeletePath`: refuse a protected folder; `unlinkat` a file or symlink;
     `unlinkat(AT_REMOVEDIR)` a folder when `!recursive` (`ENOTEMPTY`/`EEXIST`
     is `NotEmpty`); else walk it.
6. The recursive walk is a loop, not a recursion, so neither the stack nor the
   descriptors grow with depth: down by `openat(O_NOFOLLOW)`, up by `..`,
   which must be the very folder (device and inode) it came down from, else
   the walk stops. `ENOENT` is as good as removed. A folder that isn't empty
   when it should be is emptied again, at most 100 times.
7. Say what stopped it. As values, with `file-ops`: `NotAllowed`, `NotThere`,
   `AlreadyExists`, `NotEmpty`, for any of these requests. With `not-there`
   alone: `NotThere`, for a listing or a read only, since such a client reads
   a value as the answer to nothing else. Otherwise a plain `Error`.

## How it fails

- **Process killed mid-write:** `WriteFile` writes to a `.yori-*` temp file
  and commits atomically; `CreateFile` / `CreateFolder` / `RenamePath` are
  single syscalls (`CreateFolder` with parents, one for each).
  `DeletePath { recursive: true }` stops wherever killed; the user can retry
  deletion.
- **Connection ends during a recursive delete:** one waiting its turn isn't
  begun; one begun goes on to its end.
- **Something keeps adding to a folder being deleted:** the delete ends with an
  error after emptying it 100 times, never running without end.
- **Concurrent client creates same path:** `O_CREAT | O_EXCL` and
  `RENAME_NOREPLACE` / `linkat` guarantee one succeeds and the second receives
  `Refusal::AlreadyExists`.
- **Hostile peer:** non-owner refused before touching disk; path length and
  NUL checked; `.` / `..` / `/`, both homes and the folders above them guarded; symlinks never followed on delete
  or rename.
- **Older daemon or older client:** older daemon rejects unknown requests with
  `Unsupported` (and `yori-client` checks `"file-ops"` before sending); older
  client omits `max_bytes` and receives legacy `MAX_READ` cap.

## Questions for the owner

None; all questions locked in [M5w](../gates/M5w.md).

## Review

Reviewed against M5w gate promises and D27 threat model (2026-12-27):
verified exclusive creation (`O_NOFOLLOW`), no-clobber rename (`RENAME_NOREPLACE`
/ `RENAME_EXCL`), fd-safe recursive delete without following symlinks, `$HOME`
and `/` guardrails, and backward-compatible `ReadFile.max_bytes` /
`WriteFile.create_new` defaults.
