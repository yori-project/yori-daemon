# Design T9d.1, build order

Part of [versioning.md](versioning.md). Each task is a branch and a PR;
"after" is what must merge first, "alongside" what may be built at the same
time.

| Task | What | After | Alongside |
|---|---|---|---|
| T9d.1a | Legacy frozen: golden bytes captured from 0.1.1's release; `yori_proto::legacy` (0.1.1's types, cut to what legacy needs); `yori-net`'s and the client crate's frozen legacy modules | — | b, l |
| T9d.1b | Wire scaffolding: the `.proto` layout and `yori/options.proto`, `yori-schema` (generator, descriptors, schema check with a test per rule, baseline), the capability registry | — | a, l |
| T9d.1d | Connections: the preamble, the protocol names and `yori-majors`, envelopes, hello and welcome, legacy dispatch at both ends | a, b | i0 |
| T9d.1e1–e6 | Client messages by area, each deleting the paths older than 0.1.1 that its area has (bridge, shapes, `*_SINCE`): sessions and terminals; machines, trust and invites; chat; structure and pins; history; orchestration, worktrees and files | d | each other, f, g |
| T9d.1f | Holders: major 1 at both ends, records and `<pid>.major`, the holder side without legacy, and the daemon's legacy holder link (revisions 1 to 9) moved onto `yori_proto::legacy` | d | e, g |
| T9d.1g | Pairing, joining, moving and the direct-path messages in major 1 | d | e, f |
| T9d.1h | Hand-over: `Successor`, the checks, refusing legacy successors, the crossing's kept interfaces (exec arguments, output, sockets) | d, f, i0 | e |
| T9d.1i0 | The keeping helpers, binary and text, with the schema check's file rules | b | d |
| T9d.1i1–i6 | Files by kind: state and screens; history; structure; chat relay; the chat folder; text files | i0, a | each other |
| T9d.1j1 | The relay protocol crate in major 1 with both speakers (relay repository) | b, and `yori-schema` published | everything here |
| T9d.1j2 | The relay client on that crate | j1 published | e, i |
| T9d.1k | The app: crates moved, version gates gone, its files' rules | the crates published | — |
| T9d.1l | S-139 and S-140, written first and seen failing; finished last | — | all |
| T9d.1m | Docs: each task's own, then a last pass | each task | — |
| T9d.1n | The release: version 0.1.2, crates published, the relay deployed, the release made | every task above | — |
| T9d.1o | Owner demo: the owner's machines on 0.1.1 take 0.1.2 by Update | n | — |

**Major 1 for clients, in order** (settled while building connections,
2026-12-09). Connections build both ends of major 1 but clients keep
offering legacy until the last client-message task, which carries every
message in major 1 and then turns on the client's preamble and the
dialers' names together: a major carrying only some messages would fail
requests people make. The first client-message task makes the one serving
loop serve either major (and registers major-1 connections for trust
changes), so each permission check stays in one place; no second loop
grows beside it. Legacy hellos at versions older than 0.1.1's are
refused by the client-message tasks that delete those shapes.

**Generated code on rebase.** Tasks built alongside each other all touch
the generated code. It is never merged by hand: after a rebase, `just
protos` makes it again from the merged schemas, and `just check` fails if
anyone forgets.

**Publishing order**, each from its own repository's release step:

1. `yori-schema`, so the relay's repository can install it (owner
   question 2);
2. `yori-relay-protocol`'s new version (j1);
3. this repository's crates at 0.1.2;
4. the app's release, on those crates;
5. the relay deployed, before S-140 is run to its end.

The crates are published as final 0.1.2 directly, with no pre-releases
(owner, 2026-12-09); a fault the app's own testing finds afterwards ships
as 0.1.3.
