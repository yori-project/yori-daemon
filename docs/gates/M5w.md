# Gate M5w: Filesystem creation, rename and delete

Status: **Locked** (2026-12-27)
Owner sign-off: the owner, 2026-12-27 (locked as proposed, with Q6 updated to remove the 8 MiB read cap for `"file-ops"` peers)

See [../stage-gates.md](../stage-gates.md) for how gates work.

## Goal

An Owner of a machine can create new files and folders, rename existing files
or folders, and delete files or folders on that machine (local or remote)
through typed daemon protocol requests in `yori-proto`, `yori-client`, and
`yori-daemon`, with Owner-only authority enforcement, symlink-safe path
handling, structured refusal values, and clean degradation against older
daemons.

## In scope

- Roadmap tasks: **T5w.1** (Protocol messages, `"file-ops"` capability, and
  structured refusals), **T5w.2** (Daemon filesystem handlers with Owner checks
  and symlink-safe operations), **T5w.3** (`yori-client` typed API, capability
  gating, and fake-daemon test hooks).

## Explicitly out

- Moving files across distinct filesystems by copy-and-delete (`EXDEV` is
  refused cleanly rather than performing a non-atomic copy).
- OS Trash / Recycle Bin integration (headless Linux servers over SSH/QUIC
  have no desktop Trash; deletion is permanent and clients must confirm first).
- Recursive copy / duplicate RPCs (can be added later if needed).
- Allowing non-owner collaborators (Editors or Viewers) to create, rename, or
  delete files on a host machine.
- New `yori` CLI subcommands for file creation/rename/delete (owners already
  have shell utilities; `yori-client` exposes the typed API for desktop apps
  and other clients).

## Questions

### Q1. Capability name, envelope block, and message set

What capability and protocol messages should be added in major 1?

- **Proposal:** Add capability `"file-ops"` (`protocol = "client"`) in
  `crates/proto/capabilities.toml`, `yori/client/m1/file_ops.proto` in
  envelope block **610–659** (all requests and answers on channel 0, single
  round-trip), and an optional `create_new` flag on `WriteFile`:
  - `CreateFile { bytes path = 1; }` → `CreatedFile { FileInfo file = 1; }`
    (creates an empty regular file exclusively with `O_CREAT | O_EXCL |
    O_NOFOLLOW`, mode `0644`, flushing the parent directory; refuses if
    anything already exists at `path`).
  - `CreateFolder { bytes path = 1; bool parents = 2; }` →
    `CreatedFolder { bytes path = 1; }` (creates a directory with mode `0755`;
    when `parents = false`, uses a single `mkdir` and refuses if the path
    already exists; returns the resolved absolute path).
  - `RenamePath { bytes from = 1; bytes to = 2; }` →
    `RenamedPath { bytes path = 1; }` (renames/moves a file, symlink, or
    folder; refuses if `to` already exists rather than silently clobbering
    it).
  - `DeletePath { bytes path = 1; bool recursive = 2; }` → `Done` (removes a
    file, symlink, empty folder, or—only when `recursive = true`—a non-empty
    directory tree).
  - `WriteFile`: add `bool create_new = 4;` (default `false`, backward-
    compatible with older peers; mutually exclusive with `unchanged`). When
    `create_new = true`, the upload commits exclusively (no-clobber) and
    refuses with `Refusal::AlreadyExists` if anything already exists at
    `path`, enabling safe drag-and-drop file uploads into folders without
    silently overwriting existing files. For `"file-ops"` peers, `WriteFile`
    streams directly to disk without the 8 MiB `MAX_WRITE` cap (while
    `EditFile` keeps its 8 MiB in-memory cap).
  - `ReadFile`: add `optional uint64 max_bytes = 2;`. When omitted, the
    daemon preserves the legacy `MAX_READ` (8 MiB) cap for older peers; when
    set to `0`, the daemon streams the entire file with no size cut; when set
    to a positive value, the daemon cuts at that limit.
- **Alternatives:**
  - A) Reuse `WriteFile` with a `create_new` flag for `CreateFile` — requires
    opening a streaming transfer channel (`Ready` / `UploadBytes` / `Written`)
    just to create a 0-byte file.
  - B) Have clients run `Exec` (`mkdir`, `mv`, `rm`, `touch`) — violates D27
    (daemon owns structured file operations and refusal values), depends on
    shell/coreutils flags across OSes, and loses structured `AlreadyExists` /
    `NotEmpty` refusals.
