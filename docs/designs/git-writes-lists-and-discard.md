# Design T5q.2: git writes for Stage all and Discard

Gate: [M5q](../gates/M5q.md) (Q5 to Q10, Q12; Open during build T5q.2-1 to
T5q.2-4) · Status: **Built** (reviewed and built 2026-12-11)

The client crate's part of Stage all, Unstage all and Discard: a write that
stages or unstages any number of listed paths in one exec, and a write that
discards a file's or a hunk's not-staged changes, checked against what the
read showed. No protocol change: each is an `Exec` script, as `Write::Hunk`
is (Q6). The app's buttons, questions and words are the app's gate; this
task gives it the calls and the facts to word.

Q8 was answered again by the owner on 2026-12-11, after the undo was
dropped: the read gives every listed file its work-tree id (no content), so
every discard is checked, and a file whose id the read didn't get (past a
cut read) is not offered Discard.

## Promises

1. **One exec for any list.** A list write is made from the read that
   listed its paths (`Changes::stage_list(paths)`,
   `Changes::unstage_list(paths)`), and sends the paths on the exec's input,
   NUL-separated; `xargs -0` passes them to `git add --` or
   `git reset -q --`. 5,000 paths of 100 bytes (past the 256 KiB argument
   bound) are staged, then unstaged, in one exec each (Q5).
2. **Bounded before it runs.** `list_fits(paths)` says whether a list fits
   the exec's 1 MiB input; `ListWrite::exec` refuses one that doesn't, and
   an empty list, before anything runs.
3. **Never everything.** Each path names that file (`--literal-pathspecs`);
   git is never run with no path (`git reset -q --` with none would unstage
   everything, and GNU `xargs` runs its command once on empty input: each
   batch's shell returns at once with no arguments); never `-A`, `-a`, `.`
   or `-u`.
4. **Gone and unnamed paths are passed over and counted**
   (`Listed { gone, unnamed }`). Staging: a path neither in the work tree
   nor in the index, or a listed file that is now a folder, is gone; a
   folder is kept only as a submodule the index holds, or as git listed
   one (`dir/`, a nested repository) while it is still a repository's top
   (`rev-parse --is-inside-work-tree --show-cdup` there says `true` and
   nothing more), so a nested repository whose `.git` went since the read
   never stages files nobody saw listed. Each gone path is a newline after
   a marker carrying a nonce: what a login shell prints before the script
   is never counted. A path the read couldn't name (its name isn't UTF-8,
   so the crate holds it with U+FFFD) is unnamed: it is not sent, and not
   counted as gone. The read tells the two apart as it parses (a set of
   the names it held lossily), so a UTF-8 name with a U+FFFD of its own is
   named, staged and discarded like any other. Unstaging passes over what
   git no longer has, as `git reset` does, and counts nothing as gone
   (T5q.2-2).
5. **Every not-staged file a read lists has its work-tree facts**, taken
   before any diff is and placed before every diff in the output: its kind
   (regular, executable, symlink, folder, other, gone) and, in
   Uncommitted, its id: the blob id of its bytes as they are, no filters
   (T5q.2-1), or a symlink's of its target. Its index entry comes from the
   status (`File::index`: mode and id). New files past the first 200
   included.
6. **Big files are never hashed by a read** (T5q.2-4): a file over 64 MiB
   (`ID_FILE_LIMIT`), or one that would take the read's hashing past
   1 GiB in all (`ID_READ_BUDGET`), gets no id (`WorkTree::TooBig`) and no
   Discard. Sizes come from one `stat` per batch, never from reading.
7. **A discard is offered only where it is checked.**
   `Changes::discard_file` and `Changes::discard_hunk` return the
   `Discard` or why not (`NotOffered`); a `Discard` can't be made any other
   way, and a `Changes` is read only through its accessors (nothing outside
   the crate builds or changes one), so a discard always carries one read's
   facts, never two reads' mixed. Not offered: any compare but
   Uncommitted, a path not in Not staged, a conflict, a submodule, a nested
   repository, an intent-to-add entry, a rename or copy in Not staged, a
   name that isn't UTF-8, a file not read whole (the read was cut and its
   diff isn't whole), a file too big to check, one whose facts the read
   couldn't take, anything but a file or symlink (a tracked file's path
   that is a folder now is `NotAFile`); a hunk of anything but a
   modified regular text file, a hunk past the file's last, a hunk whose
   patch is over 1 MiB.
