# Design T<n>.<k>: <task name>

Gate: [M<n>](../gates/M<n>.md) · Status: **Draft** | **Reviewed** (YYYY-MM-DD) | **Built**

Written before the task's first line of code, reviewed by someone who didn't
write it, and kept true as the task is built: a fix that needs a new
mechanism changes this file first (`docs/stage-gates.md`, step 4).
When the task is built, what users and other agents need moves into the
docs it describes, and this file stays as the record of why.

## Promises

Numbered, each one testable. What this task guarantees, taken from the gate's
answers and the threat model, and nothing the gate didn't ask for.

1. ...

## State

Every piece of state each party holds (daemon, client, app, relay, the
other machine), where it is kept (memory, which file, which format and
version), who writes it, and when it is forgotten. Say what bounds each one.

## Messages

Every message or call added or changed: who sends it, what it carries, what
the receiver may conclude from it, and what an older peer does with it.

## Transitions

How the state changes, step by step, for each thing that happens. A table
or a list of steps; mark each write that must reach the disk.

## How it fails

For each transition, what happens and which promise still holds, when:

- the process is killed at each write, and starts again;
- the network loses, delays, reorders or cuts what is sent;
- a second client, device or machine does the same thing at once;
- the peer is hostile (sends anything, in any order, as fast as it can);
- the disk fails a write, then recovers;
- the other end runs an older version;
- the machine hands over to a new daemon (sealed);
- anything specific to this task (a network change, a key change, a full
  queue, ...).

Say plainly what isn't covered and why.

## Questions for the owner

What this design needs that the gate doesn't answer, each with options and
a recommendation. Each goes to the gate's **Open during build** table too.

## Review

Who reviewed it, when, what they found, and what changed because of it.
