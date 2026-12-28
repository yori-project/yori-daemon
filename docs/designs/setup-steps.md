# Design T10h.3: Setup steps

Gate: [M10h](../gates/M10h.md) (Q3, Q6, Q7, Q9–Q11) · Status: **Built** in the daemon (including the `command` step)

A **setup step** is one thing Yori may set up on a machine once its owner
agrees. Agents are the first. Glossary entries for "setup step" and
"needs setup" go in `docs/product.md` with this task.

The daemon saves what the owner wants, then makes the files match it. Every
answer, crash, retry and update goes through that one path.

## Promises

1. Nothing outside `YORI_HOME` changes for a step until an owner of the
   machine agreed to that step, and nothing a later revision adds changes
   until they agreed to that revision.
2. A yes stands: later releases keep what was agreed to up to date without
   asking. **Not now** stands, on every device, until the revision rises.
3. What a person took out, by **Undo** or by hand, isn't put back until
   they press **Set up** again.
4. Only values Yori writes are ever changed or sent. Nothing else in a
   settings file, which may hold secrets, leaves the machine.
5. A machine that was off or unreachable says `needs setup` when it is next
   connected. Nobody has to have remembered it.
6. A feature adds a step by adding one entry: no new message, state or
   screen.
7. Going back to a release without this is never blocked by it.

## A step

```text
id        "agents": stable, lower case, at most 32 bytes
revision  1, 2, …: raised only when the step does something not agreed to
title     at most 80 characters, English
line      what the person gains, at most 160 characters, English
asks      whether it may say `needs setup`, or is only offered in Settings
items     what it covers here now
parts     for an item, each thing it writes: name, file, and the revision
          that introduced it
```

An **item** is one thing covered, for `agents` one agent. A **part** is one
managed entry in one file: `server yori`, `server yori-browser`,
`instructions`, `session hook`, `tab title`. It is known by its item, its
name and its absolute file. For each part a step can say what is there
now, write it, and take it out.

A later revision that makes an existing part do something not agreed to
gives that part a second value, used only from that revision on. The value
written is always the one for the revision agreed to, so a yes to 1 never
brings in 2's.

The agent setup engine moves from the client crate to a crate of its own,
`yori-agent-setup`, used by the daemon: the client crate can't be a
dependency of the daemon.

### The `agents` step

An agent is an item when its program is found **or** its settings folder
exists. Where two agents share a folder (Gemini CLI and Antigravity), the
program must be found (M10g, Q5). If only the program is found, setup makes
the folder, 0700. The step applies only in the person's real home with every Yori folder at its
default (M10g, Q5); in a preview or scratch home it isn't listed.

| Agent | `yori`, `yori-browser` | Instructions | Session hook | Other |
|---|---|---|---|---|
| Claude Code | `.claude.json` | `CLAUDE.md` | `settings.json` | |
| Codex | `config.toml` | `AGENTS.md` | `hooks.json` | |
| Gemini CLI | `settings.json` | `GEMINI.md` | not supported by Yori yet | |
| Antigravity | `mcp_config.json` | `AGENTS.md` | `hooks.json` | tab title |
| OpenCode | to be checked | `AGENTS.md` | to be checked | |
| Every other agent in the app's catalog | to be checked | to be checked | to be checked | |

"To be checked" is settled against the real program before the task is
done (Q9). What an agent doesn't support is an item part with the reason
`unsupported`, which isn't a failure.

- **Server entries** run `YORI_HOME/bin/yori` by its absolute path (Q2). An
  entry with an older path, working or not, is brought to it.
- **Ownership** is M10g's: a server entry whose program is `yori` with the
  expected arguments; a hook whose program is `yori` with exactly
  `remember-chat`, of which only the command is ours, so a timeout or another
  event beside it stays; the marked instruction block. The tab title is ours
  only while it equals what we write, and is written only where there is
  none and `jq`, which it runs, is found. Anything else is `foreign`: left
  alone and said.

### The `command` step

Links `yori` for other terminal apps (Q3). `asks` is false: it is offered
in Settings only (Q3 as changed). It links into the
first writable folder under the person's home that is on their `PATH`; if
there is none, into `~/.local/bin`, and says which line to add. `yori
connect` today refuses a machine whose `~/.local/bin/yori` is a link. It
must accept one that leads to that home's own `bin/yori`, and replace it.

