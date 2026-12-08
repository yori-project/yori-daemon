# Designs

A task's design is written before its first line of code, reviewed by
someone who didn't write it, and kept true while the task is built
([stage-gates.md](../stage-gates.md), step 4). A flaw found in a design
costs a paragraph; one found after it is built costs a round.

## Writing one

One file for each task, `<task>.md`, named in a few words for what the
task builds and made from [TEMPLATE.md](TEMPLATE.md). Its first lines name
the task, as the roadmap numbers it, and the locked gate it belongs to
(in [gates/](../gates/README.md)). It says:

- the promises the task makes, numbered and each testable, taken from the
  gate's answers and the threat model, and nothing the gate didn't ask for;
- every piece of state each party holds, where it is kept and what bounds
  it;
- every message added or changed, and what an older peer does with it;
- the transitions, step by step, and each write that must reach the disk;
- how it fails: a crash at each write, a restart, a network that loses or
  delays, a second client at once, a hostile peer, a disk that fails, an
  older version on the other end, and what isn't covered;
- what it needs that the gate doesn't answer, as questions for the owner.

## Review

An independent reviewer reads the design, not code, against the gate and
the threat model. What it needs that the gate doesn't answer goes to the
gate's "Open during build" table and to the owner before it is built.
Each round, what it found and what changed, is recorded at the end of
the design, and the status becomes **Reviewed** with the date.

## While it is built, and after

A fix that needs a new mechanism (a new state, format, message or rule)
changes the design first, and that change is reviewed before it is built.
When the task is built, what people and other agents need moves into the
docs it describes, its status becomes **Built**, and the design stays as
the record of why.
