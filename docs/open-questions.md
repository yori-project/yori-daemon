# Open questions

Questions the owner hasn't answered yet. Each milestone's gate pulls in the
ones it needs (see stage-gates.md); once answered there, the answer moves
into the gate and the relevant doc, and the question is deleted from here.
Proposals are only proposals.

The app's questions (Extensibility, Keys, Screens and display) are in the
app's own list.

## Machines

- **Q-MACH-3.** Installing on a machine: what's shown before you confirm
  (exact commands, install path), where it installs (user-level, no sudo?),
  and how remote daemons are updated afterwards. *Settled for M4
  (built):* the plan names the steps, the commands run there, the paths and
  the binary with its size and hash, then asks; it installs into the user's
  home (`~/.local/bin/yori`, a user unit), never with sudo; `yori connect`
  again updates it with `yori restart` there. Signed release downloads
  replace the builds sent from here in M9.
