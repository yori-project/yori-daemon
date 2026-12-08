# Gate M<n>: <milestone name>

Status: **Preparing** | **Grilling** | **Locked** (YYYY-MM-DD) | **Done** (YYYY-MM-DD)
Owner sign-off: <name>, <date>

See [../stage-gates.md](../stage-gates.md) for how gates work.

## Goal

One paragraph: what a person can do at the end of this stage that they
couldn't before.

## In scope

- Roadmap tasks: T<n>.1, T<n>.2, ...

## Explicitly out

- ...

## Questions

Number every question. Don't delete answered ones.

### Q1. <specific question>

- **Proposal:** ...
- **Alternatives:** A) ... (trade-off) B) ... (trade-off)
- **Owner's answer:** _(empty until answered)_
- **Proven by:** S-0xx

### Q2. ...

## Acceptance

The stage is done when all of these hold:

- [ ] Each task's design in `docs/designs/` reviewed before it was built
- [ ] Scenarios: S-..., S-... pass (`--json` report attached)
- [ ] Docs updated: ...
- [ ] Owner demo: <what the owner will see working>

## Open during build

Questions found while building. Each one blocks the work that depends on it.
The recommendation is the right option, never the built one
([../stage-gates.md](../stage-gates.md), "What a good recommendation
looks like"); what was built while waiting goes in its own column.

| # | Question | Options and recommendation | Built meanwhile | Raised by / date | Owner's answer |
|---|---|---|---|---|---|

## Changes to locked answers

| Q | Was | Now | Date | Why |
|---|---|---|---|---|
