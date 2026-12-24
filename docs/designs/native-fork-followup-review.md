# Native fork follow-up review

Status: **App confirmed-listing P1 closed; final backend verification outstanding**.
Initial independent source review of active M10c work, 2026-12-19 UTC;
narrow app lifecycle re-review completed 2026-12-20 UTC.
This is a moving implementation checkpoint, not owner acceptance.

## Scope and method

Read the applicable root AGENTS, locked gates, fork designs, previous review
corrections recorded in those designs, and fork-conversation-verification.md.
Inspected the updated daemon, holder, client, app model/bridge and fork tests.
The app paths below identify the separately reviewed app worktree, as requested
for this cross-layer review. Other paths are relative to this repository.

No implementation edits, dependency changes, publishing, installs, live service
operations or credential access. Preview was neither inspected nor touched.
Handover was excluded except for the checked-launch seam used by fork.

## Findings

### P1 — Confirmed fork can disappear before its first listing (closed)

The following is the original finding. The correction and closure follow it.

**App:** `crates/app/src/model/workspace/tabs/new_terminals.rs:278`,
`crates/app/src/model/workspace/tabs/edits.rs:155`,
`crates/app/src/model/workspace/tabs/rebuild.rs:24` and `:128`.

The new client correctly returns exact ForkCreated IDs without waiting for a
listing (`crates/client/src/v17/terminals.rs:99`). However, the existing app
start-settlement flow still assumes the destination is already listed:

1. `on_started` fills the pending Begin with the exact terminal, rekeys its
   provisional place, attaches that ID, then calls `rebuild` and `send_ops`
   (app new_terminals.rs:278-305).
2. `send_ops` calls `keep_own_ops`. The now-ready solo Begin is removed from
   `strip.pending` and saved in `strip.own` (app edits.rs:155-173), even though
   the destination session has not appeared in the machine's listing.
3. The next rebuild enumerates listed sessions and pending operations only
   (app rebuild.rs:24-34), not unlisted confirmed places in `strip.own`.
   Therefore it removes the new pane and emits Detach (app rebuild.rs:128-138).
   An unrelated UI operation that rebuilds the tabs, or an older queued listing
   applied before the destination event, is sufficient to trigger this.

The child continues running, but its confirmed new tab can disappear and its
attachment is canceled. A later listing can recreate a different pane instead
of preserving the user's tab/focus. This is not an ID-substitution vulnerability;
it is a lifecycle regression exposed by the newly approved early confirmation.

**Required correction:** retain a distinct confirmed-but-not-yet-listed place
through rebuilds until the authoritative listing catches up. Preserve its exact
IDs and pane identity; do not revert to address lookup, timers or retrying fork.

**Regression to add:** extend app
`crates/app/src/model/workspace/tabs/start_tests.rs:261` beyond the immediate
`on_started` assertions. Before delivering the destination listing, force a
second rebuild and apply a listing without it. Assert the original destination
pane/tab survives, no Detach/Leave or repeat fork is emitted, and the eventual
listing preserves the same pane and exact destination IDs. Also cover an
explicitly closed confirmed tab before that listing. The current test ends at
line 275 and does not exercise this interval.

Evidence is source control-flow analysis; this review did not execute a new
regression or change source to install one.

### Final narrow re-review: confirmed-listing correction accepted

Reviewed the current fork app correction and regression source, not the handover
adaptation or the final backend integration. App paths below refer to the
separately requested app worktree. No production or test edits were made in this
re-review; the native snapshot leaves and Preview were not revisited.

- `crates/app/src/model/workspace/tabs/new_terminals.rs:278` retains the exact
  Started terminal in the pending operation. At `:282` it forms the destination
  from the captured machine and exact Started session, records confirmation,
  and rekeys the existing pane/tab maps before attaching that exact terminal.
  The bridge passes Started through unchanged at
  `crates/app/src/bridge/run/terminals.rs:182`; no listing/address resolution,
  replacement selection or retry was added.
