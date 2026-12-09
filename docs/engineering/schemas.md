# Schemas: Protocol Buffers and capabilities

Status: **Built**

Every message of Yori's protocols and every binary file's body is
Protocol Buffers, so an addition needs no version: a reader skips a field
it doesn't know and defaults one that is missing. Behaviour a peer may
lack goes behind a **capability**. An incompatible change waits for a new
**protocol major**. This doc says how a schema and a capability are
changed and what `just check` holds them to. The tool is `yori-schema`
(`crates/schema`, published, so every Yori repository runs the same rules:
another repository installs it with `cargo install --locked
yori-schema@<version>`, at the version it pins);
`schemas.toml` at the root says what it generates and checks here.

## Where schemas are

- Each crate that owns a protocol keeps its schemas in `proto/` beside its
  `src/` (`crates/proto/proto/`), each file at the path of its package:
  `yori/client/m1/sessions.proto` for package `yori.client.m1`.
- A package is named by its protocol and its major,
  `yori.<protocol>.m<major>`: `yori.client.m1`, `yori.holder.m1`,
  `yori.pair.m1`, `yori.move.m1`. File schemas are in `yori.files.m<major>`.
- The generated Rust and the schemas' descriptors (`descriptors.binpb`,
  which the keeping of fields a release doesn't understand reads) are
  checked in, in the crate's `src/wire/`, a private module, so building a
  published crate needs no schema compiler. Never edit them: `just
  protos` writes them again. After a rebase, run `just protos` rather
  than merge them by hand; `just check` fails if they differ from what
  the schemas make.
- A schema imports `yori/options.proto` for Yori's options. yori-schema
  gives it to every schema (`crates/schema/proto/yori/options.proto`); no
  repository keeps a copy.

## Changing a schema

1. Edit or add the `.proto` file. Within a major, only add: a field at a
   new number, a message, an enum, an enum value, a `oneof` case. A field
   no longer written is marked `[deprecated = true]`, never removed.
2. `just protos`.
3. Turn the generated type into Yori's own where it arrives, checking it
   there: the generated types never leave the crate.
   - `u8` and `u16` are `uint32`, `usize` is `uint64`, each checked into
     range: a value out of range refuses that message alone.
   - `Option` of a scalar is `optional`; `Option` of a message is the
     message field, present meaning `Some`.
   - An enum without data is an enum whose zero is `…_UNSPECIFIED`. Enums
     are open: a number a release doesn't know arrives as that number, and
     each conversion says what it means (in a message, refused or read as
     unknown; in a file, held and written back as it was).
   - An enum with data is a message with a `oneof`, which may arrive
     unset.
   - Pairs are a repeated message of two fields; a map with a scalar key is
     a `map`, else a repeated entry message with a key.
   - Text is `string`; a path or bytes that may not be UTF-8 are `bytes`;
     a key is `bytes`, its length checked; a time is `uint64` milliseconds
     since the epoch.
   - A field the domain requires that arrives missing refuses the message,
     naming the field.
   - What is signed stays the bytes that were signed (`bytes`), never
     fields encoded again.
4. `just check`.

## What `just check` refuses

`yori-schema check` compares every schema with the last release's, the
baseline in `crates/proto/released/`. Within a package of the same major
it refuses:

- a field removed (mark it deprecated instead);
- a field's number, type, label or `oneof` changed, or a field moved into
  or out of a `oneof`;
- an enum value removed or renumbered;
- a message, enum or `oneof` removed;
- a number or name a message or an enum reserved used again by a field
  or value, or no longer reserved (a range split in two is kept);
- an option changed on what the last release had: a message's
  `(yori.file)` kind renamed, added or removed; a list's items' key moved
  to another field or given up (a message that had no key may gain one);
  a `(yori.requires)` or `(yori.value_requires)` added, removed or changed
  on a released case or value.

Every schema, new ones too, is refused when it isn't `syntax =
"proto3";`, its package isn't `yori.<protocol>.m<major>`, an enum's zero
isn't its `…_UNSPECIFIED`, or a `(yori.key)` is anywhere but a singular
integer, string or bytes field, in no `oneof` (nor `optional`), of a
message that is a list's items or a map's values.

File schemas (`yori.files.*`, and every type a file body can hold) keep
what a release doesn't understand when it rewrites a file, so they have
rules more:

- each file's top message, the body it holds, is marked
  `option (yori.file) = "<kind>";` with its kind of file's name
  (`sessions`, `history`; never empty, and no two alike in a package),
  is in a `yori.files.m<major>` package, and has field 1 `repeated string
  required`: the required features a release must know to read the file
  at all;
- every other message of a `yori.files.*` package is held by another:
  one nothing holds is a top message, so it is marked;
- every list of messages has exactly one key in its items, the field
  marked `[(yori.key) = true]`, so a rewrite matches each item it read to
  the one it writes (a map is matched by its key);
- a `oneof` gains a case, or an enum a value, only inside a keyed list's
  items or a map's values (an older release keeps an item it can't
  understand whole), or marked with the feature it needs,
  `[(yori.requires) = "<feature>"]` on a case and
  `[(yori.value_requires) = "<feature>"]` on an enum value (an older
  release then leaves the file alone). Whoever writes such a case puts its
  feature in the file's `required`.

A package of a new major is compared with nothing. A major's package stays
until the release after the next major's: only then may it go.

It also refuses generated files that aren't what the schemas and the
capability registry make (and a generated folder that is or holds a
schema folder, or holds a folder: it holds generated files alone), and a
capability removed, or moved to another protocol, within a major. Each
rule has a test that a change breaking it fails and the change it allows
passes (`crates/schema`).

## Capabilities

`crates/proto/capabilities.toml` lists every capability once: its name,
the protocol it belongs to and the release it came in. To add one, add its
line with the release it comes in, run `just protos`, and name it in code
by its constant, `yori_proto::capability::<NAME>` (each protocol's list is
`<PROTOCOL>_PROTOCOL`), so a name used is a name registered. New behaviour
is used only where the other side lists the capability. A capability is
removed only once its protocol has dropped a major: the last release had
two of its majors, and the schemas no longer hold the earlier.

## At a release

`just schema-baseline` runs `yori-schema check` first and writes nothing
if it refuses anything; then it makes the schemas and the capability
registry as they are the baseline every later change is compared with, in
`crates/proto/released/`, committed with the release's version
([releases.md](releases.md), "Each release"). The tag's release workflow
checks the tag against the previous release's baseline, then writes its
own again and fails the tag if anything changes, so a release never ships
with an older baseline, nor one edited to hide a change.

## A new protocol major

The rare incompatible change goes in a new package, `m<N+1>`, beside the
one before: a release speaks both. The release after it removes the
package before and the capabilities only it needed.
