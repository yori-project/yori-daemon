# Gate M5q: Sharing, changes and pins

Status: **Locked** (2026-12-11)
Owner sign-off: the owner, 2026-12-11 (locked)

See [../stage-gates.md](../stage-gates.md) for how gates work.

## Goal

A terminal someone else is on is never ended from a client's stale picture of it: the daemon
ends it only when the people on it are the ones the person was asked about, and everyone on it
learns who ended it and who removed it. The client crate stages or unstages any number of
listed files in one change, and discards a file's or a hunk's not-staged changes, refusing when
the file changed since it was shown. A folder that isn't there is told as a fact, not words a
client matches. This is the daemon's part of M5q; the app's part (closing a watched pane asks,
the person card, the chat from the first join, Stage all and Discard, a pin's click showing its
files) is gate M5q in the app's repository, built on this part's published crates.

## In scope

- Roadmap tasks: T5q.1, the checked end, and who ended or removed a terminal (protocol
  addition, capability); T5q.2, the client crate's git writes: stage or unstage a list of paths,
  discard a file or a hunk (no protocol change); T5q.3, a structured "not there" reason on
  `ListFolder` and `ReadFile` refusals (protocol addition, capability).

## Explicitly out

- `yori code`: dropped by the owner on 2026-12-11.
- Keeping discarded changes for an undo: the owner rejected it (Q6).
- Git at the command line: `yori` gets no stage, unstage or discard (Q12).
- Closing a window or tab of a shared session closing those panes for every member (the
  structure is shared): not asked here.

## Questions

### Q1. Who decides, at the moment of ending, that only the people asked about are on a terminal?

Today a client works out "nobody else is on it" from its own copy of the listing, then sends an
unconditional `Kill`; someone who starts watching in between has their terminal ended with no
question, and nothing in the daemon refuses it.

- **Proposal:** the daemon (D27: facts only it knows, and races between clients).
  - A new request, `EndChecked { terminal, others }`: it ends the terminal only if everyone
    other than the caller's own person who watches or drives it now is among `others`. People
    are named as the listing names them: a member by key, the machine's owners as one person.
  - Anyone else on it: refused with a structured `Watched { people }` naming who is on it now,
    and nothing ends.
  - A close with nobody else seen sends it with `others` empty; a confirmed question sends the
    people it named.
  - A new message, not a field on `Kill`, so a daemon that doesn't know it can never take it for
    an unconditional end; used only where the daemon lists the capability `checked-end`.
  - Permissions as for `Kill`: an Owner ends any terminal, an Editor only those they started.
- **Alternatives:** A) The client's own check from its listing, as today: leaves the race, the
  client inference D27 rules out. B) An optional field on `Kill`: an older daemon ignores it and
  ends unconditionally, so a capability bug fails open. C) Refuse every end of a watched
  terminal without a `force` flag: not checked against what the person saw, so a newcomer is
  still ended under a "force" confirmed for someone else.
- **Owner's answer:** in: the checked end joins this release (owner, 2026-12-11).
- **Proven by:** S-141; proto round-trip tests.

### Q2. What happens between this release and an older peer of the same protocol major?

- **Proposal:** `Kill` is unchanged and still ends unconditionally. The client crate never sends
  `EndChecked` to a daemon that doesn't list `checked-end`, and says so to its caller, which
  decides what to do (the app's gate answers for the app). An older client never sends it and
  is served as today. `docs/protocol.md` says both.
- **Alternatives:** A) The client crate falls back to `Kill` by itself: hides from the app that
  the check didn't happen.
- **Owner's answer:** as proposed (owner, 2026-12-11: the rest as drafted).
- **Proven by:** the client crate's test that a daemon without the capability is never sent
  `EndChecked`.

### Q3. Do the people on a terminal learn who ended it and who removed it?

Today `Change::TerminalRemoved` carries no `by` (the session history's `TerminalRemoved` does),
and nothing says who ended a terminal (the history's `TerminalEnded` has no `by`).

- **Proposal:** yes, as additions: `ended_by` on a terminal's exited state (none when its program
  ended by itself), `by` on `Change::TerminalRemoved`, and `by` on the history's
  `TerminalEnded`. An older daemon sends none, and clients then say the terminal ended without
  a name.
- **Alternatives:** A) Nothing, as today: a watcher's pane just goes. B) Only the structure's
  note, with no "who".
