# Gates

A gate holds the owner's answers for one milestone of
[the roadmap](../roadmap.md), locked before any of it is built. How gates
work, and why nothing is built on an assumption, is
[stage-gates.md](../stage-gates.md). This repository's gates start here:
one file for each milestone it builds, named after the roadmap's
milestone (`M<n>.md`) and made from [TEMPLATE.md](TEMPLATE.md).

## Preparing one

1. Copy `TEMPLATE.md` to `M<n>.md`, status **Preparing**. Its goal says
   what a person can do at the end of the stage that they couldn't before;
   "In scope" lists the roadmap's tasks for it, "Explicitly out" what it
   leaves.
2. Number every question the stage raises in this repository: scope,
   behaviour, failure handling, technology, acceptance. Each has a
   proposal, its alternatives with their trade-offs, and the scenario or
   test that will prove the answer. No code is written in this step.
3. The owner grills it (status **Grilling**), and only the owner answers.
4. When every question has the owner's answer, the status becomes
   **Locked** with the date, and the docs the answers touch are updated in
   the same commit (`docs: lock M<n> gate`).

## While it is built

- Each task's design is in [designs/](../designs/README.md), reviewed
  before its code.
- A question the gate doesn't answer goes in its "Open during build"
  table, with its options, and to the owner; the work that depends on it
  stops until it is answered.
- Only the owner changes a locked answer, recorded in "Changes to locked
  answers" with the old answer, the new one, the date and why.
- At the end the owner sees a demo and the report against the gate's
  acceptance, and signs it off: status **Done**.

A gate is never deleted, and an answered question stays, so the gate
remains the record of what was asked and why it was answered so.

## A milestone across repositories

A milestone that changes more than one of Yori's repositories is in the
roadmap of each, and each has a gate for its own part here. What this
repository needs of another is a question its gate asks in words, answered
by the owner, and reached through what the other publishes, never through
its files.
