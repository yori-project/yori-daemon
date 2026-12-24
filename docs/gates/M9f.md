# Gate M9f: A usage ID for each machine

Status: **Locked** (2026-12-23)
Owner sign-off: _(at the end of the stage)_

See [../stage-gates.md](../stage-gates.md) for how gates work.

## Goal

The app's anonymous usage counts can count a machine once, however many of
its owner's installs report it. Usage reporting is on until the user turns
it off in the app (owner, 2026-12-23).

## In scope

- T9f.3 The usage ID: made, kept and told to the machine's owners.
- T9f.4 The system: which of macOS, Linux and Windows the daemon was built
  for, told with the ID (owner, 2026-12-24).

## Explicitly out

- Any report from the daemon or the command line. The daemon contacts no
  new host: only the app reports.
- Session counts: clients already have the session list.

## Questions

### Q1. What is the ID, and where is it kept?

- **Proposal:** 128 random bits, made the first time an owner's client
  needs it and kept in the Yori home, so it survives restarts and updates.
  It is made from nothing else and used for nothing else. If its file is
  lost or damaged, a new one is made and the log says so.
- **Alternatives:** A hash of the device key: nothing to keep, but anyone
  who knows the key, a relay included, can work out the ID.
- **Owner's answer:** As proposed (2026-12-23).
- **Proven by:** a daemon test: the same ID after a restart, a new one
  after its file is damaged

### Q2. Who is told it?

- **Proposal:** Only connections that own the machine, as with the latest
  release. It is an addition within the protocol's major, behind a
  capability, so an older app ignores it and a newer app sees that an older
  daemon has none.
- **Alternatives:** Everyone connected: members would learn an ID that
  their app has no use for.
- **Owner's answer:** As proposed (2026-12-23).
- **Proven by:** a daemon test: an owner is told, a member isn't

## Acceptance

The stage is done when all of these hold:

- [ ] The task's design in `docs/designs/` reviewed before it was built
- [ ] The tests named above pass
- [ ] The schema check accepts the addition
- [ ] Docs updated: protocol.md, product.md's glossary,
      sharing-and-security.md
- [ ] Published before the app's part is built on it

## Open during build

| # | Question | Options and recommendation | Built meanwhile | Raised by / date | Owner's answer |
|---|---|---|---|---|---|

## Changes to locked answers

| Q | Was | Now | Date | Why |
|---|---|---|---|---|
