# T5r.1 — Worktree discovery

[Gate M5r](../gates/M5r.md) · Built (2026-12-19)

## Promises

1. Apply [the machine settings](../worktree-search.md) before descending
   into a folder. Keep the shared folder and repository budgets, the device
   check, and the existing rules about symlinks and checkout boundaries.
2. Exclude a linked checkout before reading its details or measuring it.
   Check a requested removal against the same exclusions before Git and
   still require an exact path in a freshly checked list. Roots govern
   discovery alone. The machine owner requirement stays first.
3. Refresh links in known repositories on every ask. Skip Git facts for
   every main checkout and skip comparison setup for repositories with no
   visible links. Preserve innermost terminal placement and allow stale
   size entries to be forgotten when the last link disappears.

## State and messages

Parse the two arrays once alongside the network settings, within the
existing file limit. Paths use whole components below home. Reject empty
paths, NUL, absolute paths and parent traversal. Invalid settings in this
table disable discovery and report the reason through the usual warnings.
The machine keeps one immutable search policy. No protocol or app change.

Keep the effective home, roots and exclusions with the cached search in
state/worktrees.json. Use a cache only for the same policy. An old file
without a policy misses once. A restart with the same settings keeps the
existing immediate answer and background refresh. Search results are
written atomically as before. Sizes are requested only for visible paths.

## Transitions and failures

Walk from home, pruning branches outside the configured roots and their
ancestors before checking the filesystem. Overlapping roots share a walk.
Never follow a configured path directly past a mount, symlink or hidden
folder. Missing folders can be discovered on a subsequent refresh.

Filter links Git returns by path component before detail reads. Main
checkout paths still participate in matching running terminals. Keep
shared Git metadata available for visible links. The exclusions select
checkout paths, not individual files inside a visible worktree. They do
not sandbox Git or grant access. Keep the ownership, handover, generation,
command limits and disconnect behaviour of the existing requests.

Simultaneous first reads share the search. An unreadable cache or failed
write costs a search on restart. A second client or older peer sees the
same filtered list. A stale removal request for an excluded checkout fails
without changes. A downgrade returns to the older daemon's settings rules.

## Verification

Extend S-115 before implementing. Check excluded and nested paths, overrides,
cache changes across restarts, removal and linked paths outside roots with
real Git. Compare Git invocation counts before and after. Run the four
worktree scenarios and workspace checks.

## Review

Independent review on 2026-12-19 approved the design with three refinements.
Normalize dot to home. Ancestors traversed to reach a root are ineligible
for discovery. Main and excluded checkout paths remain boundaries for
terminal placement. Both removal paths must check the exact Git path,
with exclusions applied before a direct lookup.

## Results

S-115 failed on the original scanner because a linked worktree under
Desktop was visible. On macOS, Git reported a physical path for a home
reached through an alias. Resolving the home once makes the same rules
apply to both spellings. All four scenarios and 93 worktree and settings
tests passed on macOS and Linux.

Git tracing in the integration tests showed eight commands becoming one
for a repository without links, and 24 becoming 17 in the mixed case.
A Linux comparison used 70 temporary repositories with one empty commit
each and five linked worktrees. After the first search, the median of
five list requests fell from 522 ms to 93 ms. Both returned five links.