- **Owner's answer:** in: who ended it joins the release with the checked end (owner,
  2026-12-11).
- **Proven by:** S-141; daemon tests for `ended_by` and both `by`s.

### Q4. Does `yori kill` change?

- **Proposal:** no. It is an explicit end from the command line and stays unconditional.
- **Alternatives:** A) `yori kill` refuses a watched terminal without `--force`.
- **Owner's answer:** as proposed (owner, 2026-12-11: the rest as drafted).
- **Proven by:** no new test (unchanged).

### Q5. How does the client crate stage or unstage a long list of files in one change?

Every git change in the app is one `Exec`; its arguments and environment are at most 256 KiB,
its input at most 1 MiB. Stage file is `git add --`, Unstage file `git reset -q --`.

- **Proposal:** one exec. The paths go on its input, NUL-separated, and `xargs -0` passes them to
  `git add --` or `git reset -q --`, which works with any git. A rename's both names are passed,
  as Unstage file does. A list past 1 MiB is refused before anything runs, saying so. The
  module's "there is no 'add everything'" note is reworded: it stages listed paths, never `-A`.
- **Alternatives:** A) `--pathspec-from-file` (git 2.26 and newer): refuses older servers' git.
  B) One write per file: hundreds of execs, stopping partway on a failure.
- **Owner's answer:** as proposed (owner, 2026-12-11: the rest as drafted).
- **Proven by:** a client crate test with 5,000 paths of 100 bytes each, over the argument limit,
  against a scratch repository.

### Q6. Does discarding need a protocol change, and is what it throws away kept?

The request said "It also needs a protocol change". That held only for an undo the daemon would
keep: the content outliving the app, the same for every device.

- **Proposal:** an undo, with no question: the daemon keeps what it throws away (7 days, at most
  1 GiB) and any of the owner's devices brings it back, through new requests (`Discard`,
  `UndoDiscard`) behind a capability `discard`.
- **Alternatives:** A) A confirmation every time, and the discard an `Exec` script like `Hunk`'s,
  with no protocol change. B) Both a question and an undo.
- **Owner's answer:** no undo, and so no protocol change: "This should just be using git
  commands [as editors commonly do] so no need to keep it". A discard is a git write through
  `Exec`, as staging is, built in the client crate like `Hunk`; the app asks first every time
  (the app's gate). The owner's "needs a protocol change" fell away with the undo (owner,
  2026-12-11).
- **Proven by:** the client crate tests of Q7 and Q8; the schema check shows no change for it.

### Q7. What does a discard write do, for each kind of file?

- **Proposal:** it makes the work tree match the index, never touching the index, so a file's
  staged part is kept:
  - **modified**, a mode change or binary: back to the index's content and mode;
  - **new** (untracked): deleted, with the folders it leaves empty, never the repository's top
    folder;
  - **deleted**: restored from the index;
  - **a symlink**: back to the index's target;
  - **a hunk** of a modified file: that hunk's patch applied in reverse to the work tree;
  - **a submodule's entry** or a **conflict**: refused (the app offers neither).
- **Alternatives:** A) Back to the last commit, index and work tree: throws away staged changes
  the person didn't see in that list.
- **Owner's answer:** as proposed (owner, 2026-12-11: the rest as drafted).
- **Proven by:** client crate tests, one file of each kind against a scratch repository, and a
  partially staged file whose staged hunk stays.

### Q8. How is a discard of a file changed since it was shown refused?

- **Proposal:** the script checks, just before it writes, that the index blob is `index_id` and
  the work-tree file hashes to `work_id` (as git would store it), as `Hunk` does, and refuses
  otherwise, changing nothing: "changed since it was read: read again". This applies to files as
  well as hunks. A file whose content the read didn't carry (a new file past the first 200, or
  a file past a cut read) has no ids and is discarded as it is.
- **Alternatives:** A) Check hunks only: a whole-file discard could throw away an agent's edit
  made after the diff was shown. B) Refuse files with no ids: they can't be discarded at all.
