# The daemon's documentation

These docs are the source of truth for what Yori's daemon and its command
line are and how they are built. Agents working on them read them before
writing code and update them in the same change when behaviour changes.

## Reading order

| Doc | Read it when |
|---|---|
| [stage-gates.md](stage-gates.md) | Always: no stage is built until the owner has grilled and locked its gate in [gates/](gates/README.md) |
| [designs/](designs/README.md) | Before building a task: its design, written and reviewed first ([designs/TEMPLATE.md](designs/TEMPLATE.md)) |
| [product.md](product.md) | Always first: what Yori is, the vocabulary, what's in and out of scope |
| [architecture.md](architecture.md) | Before touching more than one crate, or adding a component |
| [protocol.md](protocol.md) | Changing anything that crosses the wire between a client and a daemon, or a daemon and its holders |
| [sharing-and-security.md](sharing-and-security.md) | Identity, invites, roles, pairing, the hosted service, the relay, and the threat model |
| [sessions.md](sessions.md) | Terminals, screens, persistence, recovery, remote exec and files |
| [agents.md](agents.md) | Coding-agent status, attention, orchestration |
| [command-line.md](command-line.md) | The client crate (`yori-client`) and the command line, command by command |
| [open-questions.md](open-questions.md) | Preparing a gate: unanswered questions, grouped by area |
| [roadmap.md](roadmap.md) | Picking up work: what the daemon still has to build |
| [decisions.md](decisions.md) | Why a technology or rule was chosen; add an entry when you make a lasting choice |
| [engineering/standards.md](engineering/standards.md) | Always, before writing code |
| [engineering/toolchain.md](engineering/toolchain.md) | Zig and the Ghostty pins |
| [engineering/schemas.md](engineering/schemas.md) | Changing a Protocol Buffers schema or a capability: where they are, the generated code, and what `just check` refuses |
| [engineering/testing.md](engineering/testing.md) | Always, before writing tests |
| [engineering/daemon-testing.md](engineering/daemon-testing.md) | Testing the daemon: its layers of tests, its interfaces for tests, and where and how its tests run |
| [engineering/scenarios.md](engineering/scenarios.md) | Validating your own work end to end: the scenario harness and the daemon's catalog |
| [engineering/releases.md](engineering/releases.md) | Making or checking a release |
| [agents/](agents/issue-tracker.md) | Agents: the issue tracker, its triage labels, and where the glossary and decisions are |

Each crate's own README says what it holds.

See [Worktree search](worktree-search.md) to configure the folders the daemon searches on each machine.

## Status words

Until a locked gate confirms them, all docs are proposals.

Each doc starts with a status line:

- **Draft**: direction agreed, details may change.
- **Agreed**: build to it; changes need a decision entry.
- **Built**: describes shipped behaviour; keep it true.