8. **A discard makes the work tree match the index and never writes the
   index** (Q7), **and a write that fails never leaves a half-written
   file.** The index's copy is written first into a folder beside the file
   (`checkout-index --prefix=<folder>/`, no `-f`, no `-u`), then linked into
   place with `ln`, which never replaces a file that is there. Discard
   changes (content, mode, binary, symlink, type): the index's copy
   written beside it, the file set aside, checked, the new copy linked in,
   the set-aside copy removed. Delete file: set aside, checked, removed,
   then each folder it leaves empty, never the top. Restore file: the
   index's copy written beside it and linked in (refused if a file
   appeared). Discard hunk: a hard link to the file kept, the patch applied
   in reverse to the work tree alone (`git apply -R`), the kept link
   checked, then removed; a failed apply that replaced the file puts the
   kept one back. A copy is put back by a link too, never over a file: one
   that can't go back is kept, and the answer names it
   (`NotDiscarded::Kept { copy, why }`). A partially staged file keeps its
   staged part.
9. **Changed since the read: refused, nothing lost** (Q8). The script
   checks, before writing: the index entry's mode and id are the read's
   (or there is none, for a new file; "none" from `git ls-files -s`), the
   work-tree kind (with its exec bit) and id are the read's, and, where the
   read carried the file's diff, the diff's own ids (index blob =
   `FileDiff::old_id`, work-tree hash as git would store it = `new_id`), as
   `Write::Hunk` checks them. A diff of a mode only has no ids: then the
   work tree's hash as git would store it must be the index entry's id, as
   the diff showed it. Otherwise it exits 5 and the answer is the typed
   `NotDiscarded::Changed`; anything moved aside is put back.
10. **One git, one rule** (Q9). The read and every write run the git the
    login shell finds, through `Exec`, with the same prelude. The shell
    functions that take a file's kind and id are written once and used by
    the read and by the check; the diff-id check once, by `Write::Hunk` and
    the discard. Git's apply cleans, patches and smudges the whole file,
    so a hunk is discarded only from a file those give back byte for byte:
    before it writes, the script stores the file as git would
    (`hash-object -w --path`) and smudges that back (`cat-file --filters`);
    when that isn't the file, the answer is `NotDiscarded::NotRoundTrip`
    and nothing is written, so `text=auto` or `core.autocrlf` on a file of
    other line endings, or a clean filter that loses bytes, never changes a
    line outside the hunk. The read can't refuse these up front: a file's
    raw id differing from its diff's `new_id` doesn't mean it fails (a CRLF
    file under `core.autocrlf=true` round-trips), and the same ids don't
    mean it passes (an LF file under it doesn't).
11. **Owner only** (Q10): every one is an `Exec`. **No `yori` command**
    (Q12).

## State

Nothing persists. Each party holds:

- **The client crate**: nothing between calls. A read's `Changes` carries:
  each status `File`'s index entry (`File::index: Option<IndexEntry>`,
  from porcelain v2's `mI` and `hI`; `None` for a new or unmerged file);
  each not-staged path's work-tree facts (`Changes::work_ids()`); the
  names it held lossily (private, behind `Changes::names_exactly`); and on
  each `FileDiff` whether its patch
  came whole (`FileDiff::whole`: false for the one the cut ended in, and
  for a new file listed with no content). A `Discard` holds the path, its
  kind, the facts it must still find and a hunk's patch (at most 1 MiB).
- **The repository's machine**: the repository, which git writes. A read
  keeps one small temporary file (`mktemp`) for its hashing budget across
  batches, removed when the read's shell exits (left behind only if it is
  killed outright). A discard keeps a set-aside copy or a hard link,
  `.yori-discard-<nonce>` in the file's own folder, and the index's copy in
  a folder `.yori-discard-<nonce>.new/` beside it, for the milliseconds of
  its write. A list write's marker carries a nonce too (`ListWrite` holds
  it).
- **The daemon**: the exec, as any exec.

## Messages

No protocol message is added or changed. `Exec`'s bounds hold: argv and env
at most 256 KiB, stdin at most 1 MiB, each output stream 1 MiB (cut, said).