- **Owner's answer:** Approved as proposed (owner, 2026-12-27), with `ReadFile.max_bytes` and streamed `WriteFile` removing the 8 MiB cap per Q6.

### Q2. Authority, path validation, and symlink safety

How are permissions, paths, and symlinks handled for every file operation?

- **Proposal:**
  - **Authority:** Owner of the machine only (matching `ListFolder`,
    `ReadFile`, and `WriteFile`). Any non-owner connection is refused with
    `Refusal::NotAllowed`.
  - **Path validation:** Non-empty, `<= MAX_PATH` bytes, no NUL bytes;
    absolute or relative to the user's home. Reject paths whose final
    component is `.` or `..` (or root `/`).
  - **Symlink discipline:**
    - Ancestor directories follow symlinks (matching `ListFolder` and
      `ReadFile`, so Owners browsing inside symlinked project trees work as
      expected).
    - The **final component is never followed** for `CreateFile`, `RenamePath`,
      or `DeletePath`: deleting a symlink removes the symlink itself (never
      its target or target directory's contents); renaming a symlink renames
      the symlink itself.
    - `RenamePath` refuses to overwrite an existing destination (`to`) using
      no-replace primitives (`renameat2(..., RENAME_NOREPLACE)` on Linux,
      `renamex_np(..., RENAME_EXCL)` on macOS, with an explicit `lstat` check
      fallback if the underlying filesystem returns `ENOSYS`/`EINVAL` for
      `RENAME_NOREPLACE`).
    - `DeletePath { recursive: true }` walks using directory file descriptors
      (`openat` with `O_DIRECTORY | O_NOFOLLOW` + `unlinkat`), never following
      symlinks inside the deleted tree (matching `files/put.rs`'s fd-safe
      removal).
- **Alternatives:**
  - A) Use `std::fs::rename` and `std::fs::remove_dir_all` directly —
    `std::fs::rename` silently overwrites an existing target file (data loss
    on a typo), and fd-based recursive removal provides stronger TOCTOU
    symlink safety.
- **Owner's answer:** Approved as proposed (owner, 2026-12-27).
- **Proven by:** Daemon unit and integration tests for non-owner refusal,
  symlink delete/rename safety, no-clobber rename, and fd-safe recursive
  delete; S-232.

### Q3. Structured refusal values (D27)

What structured refusals should the daemon return so clients can render
localised UI feedback without parsing English error strings?

- **Proposal:** Extend `Refusal.why` in `yori/client/m1/answers.proto`
  (emitted when the peer lists `"file-ops"`):
  - `AlreadyExists { bytes path = 1; }` (field 13) — returned when
    `CreateFile`, `CreateFolder`, `RenamePath`, or `WriteFile { create_new:
    true }` encounters an existing entry at the target path.
  - `NotEmpty { bytes path = 1; }` (field 14) — returned when
    `DeletePath { recursive: false }` encounters a non-empty directory.
  - Reuse existing `NotThere` (field 11) when `from` (on rename), `path` (on
    delete), or a missing parent directory does not exist, and `NotAllowed`
    (field 3) for non-owners.
  - Other OS errors (e.g. `PermissionDenied`, `EXDEV` cross-device rename,
    `EROFS`) return `Error` with plain-text explanation.
- **Alternatives:**
  - A) Return plain `Error` strings for everything — violates D27 / D36
    (forces apps to match English text or fail to localise common cases like
    "already exists").
- **Owner's answer:** Approved as proposed (owner, 2026-12-27).
- **Proven by:** `yori-schema check`, daemon refusal tests, and S-231 / S-232.

### Q4. Safety rails on `DeletePath`

Should the daemon enforce hard refusals against obviously catastrophic targets
and permanent vs Trash semantics?

- **Proposal:**
  - **Permanent deletion** (`unlinkat` / `rmdir`): consistent across local
    machines and headless Linux servers where no desktop Trash exists.
    Clients are responsible for explicit confirmation before sending
    `DeletePath`.
  - **Hard daemon guardrails:** Even for an Owner with `recursive = true`,
    refuse to delete `/` or the daemon's own resolved `$HOME` directory
    itself, returning a clear refusal/error before touching anything.
