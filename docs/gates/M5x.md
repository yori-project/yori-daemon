# Gate M5x: Window layout tools

Status: **Locked** (2026-12-31)

## Goal

An agent can find the layouts on its machine, read the authoring guide,
check a draft and ask the local Yori app to switch layouts.

## In scope

- **T5x.1** in the [roadmap](../roadmap.md) covers the command line,
  default MCP tools and managed agent instructions.

## Explicitly out

- Writing layouts on the agent's behalf, implementing the app's full
  validator a second time, forwarding to other machines or changing the
  daemon protocol.

## Questions

### Q1. What can an agent ask?

- **Proposal:** Share one implementation between `yori layout` and the
  four default tools of `yori mcp`. Offer list, guide and check as reads,
  switch as a display request. Keep the live caller check and the existing
  opt-in for orchestration. Teach the commands, tool names, versioned guide
  and schema, hot reload and read-only built-ins in the managed block.
- **Alternative:** CLI alone requires shell access for each request.
- **Owner's answer:** As proposed (2026-12-31).
- **Proven by:** S-183, MCP allowlist and setup round-trip tests.

### Q2. Which answers need the app?

- **Proposal:** Use the local app socket for live paths, names, the layout
  showing, canonical validation and switching. Preserve the app's validation
  errors and notices. Without the socket, list the seven built-ins and
  custom layouts on disk, locate the guide, and check only UTF-8 JSON,
  format 1 and a root object with a string type. Say that the check is
  partial. Switching requires the app.
- **Alternative:** Requiring the app for all reads prevents headless use.
- **Owner's answer:** As proposed (2026-12-31).
- **Proven by:** CLI and MCP tests with and without a stand-in app.

### Q3. What bounds apply?

- **Proposal:** One JSON line per app request and reply, at most 1 MiB
  read with a three-second deadline. Check a single name, regular JSON
  file up to 4 MiB, or inline MCP text. Keep the MCP line limit.
  Reject traversal in names. Return a failing CLI status for invalid input.
- **Alternative:** Unbounded reads can tie up the server.
- **Owner's answer:** As proposed (2026-12-31).
- **Proven by:** Boundary tests for names, files, arguments and replies.

## Acceptance

- [ ] Reviewed [design](../designs/layout-tools.md) and current agent docs.
- [ ] Workspace checks, S-183 and isolated app socket tests pass.
- [ ] Owner can inspect, check and switch a layout from a terminal.

## Open during build

| # | Question | Options and recommendation | Built meanwhile | Raised by / date | Owner's answer |
|---|---|---|---|---|---|
| 1 | Lock Q1–Q3 for T5x.1? | Recommend the supplied local app contract. A daemon-mediated request would require a new protocol and different authority checks. | Design review only | Design review, 2026-12-31 | As proposed (2026-12-31). |

## Changes to locked answers

| Q | Was | Now | Date | Why |
|---|---|---|---|---|