## State

`YORI_HOME/state/setup.state`, a new file kind `setup`, kept like the
other state files (`FILE_MAJOR`, unknown fields and steps carried through
a rewrite). For each step, at most 64:

| Field | Meaning |
|---|---|
| `agreed` | the highest revision agreed to, 0 for none |
| `declined` | the highest revision answered **Not now**, 0 for none |
| `pending` | the files may not match what is wanted yet, and why: `asked` or `refresh` |
| `change` | a number raised by every answer |
| `parts` | what Yori wrote: item, part, absolute file; and whether the person took it out |
| `removed_items` | items undone in the app |
| `failures` | item, part, reason, file, from the last try |
| `untold` | items added by themselves that no owner was told about |
| `caller` | the environment said by the one who asked for the pending work, until it is done |

`parts`, `removed_items`, `failures` and `untold` hold at most 256 each.

The kind is left out of the kinds a successor must read
(`successor::file_kinds`), so neither the look at the disk nor the check
refuses a release that can't read it. That release ignores the file, and
loses nothing but the keeping up to date. `versioning-files.md` gets this
as a named exception, with the test that every kind is declared, and a test
hands over to 0.2.1 with the file there.

What the app is told is worked out, never stored. The first that fits:

| Told | When |
|---|---|
| not listed | the step doesn't apply here |
| `working` | a worker is on it now, or it is queued |
| `needs setup` | it `asks`, and both `agreed` and `declined` are below its revision |
| `failed` | there are failures, or it is `pending`; a removal that failed too |
| `set up` | `agreed` isn't 0; with `more` when `agreed` is below the revision |
| `not now` | otherwise |

## Messages

Client major 1, capability `setup`, envelope block 660–709. All need an
owner of the machine, local or over the network; anyone else gets
`NotAllowed`.

| Message | Carries | Answer |
|---|---|---|
| `WatchSetup` (660) | nothing; sent again, it looks again | `SetupSteps` (660), then again at each change |
| `PlanSetup` (661) | step id; from a local caller, its environment as below | `SetupPlan` (661) |
| `AnswerSetup` (662) | a list of: step id, revision, and `set up`, `not now`, `remove`, `retry`, `undo` with items, or `told` with items; from a local caller, also its environment: its `PATH` and folder variables | `Done` once all are saved, together; the rest comes as `SetupSteps` |

- `SetupSteps`: for each step its id, revision, title, line, what is told,
  items (id, name) with each part's state, and `untold`.
- `SetupPlan`: the step's revision, and for each part its file and the exact
  text Yori writes, as it would stand in a file with nothing else in it.
  Nothing that is there now is sent. A part a yes would leave as it is comes
  apart, with its reason. `also` holds the parts a later look adds: those the
  login shell's environment alone has in a file the caller's doesn't, links
  followed. Empty when both name the same places, and when the login shell
  fails, as nobody knows then. At most 1 MiB in all, else an error.