- **Alternatives:**
  - A) Move to OS Trash on macOS/Linux desktop and permanently delete on
    headless servers — inconsistent semantics across machines, adds
    platform-specific trash crates, and can fail silently on network/bind
    mounts.
  - B) No `$HOME` guardrail — a buggy client passing `""` or `$HOME` could
    wipe the user's home directory.
- **Owner's answer:** Approved as proposed (owner, 2026-12-27).
- **Proven by:** Daemon guardrail unit tests (`/` and `$HOME` refused) and
  S-232.

### Q5. Older daemon / client compatibility and `yori-client` surface

How should `yori-client` behave when talking to an older daemon that lacks
`"file-ops"`?

- **Proposal:**
  - `yori-client` checks `self.capabilities().has(capability::FILE_OPS)` before
    sending any of `create_file`, `create_folder`, `rename_path`, or
    `delete_path`, refusing locally with `Error::Unsupported` naming the
    required daemon release without sending an unknown frame.
  - Expose `Client::supports_file_ops(&self) -> bool` (or check via existing
    capability query) so desktop apps can dim unsupported actions in context
    menus with an honest "update daemon" tooltip before the user clicks.
  - Add `Error::AlreadyExists(PathBuf)` and `Error::NotEmpty(PathBuf)` to
    `yori-client` alongside `Error::NotThere(PathBuf)`, plus fake-daemon test
    helpers.
- **Alternatives:**
  - A) Send the message anyway and wait for `Unsupported` — cannot dim
    unavailable menu items up front.
- **Owner's answer:** Approved as proposed (owner, 2026-12-27).
- **Proven by:** `yori-client` capability-gating tests and older-daemon fake
  tests.

### Q6. `MAX_READ` limit for rich file previews

`yori_proto::MAX_READ` is currently **8 MiB**. Should M5w keep 8 MiB or raise
it for image previews?

- **Proposal:** Keep `MAX_READ = 8 MiB` unchanged in M5w. It covers virtually
  all source files, Markdown documents, SVGs, and screenshots/UI assets while
  bounding memory and remote/relay bandwidth; files over 8 MiB are honestly
  reported by the app as too large to preview.
- **Alternatives:**
  - A) Raise `MAX_READ` to 32 MiB — lets large raw photos preview directly,
    at the cost of larger in-memory buffers and slower transfers over relays.
- **Owner's answer:** No max read cap is needed (owner, 2026-12-27). Add
  `optional uint64 max_bytes = 2` to `ReadFile` (`0` = stream the whole file
  without cutting; omitted = legacy `MAX_READ` for older peers so older
  clients never reject larger transfers) and remove the 8 MiB cap on streamed
  `WriteFile` for `"file-ops"` peers (`EditFile` stays bounded in memory).
- **Proven by:** `ReadFile` unbounded stream tests (> 8 MiB), legacy
  `MAX_READ` compatibility tests, and `WriteFile` streamed upload tests.

## Acceptance

The stage is done when all of these hold:

- [ ] Design doc in `docs/designs/file-ops.md` written and reviewed before code
- [ ] `just check` passes (`yori-schema check`, `cargo deny`, `clippy -D
      warnings`, all unit and integration tests)
- [ ] Scenarios **S-231** and **S-232** pass (`--json` report attached):
  - **S-231:** Owner creates a file and a folder, renames/moves both, uploads
    a file with `create_new: true`, and receives structured `AlreadyExists` on
    duplicate create, no-clobber rename, or no-clobber upload; remote machine
    works identically.
  - **S-232:** Owner deletes a file, a symlink (target untouched), an empty
    folder (`recursive: false` fails with `NotEmpty` on non-empty folder), and
    a non-empty folder (`recursive: true`); `/` and `$HOME` are refused;
    non-owner collaborator is refused on every file op.
- [ ] Docs updated: `docs/protocol.md`, `docs/sharing-and-security.md`,
      `docs/roadmap.md`, `docs/engineering/scenarios.md`
- [ ] Owner demo: `yori-client` file operations verified on local and remote
      daemons, including older-daemon capability refusal

## Open during build

| # | Question | Options and recommendation | Built meanwhile | Raised by / date | Owner's answer |
|---|---|---|---|---|---|

## Changes to locked answers

| Q | Was | Now | Date | Why |
|---|---|---|---|---|