- **Owner's answer:** as proposed (owner, 2026-12-11: the rest as drafted).
- **Proven by:** a client crate test: the file is edited after the read, the discard is refused,
  and the file is unchanged.

### Q9. Which git does a discard run?

- **Proposal:** the git the changes view's reads use, run the way `Exec` runs it (through the
  login shell, with the same prelude), so the ids the view was given and the script's check
  come from one git and one config, clean and smudge filters and line endings included. Git's
  apply cleans, patches and smudges the whole file, so a hunk is discarded only from a file
  those give back byte for byte (its clean, then smudge, is the file); any other is refused,
  nothing written: its line endings or filter don't give its bytes back, and the whole file
  can be discarded instead.
- **Alternatives:** A) The `git` on the daemon's own `PATH`: where the login shell finds another
  git, the view's ids and the check can disagree.
- **Owner's answer:** as proposed (owner, 2026-12-11: the rest as drafted).
- **Proven by:** a client crate test with a clean/smudge filter and `core.autocrlf`, where
  discarding one hunk leaves the others byte-identical; and one each for `text=auto` on a CRLF
  file, `core.autocrlf` on an LF file and a clean filter that loses bytes, where the hunk's
  discard is refused and the file is unchanged.

### Q10. Who may discard, and what happens with an older daemon or a dropped connection?

- **Proposal:** as for every git change: `Exec`, which the daemon allows an Owner of the machine
  only, from the connection's grant; a member's is refused and nothing changes, and driving a
  terminal there grants nothing. An older daemon of the same major needs nothing new, since it
  is an exec. A dropped connection ends the exec as any exec ends; the script is one git
  command, so the file is either as it was or discarded, and the next read shows which.
- **Alternatives:** A) A session's Owner who drives a terminal in that folder too: git is
  machine-wide, so a session role shouldn't reach into a repository's files.
- **Owner's answer:** as proposed (owner, 2026-12-11: the rest as drafted).
- **Proven by:** the existing daemon tests that a member's `Exec` is refused.

### Q11. Should "missing" become a fact the daemon tells?

Today a client marks a pin "missing" by reading the daemon's error words ("no such file", "not
found", …), because a refusal carries only a message: a client inference, wrong for any wording
the match misses.

- **Proposal:** yes: a `ListFolder` and `ReadFile` refusal carries a structured reason (the path
  isn't there), behind a capability, in its own task. An older daemon of the same major sends
  words only, and a client then shows them and marks nothing missing, since it doesn't guess;
  an older client ignores the reason and shows the words.
- **Alternatives:** A) Leave the word match: breaks D27. B) Fold it into the app's pin task:
  the click itself needs no protocol change.
- **Owner's answer:** in: the daemon says "missing" (owner, 2026-12-11).
- **Proven by:** a client crate contract test of the structured reason; the app's pin scenario
  sees "missing" from it.

### Q12. Does `yori` get stage, unstage or discard?

- **Proposal:** no. At the command line a person uses git itself, and `yori` has no git commands
  today.
- **Alternatives:** A) `yori` commands for them: more surface for a rare need.
- **Owner's answer:** as proposed (owner, 2026-12-11: the rest as drafted).
- **Proven by:** nothing to build.

## Acceptance

The stage is done when all of these hold:

- [ ] Each task's design in `docs/designs/` reviewed before it was built
- [ ] Scenarios: S-141 passes (`--json` report attached)
- [ ] Client crate tests: the list write over the argument limit (Q5); a discard of each kind,
  a stale file refused, a filtered file (Q7 to Q9); the not-there reason's contract (Q11)
- [ ] The schema check passes: additive in major 1, `checked-end` and T5q.3's capability
  registered in `crates/proto/capabilities.toml`
- [ ] Released as crates (`yori-proto`, `yori-client`) before the app's tasks that use them
- [ ] `just check` clean
- [ ] Docs updated: `docs/protocol.md` (`EndChecked`, `Watched`, `ended_by`, both `by`s, the
  not-there reason, both capabilities, what an older peer does); `docs/product.md` (Exited,
  Discard, Stage all, Person card, Pin) and `docs/engineering/scenarios.md` (S-141), this commit
