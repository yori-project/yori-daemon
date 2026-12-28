# Design T10h.1: `yori` on `PATH` in every Yori terminal

Gate: [M10h](../gates/M10h.md) (Q1, Q2) · Status: **Built**, not yet tried on Linux or with fish

## Promises

1. Whatever a terminal starts finds `yori`: a shell, a command, an agent
   from the menu, a helper. In zsh, bash and fish it is the one this home's
   daemon was installed as, before any other install's.
2. At a zsh, bash or fish prompt that holds after startup files that
   rebuild `PATH`. With integration off, or in another shell, `yori` is
   found unless a startup file throws `PATH` away, but another install's may
   come first: macOS's own profile puts the system's folders ahead.
3. Nothing outside `YORI_HOME` is written, and no other program of Yori's
   is put on `PATH`.
4. A terminal starts even when the link can't be made.
5. `yori update`, run through the link, updates the install, not the link.

## State

| What | Where | Written by | Forgotten |
|---|---|---|---|
| `YORI_HOME/bin/yori`, a symbolic link | a 0700 folder holding only that | the daemon, as it starts | with the home |
| `YORI_PROGRAMS`, the folder's absolute path | handed to the holder, and kept in the terminal's environment unless `YORI_SHELL_INTEGRATION=0` | the daemon, at spawn | with the terminal |

The link's target is the path the daemon was installed as, which it
already knows and carries across a restart in place (`--installed`). It is
resolved through links first: a daemon started by typing `yori` in a
terminal may have been started through this very link, and would otherwise
point it at itself. The target is never `YORI_HOME/builds/…`: that copy is
pruned, and `yori update` run from it would replace the copy.

## Messages

None. `YORI_PROGRAMS` goes in the environment a holder is already given,
so holders of earlier releases carry it unchanged.

## Transitions

1. **Daemon starts**, before it serves: resolve the installed path. If the
   link already says it, stop. Otherwise make the link under a temporary
   name in the folder and rename it over. A crash leaves the old link or
   the new. An update and a restart both start a daemon, so both come here.
2. **Terminal starts**: the daemon adds `YORI_PROGRAMS`. The holder puts
   that folder first on `PATH`, removing any other place it is in, after
   the environment is put together and before the program is looked up.
   With integration off it then removes `YORI_PROGRAMS`, so nothing later
   touches that person's `PATH`. This includes checked launches, whose
   environment comes from the login shell.
3. **Interactive shell reaches its first prompt**: the integration does
   the same again, once.
   - zsh: in the existing first-prompt hook, after `.zshrc` and `.zlogin`.
   - bash: in `init.bash`, after the login profile it sources.
   - fish: started with an `--init-command`, which fish runs after its own
     configuration. It is one line, so there is no file for it.

   Each uses `YORI_PROGRAMS`, so the folder is spelled the same way
   everywhere and appears once.
4. **A command goes through a login shell** (an exec, and the app's menu
   starts): the login profile runs after step 2. macOS's own profile keeps
   the folder but moves it behind the system's. So what the login shell
   is given with `-c` first puts the folder back, when `YORI_PROGRAMS` is
   set, with fish's own form for fish. The daemon's `login_command` does
   this. The app's repository does the same in its three forms (gate T10h.5
   there): an agent's start (`exec "$@"`), a command followed by a shell
   (`eval`), and a quick command, which is passed as an argument to `eval`
   rather than as the script itself.

## How it fails

- **Killed in step 1:** the next start repeats it. A temporary link is
  removed at the next start.
- **Disk full or folder not writable:** logged as the daemon starts;
  terminals start without it.
- **Installed `yori` moved or deleted** (the app dragged elsewhere): the
  link leads nowhere until a daemon starts from the new place. The shell
  then finds any later `yori` on `PATH`, as today.
- **App opened from the disk image or a quarantined download:** the link
  leads there while it runs, and is corrected at the next start.
- **Something else is at `bin/yori`:** a link is replaced; a file or
  folder is left alone and reported. A person put it there.
- **Two daemons:** one home has one daemon (its lock is taken first).
- **Hostile peer:** nothing here comes from the network. The folder is
  writable only by the person, who can already set their own `PATH`.
- **Older daemon after a rollback:** ignores the folder. The link still
  names the installed path, now the older `yori`.
- **Terminals already running** when Yori is updated: unchanged. A
  program's environment can't be changed from outside. New ones have it.

The shell that goes on after a command from the menu starts with the folder
on its `PATH`, but isn't an integrated shell, so a startup file that throws
`PATH` away wins there, as in promise 2.

Not covered: `sudo`, containers and `ssh` from a terminal, which start
their own environment; and a `.zshrc` that assigns `precmd_functions`
instead of adding to it, which removes the first-prompt hook, as it does
for prompt marks today. The starting environment still applies there, and
agents' settings name `yori` by its full path.

A visible change: in a preview or scratch home's terminal, plain `yori` is
now that home's. `docs/command-line.md` says so.

## Tests

- Unit: the link made, unchanged, corrected, replaced when it leads
  nowhere, started through itself, a file in its place, an unwritable home.
- A scenario on a machine with no `yori` on `PATH`, for zsh, bash, fish and
  `dash`, each with a startup file that resets `PATH`, one that prepends,
  and none; and with `YORI_SHELL_INTEGRATION=0`. It runs `yori ls` at a
  prompt, in a helper, in an exec and in each of the app's three starts. On macOS it
  uses the system's own `/etc/zprofile`.
- `yori update` through the link names the installed path.

## Questions for the owner

None.

## Review

Round 1, independent reviewer, 2026-12-28. Found that two of the app's
three ways of starting a command, and the shell that follows one, weren't
covered; that promise 1 was too strong for other shells on macOS; and that
integration turned off contradicted step 4. Round 2, same day: the fix for
that left those terminals with no `yori` at all. All changed above. The zsh and
bash behaviour was tried on macOS; fish and Linux are still to be tried.

Built, 2026-12-28, without the integrated follow-on shell first planned: it
would have changed those shells in more ways than this gate asks for.