**The read.** `git status` runs with `-uno`; new files are listed by a
section `listed`, one per `xargs` batch of `git ls-files -z --others
--exclude-standard`, in every compare. In Uncommitted, sections `work`
over `git diff --no-renames --name-only -z` come first, then `listed`.
All come after `facts`, before every diff. A batch's body: its paths, each
ended by NUL; one letter per path, ended by NUL (`f` regular, `x`
executable, `l` symlink, `-` gone, `d` folder, `?` other, `B` too big, `u`
its size or mode couldn't be read); in Uncommitted, the `f` and `x` files'
ids one per line in order (one `hash-object --no-filters` run per inner
batch), a line `.`, each symlink's id one per line (`x` where it failed).
Each path is classified once. The parser takes ids only when the counts
match; a short count (a file went mid-read) leaves that batch's files
`Unchecked`. A `listed` path that was gone is left out of the list. The
markers carry the read's nonce. The read's output grows by about 42 bytes
per new file (each path is still in the output once).

**The writes.** Each one exec, with a 60 s timeout (`WRITE_TIMEOUT`):

| Call | Script | Answer |
|---|---|---|
| `stage_list(paths)` | the marker, then the list on input; per batch, paths present go on, a folder only as promise 4, the missing ones kept if the index has them (one `ls-files --error-unmatch` for the batch, then one per path only if that fails); `git add --` on what is kept | `Listed { gone, unnamed }`, or git's reason |
| `unstage_list(paths)` | the list on input to `git reset -q --` | `Listed { gone: 0, unnamed }`, or git's reason |
| `Discard` | the checks (promise 9), then its write (promise 8); a hunk's patch on input | `Ok(())`; `NotDiscarded::Changed` (exit 5), `NotRoundTrip` (exit 12) or `Kept { copy, why }` (exit 11, the copy's name the output's last, after a NUL); or git's reason |

**The client crate's API** (`yori_client::git::changes`, the main names
also at `yori_client::git`):

- `Changes::stage_list(Vec<String>) -> ListWrite`,
  `Changes::unstage_list(Vec<String>) -> ListWrite`; `ListWrite::list() ->
  List` (`Stage`, `Unstage`) and `ListWrite::paths() -> &[String]` (the
  paths it sends: those the read named exactly); `list_fits(&[String])
  -> bool`, `Listed { gone: usize, unnamed: usize }`;
  `Client::git_write_list(root, &ListWrite) -> Result<Listed, Error>`.
  Stage all sends the Not staged list's paths (conflicts are already
  apart); Unstage all the Staged list's, a rename's both names.
- `Changes::discard_file(path) -> Result<Discard, NotOffered>`,
  `Changes::discard_hunk(path, hunk) -> Result<Discard, NotOffered>`;
  `Discard::kind() -> DiscardKind` (`Changes`, `Delete`, `Restore`,
  `Hunk`: the glossary's four labels), `Discard::path()`;
  `Client::git_discard(root, &Discard) -> Result<Result<(), NotDiscarded>,
  Error>`: the outer `Err` is the machine's or git's failure (nothing of
  the file lost); the inner `NotDiscarded::Changed` (nothing written),
  `NotRoundTrip` (nothing written: "its line endings or filter don't give
  its bytes back: discard the whole file") or `Kept { copy, why }` (the
  write failed after the set-aside; "… was kept as <copy>").
- `NotOffered`: `NotUncommitted`, `NotListed`, `Conflict`, `Submodule`,
  `NestedRepository`, `IntentToAdd`, `Renamed`, `NotUtf8`, `NotReadWhole`,
  `TooBig`, `NotChecked`, `NotAFile`, `NotModified`, `NoSuchHunk`,
  `HunkTooBig`. The app words each.
- New fields `File::index`, `FileDiff::whole` (`IndexEntry`), and
  `Changes::work_ids()` (`WorkTree`), `Changes::names_exactly(path)`.
  `Changes`' fields are now read through accessors of the same names
  (`status()`, `compare()`, `staged()`, `unstaged()`, `base()`,
  `branch()`, `facts()`, `conflicts()`, `cut()`). Code that builds a
  `File` or `FileDiff` field by field, or reads `Changes`' fields, changes
  with the release that carries these. A test builds a read from
  `Changes::default()` with setters behind the `test-hooks` feature only:
  `status_mut()`, `compare_mut()`, `staged_mut()`, `unstaged_mut()`,
  `base_mut()`, `branch_mut()`, `facts_mut()`, `conflicts_mut()`,
  `set_cut(bool)`, `work_ids_mut()`. Such a read takes every name as
  exact and holds together only what its test sets; a discard or list
  write made from it is the test's responsibility.

**An older peer.** Nothing to negotiate: an older daemon of major 1 runs
these execs. A server needs `checkout-index`, `apply -R`, `hash-object
--stdin` and `--path`, `ls-files -s`, and the shell's `stat` (GNU `-c` or
BSD `-f`; with neither, no ids and no Discard), `readlink`, `mktemp`,
`xargs -0`, `ln` (`-P` for a symlink), `cmp` and `test -ef`.