- [ ] Owner demo: in the app's demo (gate M5q in the app's repository), ending a pane someone
  watches is checked by the daemon and the watcher is told who ended it; Stage all, Unstage all
  and a discard run as git; a missing pin is marked from the daemon's reason

## Open during build

Questions found while building. Each one blocks the work that depends on it.
The recommendation is the right option, never the built one
([../stage-gates.md](../stage-gates.md), "What a good recommendation
looks like"); what was built while waiting goes in its own column.

| # | Question | Options and recommendation | Built meanwhile | Raised by / date | Owner's answer |
|---|---|---|---|---|---|
| T5q.3-1 | Is a file where the folder was, or a file on the way (`ENOTDIR`), "not there"? | Only `ENOENT` is "not there"; the rest stays the daemon's words, so such a pin isn't marked missing. | nothing | T5q.3's design review, 2026-12-11 | Words, not "missing": `ENOENT` only (coordinator, on the owner's "we discussed enough", 2026-12-11). |
| T5q.3-2 | `yori-proto`'s `Refusal` and `yori-client`'s `Error` each gain a case ("not there"; T5q.1's `Watched` too), which breaks a caller that matches every case: which version do the crates go out as? | Recommended: 0.2.0, what semver promises anyone taking the published crates by range. Or: the next patch, 0.1.4, as for 0.1.2 and 0.1.3 (M9d rows 4 and 30). | the capability registered with 0.1.4. If the version is 0.2.0, these move together: `crates/proto/golden/0.1.4/` (its `client-m1/daemon/Refused.bin`), `capabilities.toml`'s releases for `not-there` and `checked-end` (then `just protos`, which carries them into the generated constants the tests and the daemon's words read), the golden test's list of the major's releases (`RELEASES`, `m1/tests/messages.rs`) and `docs/protocol.md`'s capability lines | T5q.3's design, 2026-12-11 | The owner's, at tagging. |
| T5q.3-3 | The app's pin task must learn, as a fact, when a client's connection to its machine's daemon is lost and made again, this machine's own included (whose state stays local). | The client crate tells it for every client, from its own reconnects (`Client::connection()`); no protocol change. | nothing | the coordinator, for T5q.8, 2026-12-11 | As proposed (coordinator, on the owner's "we discussed enough", 2026-12-11). |
| T5q.2-1 | A discard's work-tree id: the file's bytes as they are, or as git would store them (Q8's words)? | **The bytes as they are** (no filters): the id is only compared with itself; a filter run by every read is a cost and a side effect; a change only in line endings is caught. A) As git would store it: every changed file's clean filter runs again on each read. | Nothing | T5q.2 builder, 2026-12-11 | As recommended (coordinator, on the owner's "we discussed enough", 2026-12-11) |
| T5q.2-2 | Stage all with a listed file gone since the read? | **Pass it over, stage the rest, say how many** (the app gate's answer). A) Refuse the whole list: the input would hold it twice, halving the 1 MiB bound. B) Let git refuse: that batch stages nothing, the others do. | Nothing | T5q.2 builder, 2026-12-11 | As recommended (coordinator, on the owner's "we discussed enough", 2026-12-11) |
| T5q.2-3 | An intent-to-add file (`git add -N`) in Not staged: Discard? | **Not offered**: not one of Q7's kinds; unstaged, it becomes a new file, which is. A) Delete it and leave the index's entry. | Nothing | T5q.2 builder, 2026-12-11 | As recommended (coordinator, on the owner's "we discussed enough", 2026-12-11) |
| T5q.2-4 | Reading large files for the ids: a read can pass its 10 s hashing big new files. | **A) Content ids with a per-file limit (64 MiB, well under git's 512 MiB big-file threshold) and a budget per read (1 GiB, by measurement); over either, no id and no Discard, with its reason; sizes read cheaply in the script.** No stat-based id; no hashing at click time. | Nothing | Design review, 2026-12-11 | A (coordinator, on the owner's "we discussed enough", 2026-12-11) |
| T5q.1-1 | a `Remove` that takes a session's last terminal is told today as `SessionRemoved` alone, so its `by` reaches nobody (the usual one-terminal case). | 1) Tell `TerminalRemoved { by }`, then `SessionRemoved`. 2) `by` on `SessionRemoved` too. 3) Nothing there. **Recommended: 1**: a terminal was removed by someone and the session went with it; one change means one thing. | nothing | T5q.1 design, 2026-12-11 | Coordinator on the owner's "we discussed enough", 2026-12-11: as recommended. |
| T5q.1-2 | "a member by key": the listing names members by their key's 8-byte fingerprint and carries no key. | 1) `others` and `Watched` name members by that fingerprint. 2) Add the 32-byte key to `MemberInfo` and name them by it. **Recommended: 1**: how the listing and the person card name them; only a collision ground on purpose (2^64 work) counts as someone else, and that only skips asking about the grinder's own watching. | nothing | T5q.1 design, 2026-12-11 | Coordinator on the owner's "we discussed enough", 2026-12-11: as recommended. |
| T5q.1-3 | what `Watched` calls the machine's owners, one person whose connections each have a name. | 1) This machine's name, as `Key` says it. 2) The name of one of their watching connections. **Recommended: 1**: one person, one name, whichever of their windows watch. | nothing | T5q.1 design, 2026-12-11 | Coordinator on the owner's "we discussed enough", 2026-12-11: as recommended. |
| T5q.1-4 | helpers the daemon ends because their parent's program ended: are they listed as ended by someone? | 1) By whoever ended the parent (none when it ended by itself). 2) None. **Recommended: 1**: that person's end ended them, as removing a parent already names its remover on its helpers' removals. | nothing | T5q.1 design, 2026-12-11 | Coordinator on the owner's "we discussed enough", 2026-12-11: as recommended. |
| T5q.1-5 | the history's words for `TerminalEnded` with `by` (app's history tab and `yori history`). | "alice ended api/2 (exit 129)", or "alice ended api/2" for a signal; without `by`, as today. **Recommended:** these, after "alice removed api/2". | nothing | T5q.1 design, 2026-12-11 | Coordinator on the owner's "we discussed enough", 2026-12-11: as recommended. |

## Changes to locked answers

| Q | Was | Now | Date | Why |
|---|---|---|---|---|
| Q1 | Everyone other than the caller's own person who watches or drives it is among `others`; the machine's owners one person. | Everyone on it but the caller's own connection: another person is one entry (the owners one, a member by key); each of the caller's own other connections is an entry of its own, named by its connection (the listing's member id), never by its device. | 2026-12-11 | The owner's answer to the app gate's Q2, "your other devices count" (2026-12-11): closing a pane your laptop watches asks too, so the daemon counts your other connections. |
| Q8 | A file whose content the read didn't carry (a new file past the first 200, or a file past a cut read) has no ids and is discarded as it is. | The read gives every listed file its work-tree hash (no content), so every discard is checked against what was listed; a file whose hash the read didn't get (past a cut read) is not offered Discard. | 2026-12-11 | Answered when an undo kept what a discard threw away; with no undo (Q6) an unchecked discard could throw away work nobody saw. The owner took the recommendation ("you may work on implementation, we discussed enough"). |
| Q9 | A discarded hunk in a filtered file is written back in its work-tree form. | A hunk is discarded only from a file git's filters give back byte for byte (its clean, then smudge, is the file); any other hunk discard is refused, nothing written ("its line endings or filter don't give its bytes back: discard the whole file"). | 2026-12-11 | Git's apply rewrites the whole file through the filters: `text=auto` or `core.autocrlf` on a file with other line endings, or a clean filter that loses bytes, would change lines outside the hunk that the person never saw. Found in the branch review (coordinator). |
| Q10 | A dropped connection ends the exec as any exec ends; the script is one git command, so the file is either as it was or discarded. | A discard keeps a set-aside copy or a hard link of the file, and writes the index's copy in a folder beside it first, while it works: an exec stopped midway can leave them (`.yori-discard-…`, in the file's folder), and the next read lists them as new files; nothing of the file is lost. A write that fails after the set-aside, its copy unable to go back, says so and names the copy. | 2026-12-11 | Checking the file the moment before it is written (Q8) needs it set aside or linked; one git command can't do that. Found in the branch review (coordinator). |
