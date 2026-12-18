# Gate M5r — Worktree discovery on each machine

Status: **Locked** (2026-12-19)

Owner approved both proposals on 2026-12-19.

## Goal

Owners can keep Yori out of personal folders and concentrate the search
on their projects. Opening the worktrees tab should spend Git reads on
worktrees the owner can see.

## In scope

T5r.1 covers the machine's settings, discovery, cache and reads. Keep the
existing ownership checks and limits. S-115, S-117, S-118 and S-121 cover
the list, removal, permissions and sizes.

## Explicitly out

No new protocol, desktop controls, changes to files in a checkout,
or scheduled searches.

## Questions

### Q1. Where should each machine search?

- **Proposal** — Search the home by default. Skip Desktop, Downloads,
  Photos, Pictures, Music, Movies, Videos and Library immediately below it.
  Keep Documents and matching names deeper in project folders. Allow each
  machine to choose its roots and exclusions in config.toml. Start with
  a fresh search after the settings change. Omit detail reads for main
  checkouts while keeping terminal placement and Git's worktree list current.
- **Alternatives** — Also skipping Documents can hide source trees.
  Searching Downloads can find unpacked projects at a cost in directory reads.
- **Owner's answer** — Use the proposal.
- **Proven by** — S-115 and tests for settings, search, cache and Git reads.

### Q2. What happens when Git names a linked worktree under an exclusion?

- **Proposal** — Leave it out of the list, measurements and cleanup. Keep
  other linked worktrees visible even outside the discovery roots.
- **Alternative** — Apply exclusions to discovery alone. This preserves
  every Git link but can still read and measure excluded folders.
- **Owner's answer** — Use the proposal.
- **Proven by** — A real repository with links inside and outside an exclusion.

## Acceptance

- [x] Independent design review before implementation.
- [x] The discovery and Git read tests and the four worktree scenarios pass.
- [x] The machine settings are documented with examples.
- [x] Demonstrate the new defaults, override and change in Git work.

## Open during build

No additional questions.

## Changes to locked answers

None.
