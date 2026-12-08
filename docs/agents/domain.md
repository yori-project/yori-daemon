# Domain Docs

How the engineering skills should consume this repo's domain documentation when exploring the codebase.

Yori is single-context, and its domain docs already exist under their own names.
There is no root `GLOSSARY.md` and no `docs/adr/`: don't create them.

| The skills say | In this repo |
| --- | --- |
| `GLOSSARY.md` | The `## Vocabulary` table in `docs/product.md` |
| ADRs in `docs/adr/` | The `D<n>` entries in `docs/decisions.md` (format: **D<n>. Title** (status, date). Decision. Why. Consequences.) |

## Before exploring, read these

- **`docs/product.md`**, especially `## Vocabulary`.
- **`docs/decisions.md`**: read the decisions that touch the area you're about to work in.
- **`docs/README.md`**, which maps the rest of the docs (architecture, protocol, gates, roadmap).

## Use the vocabulary

When your output names a domain concept (in an issue title, a refactor proposal, a hypothesis, a test name), use the word exactly as `docs/product.md` defines it. Don't drift to synonyms.

If the concept you need isn't in the vocabulary yet, that's a signal: either you're inventing language the project doesn't use (reconsider) or there's a real gap. A new concept gets a row in the `## Vocabulary` table in the same PR.

## Recording decisions

When `/domain-modeling` or another skill would write an ADR, add a new `D<n>` entry to `docs/decisions.md` instead, numbered after the last one. Never edit an accepted entry's decision; supersede it with a new entry that says which one it replaces.

## Flag decision conflicts

If your output contradicts an existing decision, surface it explicitly rather than silently overriding:

> _Contradicts D3 (roles come from the transport), but worth reopening because…_