- `crates/app/src/model/workspace/tabs.rs:111` holds an in-memory set of
  confirmed, not-yet-listed places. `tabs/confirmed.rs:6` records an unlisted
  destination; `tabs/confirmed.rs:24` retains it while pending edits or nonempty
  own tabs still represent it. The drawing set unions listed, pending and
  confirmed places at `tabs/confirmed.rs:29`. Thus settling Begin into own tabs
  no longer removes the destination from the next rebuild.
- `crates/app/src/model/workspace/tabs/homes.rs:40` keeps an own layout that has
  never been listed through older listings. When the destination is listed,
  settlement reuses the existing layout and known terminal rather than creating
  another pane (`tabs/homes.rs:98`). The confirmed marker is then retired because
  the authoritative listing supplies the place. `tabs/machine_state.rs:86`
  also includes confirmed places in machine/place rekeying.
- Closing uses the existing exact-terminal EndChecked flow and hides the pane
  while the answer is pending. The pending close is applied over own tabs by
  `crates/app/src/model/workspace/tabs/strip_view.rs:142`; retaining a confirmed
  place does not override that close. Settling the last close removes empty own
  tabs (`tabs/edits.rs:175`), and confirmation is discarded when no pending or
  own layout remains. No confirmation-only path creates a replacement tab.

Within bullets after a full app path, `tabs/` paths are relative to
`crates/app/src/model/workspace/`.

Regression inspection:

- `crates/app/src/model/workspace/tabs/start_tests.rs:261` now goes beyond the
  initial exact-ID attach: another rebuild, an older listing without the child,
  and the eventual child listing preserve the original pane/tab and focus.
  It rejects Detach/Leave/repeated fork during the wait and an extra Attach when
  the listing arrives. The source remains live.
- `crates/app/src/model/workspace/tabs/start_tests.rs:298` closes the confirmed
  child before listing, asserts EndChecked targets its exact terminal, applies
  older and eventual listings while the close is pending, and verifies no
  reopening or new attachment/fork. After Ended, the pane is gone and the source
  retains focus. `:346` separately verifies that closing a provisional request
  cannot redirect its late success into a newer pending fork.

The coordinator's packaged-snapshot verification record reports 560 selected
app tests passed, workspace/all-targets clippy passed with warnings denied,
and checksum-based source comparison found no differences for the tested app
source at that checkpoint. The record says the original lifecycle regression
failed at the second rebuild before correction. This reviewer inspected that
record and the current source, but did not rerun the suite or independently
inspect the disposable snapshot's logs. These results are implementation-worker
evidence, not an owner decision or proof of final backend readiness.

**Disposition:** the reported app lifecycle P1 is closed. No new finding in this
narrow slice. Final backend tests, S-182, applicable UI scenarios/smoke checks
and native Mac support are not established by this closure. The historical
cross-layer observations below are retained, not newly reverified here.

## Corrections accepted by source inspection

- **Exact source:** `request/checked_source.rs:23` parses a stable ID and calls
  terminal_by_id directly, not a singleton-session/address resolver. Current
  caller and starter ownership, private/running/reachable state, exact terminal
  object, holder link, launch token and process are checked again at commitment
  (`:40-67`). Fork independently excludes helper sources (`request/forking.rs:60`).
- **Serialized authority:** `start_terminal/program.rs:72` acquires
  trust.changing before the last blocking source lookup and retains it through
  enqueue. The session-locked check is the documented commitment point; sharing
  or removal ordered after it does not retroactively cancel the committed start.
  `request/forking/races/commitment.rs:11` now explicitly covers that distinction,
  including the in-process sharing route; `:42` exercises trust revocation.
- **Holder-time facts and cwd:** `holder/spawn/checked.rs:19-34` revalidates the
  foreground identity, current folder and exact effective fork command from the
  bound observation, then checks the executable. `holder/checked_folder.rs:45-67`
  uses the pinned descriptor and fchdir plus final path identity validation.
  `link/programs.rs:19` retains the directory pin in the pending reply, including
  when the requesting future is dropped. This prevents path replacement from
  redirecting cwd; it does not freeze the filesystem namespace through exec.
