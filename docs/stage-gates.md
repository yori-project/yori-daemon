# Stage gates: grill, lock, then build

Status: **Agreed** (set by the project owner)

No stage of work starts on assumptions. Before each milestone, the owner
grills the plan until every question has an answer, and the answers are
locked in a gate document. Agents build exactly what the gate says. Anything
the gate doesn't answer is a question for the owner, not a guess.

## The rule

> An assumption is a question nobody asked. If the gate doesn't answer it,
> stop and ask.

Everything in `docs/` other than a locked gate is a **proposal** until a
gate locks it, including every "proposed" entry in `decisions.md`.

## The gate cycle

1. **Prepare.** Before a milestone, an agent drafts `docs/gates/M<n>.md` from
   `gates/TEMPLATE.md`. It lists every question the stage raises: scope,
   behaviour, UX, edge cases, failure handling, technology choices,
   acceptance criteria, what's explicitly out. Each question gets a proposed
   answer and the alternatives, so it can be answered quickly. No code is
   written in this step.
2. **Grill.** The owner goes through the gate question by question:
   challenges the proposals, adds questions, rejects or changes answers. An
   agent may help by asking follow-ups, but only the owner answers.
3. **Lock.** When every question has the owner's answer, the gate's status
   becomes **Locked** with the date. The docs the answers touch are updated
   to match in the same commit (`docs: lock M<n> gate`).
4. **Design, then build.** Before a task's first line of code, its builder
   writes the task's design in `docs/designs/<task>.md` from
   [designs/TEMPLATE.md](designs/TEMPLATE.md): every state each party holds and
   where it is kept, every message, the transitions, the promises it makes,
   and how it fails (a crash at each write, a restart, a lost or slow
   network, a second client, a hostile peer, a disk that fails, an older
   version on the other end). An independent reviewer reads the design, not
   code, against the gate and the threat model; what it needs that the gate
   doesn't answer goes to **Open during build** (step 5) before it is built.
   A flaw found in a design costs a paragraph; one found after it is built
   costs a round. Then agents build only the gate's tasks, to its answers and
   their reviewed designs; its acceptance criteria and scenarios define done.
   A fix that needs a new mechanism (a new state, format, message or rule)
   updates the design first, and that change is reviewed before it is built.
5. **Ask, don't assume.** When building hits something the gate doesn't
   answer, the agent stops that piece of work, adds the question to the
   gate's **Open during build** section with its options, and asks the
   owner. Work that doesn't depend on the answer may continue.
6. **Review.** At the end of the stage, the owner sees a demo and the
   scenario report against the gate's acceptance criteria and signs it off
   (status **Done**). Only then does the next gate start.

## Changing a locked answer

Only the owner changes a locked answer. The change is recorded in the gate
(old answer, new answer, date, reason) and the affected docs are updated in
the same commit. An agent that thinks a locked answer is wrong says so and
asks; it never quietly builds something else.

## What a good question looks like

- Specific: "When the driver's connection drops for 5 seconds, do they stay
  the driver?" not "How should disconnects work?"
- Answerable: it offers a proposal and alternatives with their trade-offs.
- Testable: once answered, it's clear which scenario proves it.

## What a good recommendation looks like

A recommendation names the option that is right for the people who use
Yori: correct, secure, true to what the daemon knows, and the best to
use. Nothing else is a reason.

- **Never what's built, quick or easy.** That an option is already
  built, that another means rework, or that one is quicker or smaller
  to build is never a reason for it, and a recommendation doesn't offer
  it as one. An option that needs new machinery (a protocol revision, a
  test hook, a dependency, a rebuild) is recommended when it is right.
- **No resting places.** "For now", "later if people ask" and "good
  enough" aren't answers. If the right option is too big for the gate,
  the question says so and the owner decides.
- **Built meanwhile is said apart.** A builder who builds an option
  while the question waits writes it in the row's "Built meanwhile"
  column, never in the recommendation ("recommended and built" never
  appears together), and rebuilds it if the owner picks another.
- **Briefs don't decide answers.** A brief to a builder or reviewer
  never limits what a right answer may need ("don't add machinery",
  "keep it small"): scope comes from the gate. Whoever passes a builder's
  recommendation on to the owner judges it on its merits first.