## Transitions

**Read** (one exec): status → `facts` → `work` (Uncommitted) → `listed` →
the diffs as today. Per batch: classify each path; one `stat` over the
regular ones for size and mode; mark `B` past the limit or the budget, the
rest add to the budget; print; hash.

**Stage / unstage a list**: `list_fits` and not empty → the script per
batch as in Messages → each `git add` (`git reset`) writes the index
whole, under its lock.

**Discard** (`p` the path, `a` its set-aside name in the same folder):

| Kind | Steps (any failed check: exit 5, nothing lost) |
|---|---|
| Restore file | index entry is the read's; `p` absent; diff ids; `checkout-index --prefix=t/ -- p`; `ln t/p p` (a file that appeared: exit 5); `rm -r t` |
| Discard changes | index entry; `checkout-index --prefix=t/ -- p` (failing: nothing touched); `mv p a` (one rename); `a`'s kind, id and diff ids are the read's, else put back; `ln t/p p`, else (a file appeared at `p`) `a` kept, named; `rm -r t`; `rm a` |
| Delete file | no index entry; `mv p a`; `a` checked, else put back; `rm a`; `rmdir` each emptied parent (`${d%/*}`, never the top) |
| Discard hunk | index entry; `p`'s kind, id, diff ids; the round trip (`hash-object -w --path`, `cat-file --filters`, `cmp`), else exit 12; `ln p a`; `git apply -R` (writes a new file; `a` keeps the old one), failing: `p` put back from `a` unless it is still `a`; `a` checked, else `p` removed and put back; `rm a` |

Putting back is `ln a p` then `rm a`: never over a file at `p`. When it
fails, `a` stays, and the script prints a NUL and `a`'s name and exits 11.

The script never captures a path or a link's target in `$(...)`: a target
goes from `readlink` through a pipe that drops only the newline `readlink`
adds, into `hash-object --stdin`; a folder is `${p%/*}`, not `dirname`;
every path is `./`-prefixed or after `--`. "Gone" is `! -e && ! -L`.

## How it fails

- **The exec is stopped midway** (connection, timeout, daemon going): the
  checks write nothing. Stopped after `mv p a`, the set-aside copy stays,
  in the file's folder, and the next read lists it as a new file
  (`.yori-discard-…`); the person deletes or renames it back. Stopped after
  the hunk's `ln`, the extra link stays the same way, and stopped with the
  index's copy written beside the file, its folder does
  (`.yori-discard-….new/`).
- **A write fails** (disk full, a quota, a size limit, a file appearing at
  the path): the index's copy is written beside the file before the file
  is touched, so a failed write leaves the file as it was and says git's
  or the shell's reason. A failed hunk apply that replaced the file puts
  the kept link back. A file appearing at the path before the new copy or
  the put-back is linked in is never written over: the person's copy is
  kept and named (`Kept`), never reported as "changed, nothing written". Stopped between `rm`
  and the `rmdir`s, an empty folder stays. A list write stopped between
  batches leaves the earlier batches done; each batch is one atomic git
  write. The next read shows which.
- **A batch fails** (the index lock held, a file unreadable): `xargs`
  stops at it (exit 255 from the batch) and the write says git's reason;
  earlier batches are staged. One git for the whole list would need
  `--pathspec-from-file`, which Q5 turned down.