- **Lineage:** `holder/program/kept_chat.rs:42` uses a required object for fork
  observations, so the old string-only reader rejects them. `:79-90` canonicalizes
  IDs and filters the excluded parent after applying the matching hook.
  `resume_chat.rs:80-94` refuses picker recovery for unidentified fork lineages;
  a known child's exclusion follows the new launch via its private environment
  entry, stripped before exec (`holder/spawn.rs:47-65`). The holder retains that
  exclusion across foreground changes (`holder/mod.rs:246`,
  `holder/program/kept_chat.rs:123`).
- **Result semantics:** `start_terminal/checked.rs:21` distinguishes failure
  before dispatch from uncertainty after enqueue. `request/forking.rs:42-45`
  returns exact ForkCreated IDs or ForkUncertain. The client requests once on
  the capability-checked link and does not resolve a Created address through
  a listing (`crates/client/src/v17/terminals.rs:90-109`). Definite refusals keep
  their reason; transport/unconfirmed outcomes are not mislabeled as refusals.
- **Pane capture:** app `crates/app/src/model/workspace/pane_menu.rs:142`, `:235`
  and `:273` retain and revalidate the clicked pane's machine/terminal pair.
  Focus changes, closed panes or replacement terminals cannot redirect it.
  App bridge `crates/app/src/bridge/run/terminals.rs:184` maps typed refusal and
  unknown separately; the unknown placeholder warns instead of retrying.

Daemon source paths in this section are prefixed by `crates/daemon/src/` unless
already given with a crate prefix.

## In-flight integration, not additional defect findings

At inspection, checked launch referenced holder::checked_command while its
source file had not yet landed. Held::spawn still called spawn::spawn with the
old argument count while the new function required the holder home for exact
observation revalidation. These are explicitly shared seams being completed by
the implementation owners, not evidence that the intended design omits them.
Final acceptance must establish that the combined holder dispatch actually
reaches the reviewed checks. No compilation success is inferred from reading
the leaf modules or from earlier test binaries.

## Outstanding verification

1. App confirmed-before-listing correction is accepted above; its packaged
   model/bridge run is reported passing. Default published dependencies still
   lack these APIs; this is not a claim that the default dependency set builds
   the feature. Other items below retain the initial backend verification scope
   and need reconciliation with the coordinator's final results.
2. Re-run the focused daemon and protocol/client suites after shared integration:
   authority changes before and after commitment, source removal, directory
   replacement, changed hook UUID after enqueue, old-holder capability refusal,
   dropped requester directory-pin lifetime, exact destination replies and
   refusal/unknown behavior without retries.
3. Execute expanded S-182. Its source now covers planned restart and daemon
   crash with surviving holders, source termination, two fresh-token child
   recoveries, mixed-case parent rejection and final shell fallback
   (`crates/daemon-scenarios/scenarios/fork_conversation/persistence.rs:30-46`,
   `:115-145`). Earlier S-182 results do not prove this expanded version.
4. A source-removal-before-commitment case is still needed alongside the new
   post-commit removal case. Existing pre-commit sharing and current-owner tests
   do not directly exercise disappearance from the session collection.
5. Run workspace quality/schema checks, applicable app scenario/smoke checks and
   final stable-diff review. Linux descriptor tests do not establish macOS
   O_SEARCH/process-observation interoperability. Native provider-agent runs are
   not authorized by the scratch stand-in verification and remain unrun.

No build, test suite or native-agent run was started by this reviewer. The new
app pass count above is attributed to the coordinator's packaged verification;
earlier backend pass counts remain historical evidence, not results for final
combined source. Artifact whitespace and line-count validation use isolated
Yori homes; the artifact remains below the 400-line cap.