- **Reasons** are values the app words (D27): `changed meanwhile`,
  `unreadable`, `not writable`, `has comments`, `foreign`, `unsupported`,
  `needs a program` (which), `add to path` (the line), `login shell`,
  `disk`, `other` (details in the daemon's log only).
- An answer to a revision that isn't the daemon's is refused with a new
  refusal, `StepChanged`, and an unknown step with `NotFound`; then none of
  the list is saved. So nobody agrees to something they weren't shown.

An older daemon lacks the capability: the client crate says the machine
must be updated first and sends nothing. An older app is told nothing.

`yori setup-agents` is a yes to `agents` through the same messages,
starting the daemon if needed; `--dry-run` is a plan and `--remove` a
removal. It asks for the step by its id and takes the revision from the plan,
so it needs no listing: that is worked out from the login shell alone, and may
not have an agent only the caller knows. It watches once its answer is kept.

As a local caller it sends its own `PATH` and the catalog's folder variables,
at most 32 KiB each; a longer one is refused. A network caller's are ignored.
**The environment is part of the request it came with.** An answer's is kept
with the work it asks for (`caller`), read under the same lock, and dropped
when that work is done, so no other answer, look or plan runs with it, and a
daemon that takes the work over uses the same. An answer that only joins work
already asked for (**retry** or **undo** during a set up) leaves that work's as
it is. A plan's is used for the plan alone.

An older `yori` still writes the files itself, which the next look finds.

## Transitions

**An answer** changes the wanted state in memory, is written to disk, and
only then gets `Done`:

| Answer | Wanted state |
|---|---|
| set up | `agreed` = revision; `pending`; `removed_items` and "taken out" cleared |
| not now | `declined` = revision. Nothing else: what was agreed to before is kept, and kept up to date |
| remove | `agreed` = 0, `declined` = revision, `pending` |
| retry | `pending`. Nothing else, so what was undone stays undone |
| undo | the items join `removed_items`; `pending` |
| told | those items leave `untold` |

Answers are never refused as busy. The latest for a step stands, whoever
gave it. After a downgrade, **set up** and **not now** never lower `agreed`
or `declined`, and parts this release doesn't know are kept in the list.

**The worker** is one for each machine, on a blocking thread. It takes each
step that is `pending`, and looks at each agreed step when the daemon
starts, and at each `WatchSetup` (one within a minute of the last look
waits until the minute is up). Steps not yet answered are looked at too,
only to say whether they apply and what they cover:

1. `agreed` is 0 and it is `pending`: take out every part Yori owns, by
   ownership, in the files listed in `parts` and in those the agents use
   now, by the caller's environment and by the login shell's alone, so entries
   of earlier releases and old folders go too. Each part
   leaves the list once it is gone from its file.
2. An item in `removed_items`: the same for that item.
3. Otherwise, for each part introduced at or below `agreed`:
   - written before and still there: bring it up to date;
   - written before and gone, the entry or its whole file: the person took it
     out. Remember that, and leave it out. If its agent's whole settings
     folder is gone, forget the part instead: the agent was uninstalled, and
     is a new one if it comes back. A file beside the folder, such as
     `~/.claude.json`, goes by the folder too. What the person had taken out
     before stays out. All of an agent's parts are looked at before any is
     written, since writing one makes the file or folder another is in;
   - the agent now uses another folder: write its parts there, unless the
     person took them out in the old one, and leave the old file as it is
     until a removal. This isn't announced;
   - never written: write it. If `pending` says `refresh`, add its item to
     `untold`.
4. Save parts, failures and `untold`. In the same save, and under the lock
   answers take, clear `pending` if every part was tried **and** `change`
   is what it was at the start. Otherwise begin again.

It also looks at `change` before each file, so a new answer takes effect at
once. A look that finds something to do saves `pending` as `refresh` first.
Watchers are told after each item.

A step never answered is never touched, even if an earlier release set
those agents up. It is asked about like any other, and a yes takes over
the entries it recognises.

**Finding agents** needs the person's own `PATH` and variables such as
`CLAUDE_CONFIG_DIR`, often set in files only an interactive shell reads. A
command line's own values go over the login shell's for its run, and are
enough if that fails; a later look that finds another folder follows the rule
above, and `yori setup-agents` says so beforehand (`also`). A daemon that command
starts isn't given the caller's folder variables, which it would otherwise take
for the login shell's until it ends.
The login shell is run as an interactive login shell, for at most 15 seconds.
Its last command writes the environment to a pipe on a descriptor of 64 or
more, which it opens by path: such a shell closes the low ones (bash those under
20), and start-up files print to them. If start-up files put another shell in
its place (`exec zsh`), that one reads its input, which holds one line: ask this
shell again, interactive. If the login shell fails, parts already written are
still kept up to date where they are, new agents wait for the next look, and a
**set up** says `login shell`. It is asked again after 10 seconds, doubling to an
hour, while an owner watches or something is agreed to; an answer or a watch
meanwhile is taken up at once.

## How it fails

- **Killed before the answer is saved:** nothing was agreed. After: it is
  `pending`, and the next daemon does it. Doing any of it twice changes
  nothing. Each file is replaced whole (M10g).
- **State file unreadable or newer:** left alone and reported, as every
  state file is. No step is listed and nothing is written: asking again
  could contradict an answer already given.
- **The work itself breaks off** (a mistake in a step): the step is never left
  `working`. It is `pending` and says `failed`.
- **Disk full:** saving an answer fails, and the app is told so. A file
  that can't be written is that part's failure. If the last save fails the
  step stays `pending`, says `failed` once the worker stops, and **Retry**
  or the next start does it again.
- **Network lost** after an answer: the work goes on, and `SetupSteps` says
  how it ended on reconnecting.
- **Two owners at once:** both answers are saved, the later stands, and
  both see it.
- **An agent writes its settings meanwhile:** seen before the replace. That
  file is tried once more, then fails with `changed meanwhile`.
- **Hostile member or stranger:** `NotAllowed`, before any file is looked
  at. A hostile **owner** can already run commands there.
- **An agent in a terminal** runs as the person and could edit these files
  anyway. This is no barrier to it, and isn't claimed as one.
- **Hand-over:** answers are refused with "restarting", the worker stops
  after the file it is on, and `pending` tells the next daemon. A login shell
  being asked is killed and waited for (2 s at most) before the exec, which ends
  the thread that would have ended it, and none is started meanwhile. If a restart
  in place fails, the daemon that carries on starts the worker again.
- **Rollback to a release without this:** the file is ignored and stays.
  Its `yori setup-agents` still works on the files.

Not covered: an agent installed while nobody watches is found at the next
start or watch. The app watches again when it notices one itself.

## Adding a step

1. Add its entry. Looking at, writing and taking out each part must be safe
   to repeat, and give each part the revision that introduces it.
2. Test it in a stand-in home, including taking it out.
3. Nothing else: the app shows the words it is sent. Translations are added
   in the app's next release.

This becomes the guide in `docs/agents.md` when the task is built.

## Tests

- Each row of both state tables; each transition killed at each write.
- Revision 2 arriving after a yes to 1: nothing of 2 written before it is
  answered, nor after **Not now**, while 1's parts are still updated.
- Undo of one item, killed half way: the other items are untouched. Undo of
  one, then **retry** for another: the first stays out.
- **Remove** arriving just before the worker's last save is carried out.
- `CLAUDE_CONFIG_DIR` changed, then remove: both folders are cleaned.
- `CLAUDE_CONFIG_DIR` said by the caller alone: the login shell's folder is
  named, set up too, and cleaned with the other, recorded or not.
- A restart in place while a login shell hangs: the shell ends first.
- A downgrade, an answer there, and an upgrade: nothing is asked twice.
- `yori connect` to a machine with the `command` step's link.
- One of two entries in a file deleted by hand stays deleted.
- Entries from M10g, answered yes, not now and remove.
- `CLAUDE_CONFIG_DIR` and an agent's `PATH` set only in `.zshrc`; a login
  shell that hangs, prints, fails, is slow, or is replaced by another: with
  every shell installed where the tests run.
- An agent installed and never run, with no settings folder.
- Secrets planted in each settings file, including inside our own entry,
  never appear in a plan.
- Owner, member, unknown step, `StepChanged`, older daemon; hand-over to
  0.2.1.
- Scenarios: a stand-in second step after an update; a machine offline
  during setup; two devices of one owner. The stand-in step is compiled in
  only with the test hooks the scenarios' builds already use.

## As built

Differs from the above where building showed a simpler way:

- What isn't a failure but how a person's own settings are (`has comments`,
  `foreign`, `needs a program`) is told and doesn't make the step `failed`.
- If the login shell fails, that look is left for the next one: nothing is
  refreshed without knowing where settings are. An answer waiting then says
  `failed`, and **Retry** or the next start does it.
- `yori setup-agents` finds programs on its own `PATH` and the login shell's
  together.
- The login shell's environment is now read on macOS too: ending its process
  group there answered "not permitted" once it had exited, which had failed
  every such read.

Not built yet: OpenCode's servers, and catalog agents not installed locally to verify against real binaries.

## Review

Round 1, independent reviewer, 2026-12-28: 5 blockers. A new revision could
be applied before it was agreed to; a second answer was refused as busy; an
interrupted undo removed every agent; the new file blocked a rollback; and
the app's part contradicted Q10. Also: a shell that skips `.zshrc`, agents
never run, parts too coarse, and plans that could leak. The state was
redesigned as above. The app side is fixed in the app's design.

Round 2, the same reviewer, 2026-12-28: 1 blocker here. A removal arriving
as the worker finished could be lost. Also: retry undid an undo, a changed
folder was undefined, a downgrade lowered answers, and the `command` step's
link would have stopped `yori connect`. All changed above. The agents table
still has rows to check against the real programs, which is part of the
task. `sharing-and-security.md` gets a row for setup when it is built.