- **Written to between check and write**: Discard changes and Delete file
  move the file first and check what was moved, so a write to the path
  after the move lands in a new file that is kept; a write through a
  handle opened before is caught by the second check and the copy is put
  back. A hunk's kept link catches a write to the old file. Left: a write
  through a handle opened before the move, in the microseconds between the
  set-aside's check and its removal.
- **Changed between the facts and the diff** (inside the read): checks
  against both catch it, unless the file went back exactly. A diff of a
  mode only carries no ids, so the content is held to the index entry's
  id: facts taken of an edit, a mode-only diff taken once the content was
  back, then the edit again, is refused.
- **A second device discards the same file**: the second finds it moved,
  gone or as the index has it, and gets `Changed`.
- **Hostile names and contents**: paths are arguments or NUL-ended input,
  `./`-prefixed or after `--`, literal pathspecs; a name beginning `-`,
  holding a newline, `*` or `:(top)` names that file. A symlink is never
  followed: its id is its target's text, `mv`, `rm` and `ln` act on the
  link, git's checkout won't write through a symlinked folder. Content
  can't forge a section (the nonce; a name can't hold a NUL). A process of
  the same user swapping folders under the script is outside the threat
  model.
- **Filters and line endings**: the read never runs a filter for an id
  (raw bytes); the diff check hashes as git would, as the diff did; a hunk
  goes through git's own apply, which cleans, patches and smudges the
  whole file, so it is refused (`NotRoundTrip`) unless that gives the
  file's bytes back. The round trip stores one blob (`hash-object -w`), as
  `git add` would; git's gc removes it if nothing uses it.
- **The read is cut**: files past the cut, and the hunks of the file the
  cut ended in, are not offered (`NotReadWhole`); the lists say they are
  partial, as today.
- **Too big**: a file over 64 MiB, or past the read's 1 GiB, is listed with
  `TooBig` and never hashed; the read stays inside its 10 s (measured:
  2.3 s per GiB from cache).
- **No `stat`, `mktemp` or hard links there**: no ids (`NotChecked`), so no
  Discard; a hunk discard on a file system without hard links says it
  couldn't keep a copy, and writes nothing; a whole-file discard there
  can't link its new copy in, and keeps the person's copy, named.
- **Restart, hand-over, disk failure**: no state of this task's own.

**The read's cost**, measured (git 2.53, dash; synthetic repositories):
5,000 new files with 100-byte names, the `listed` sections take 0.14 s
and add about 200 KiB; every new and not-staged file is read once more,
within the limits of promise 6.

## Questions for the owner

Decided 2026-12-11 (coordinator, on the owner's "we discussed enough");
recorded in the gate's Open during build as T5q.2-1 to T5q.2-4:

1. **T5q.2-1** The work-tree id is the bytes as they are, no filters.
2. **T5q.2-2** Stage all passes over a listed file gone since the read and
   says how many.
3. **T5q.2-3** An intent-to-add entry is not offered Discard.
4. **T5q.2-4** Content ids with a per-file limit (64 MiB, well under git's
   512 MiB big-file threshold) and a budget per read (1 GiB); over either,
   no id and no Discard. No stat-based id; no hashing at click time.

## Review

Reviewed 2026-12-11 by an independent reviewer for the coordinator. Found,
and changed here: the size limits (promise 6); the diff's own ids checked
too, and a per-file "carried whole" mark (promises 7, 9); the window
between check and write narrowed by moving aside, a hard link and
`checkout-index` without `-f` (promise 8); a typed list outcome, a typed
refusal and a reason for each discard not offered (API); the exec bit and
the index mode compared, "no entry" from `ls-files -s` (promise 9); the
script's quoting rules (Transitions); non-UTF-8 names and a file now a
folder (promise 4); a test for each promise.

The built branch was reviewed 2026-12-11 for the coordinator. Found, and
changed here: a hunk discard refused where the file's filters don't give
its bytes back (promise 10, the gate's Q9); the index's copy written
beside the file and linked into place, a copy put back by a link, and a
copy that can't go back kept and named (promise 8); a mode-only diff held
to the index entry's id (promise 9); a listed nested repository staged
only while it is still one, and gone marks counted only after a nonce
marker (promise 4); a tracked file now a folder is `NotAFile` (promise
7); `Changes` read through accessors, and a UTF-8 name's own U+FFFD told
apart from a lossy one at parse (promises 4, 7); the gate's rows for Q8
to Q10.
