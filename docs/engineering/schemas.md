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

- Each crate that owns a protocol or a file kind keeps its schemas in
  `proto/` beside its `src/` (`crates/proto/proto/`; pairing's and
  moving's in `crates/net/proto/`; the files the daemon keeps in
  `crates/daemon/proto/`, and those the client keeps in a home's chat
  folder in `crates/client/proto/`), each file at the path
  of its package: `yori/client/m1/sessions.proto` for package
  `yori.client.m1`.
- A package is named by its protocol and its major,
  `yori.<protocol>.m<major>`: `yori.client.m1`, `yori.holder.m1`,
  `yori.pair.m1`, `yori.move.m1`. File schemas are in `yori.files.m<major>`,
  shared by every crate that owns a file kind: only a file's top message
  and its records sit at the package's top level, and every other message
  is nested inside the message that uses it, so two kinds' names never
  clash (a message two kinds both use is defined in each).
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
- Every generated message names itself (`prost::Name`), by which the
  keeping helpers find its descriptor.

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
  on a released case or value; a `(yori.text)` added to a released field
  (a release reads every value an earlier one of its major wrote). Taking
  it off is allowed, and safe only when that release also holds the field
  as bytes: the keeping helpers then keep no value of it whole, and their
  UTF-8 reading of a field (`utf8_of`) panics on the first read of one
  that isn't marked.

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
- every other message of a `yori.files.*` package is held by another,
  or is a **record**: a message written on its own inside a file of its
  kind, after the file's top message (a history entry, appended one by
  one), marked `option (yori.record) = "<kind>";` with a kind a top
  message of its package has, never also marked `(yori.file)`, and whose
  kind never changes within a major. One nothing holds that is neither is
  refused;
- every list of messages has exactly one key in its items, the field
  marked `[(yori.key) = true]`, so a rewrite matches each item it read to
  the one it writes (a map is matched by its key);
- a `oneof` has its message to itself: no other field, nor another
  `oneof`, beside it, so a field a release doesn't know beside an unset
  `oneof` is always a case it doesn't know;
- `[(yori.text) = true]` marks a `bytes` field a release holds as text
  (a path, a working folder), only in a message inside a keyed list's
  items, a map's values or a record, so a value that isn't UTF-8 has an
  item to be kept whole in;
- a `oneof` gains a case, or an enum a value, only inside a keyed list's
  items, a map's values or a record (an older release keeps one it can't
  understand whole), or marked with the feature it needs,
  `[(yori.requires) = "<feature>"]` on a case and
  `[(yori.value_requires) = "<feature>"]` on an enum value (an older
  release then leaves the file alone). The keeping helpers put such a
  feature in the file's `required` whenever what they write sets it.

A package of a new major is compared with nothing. A major's package stays
until the release after the next major's: only then may it go.

It also refuses generated files that aren't what the schemas and the
capability registry make (and a generated folder that is or holds a
schema folder, or holds a folder: it holds generated files alone), and a
capability removed, or moved to another protocol, within a major. Each
rule has a test that a change breaking it fails and the change it allows
passes (`crates/schema`).

## Keeping what a release doesn't understand

A release reads files a later release of the same file major wrote, and
rewrites them keeping every field and list item it doesn't understand
(a field it doesn't know as the bytes it read). The helpers that do it are `yori_proto::keeping`'s,
and every kind of file is read and written through them:

- **A binary file's body** is its kind's top message. The kind makes one
  `FileBody<T>` for it from its crate's descriptors (the bytes of the
  generated `descriptors.binpb`) and the required features this release
  knows of it; a schema with a list of messages whose items have no key
  is refused there. `read` first reads `required` alone and refuses a
  body that requires a feature this release lacks
  (`NotRead::NeedsFeatures`: leave the file alone, say so, never write
  it), then a body that doesn't decode or whose list holds two items with
  one key (`NotRead::Malformed`). It gives the generated value and a
  `Kept<T>` of what it couldn't put in the value:
  - fields it doesn't know, at every level, kept as the bytes read and
    written back as they were, after what this release writes;
  - an item of a keyed list, or a map's value, it can't understand: an
    enum number or a `oneof` case it doesn't know in it (outside its own
    lists and maps, which are matched on their own), a value of a field
    marked `(yori.text)` that isn't UTF-8, or its `oneof` unset beside
    fields it doesn't know. It is left out of the value,
    listed by `Kept::not_understood` (its list, its key, and the keys of
    the items it is inside) for the kind to show and never act on, and
    written back as the bytes read, after the item it followed when
    read, or the nearest earlier one still there, else first.

  `Kept::write` encodes the next value with all of that put back: each
  item matched to the one read by its `(yori.key)`, each map value by its
  key, so an item removed is gone with what it had and a new one has
  nothing. A key names one fact, so the newest wins: an item this release
  writes at the key of one kept whole replaces it, and the write reports
  each it replaced (`Rewritten::replaced`, as `not_understood` lists
  them) for the kind to say, so nothing goes silently: each of the
  daemon's kinds says it in its log where it writes, worded once
  (`file_body::say_replaced`). Two items written
  with one key fail it (`NotWritten`). Outside lists and maps, a message is read as any other:
  a new `oneof` case there needs a required feature, so a release past
  `required` knows every case. Enums are open: a number this release
  doesn't know stays in the value as that number and is written back.
  `FileBody::write_new` writes a new file the same way, with nothing
  kept. Both write `required` themselves: every feature marked on a case
  or value the body sets, kept parts included, so a kind never works it
  out.
- **A record** (`FileRecord<T>`, for a message marked `(yori.record)`)
  is read on its own: `Record::Understood` with its value, or
  `Record::NotUnderstood` with the bytes read, for the kind to skip and
  copy while it reads the file's other records. Records may grow within
  a major as a list's items do. A record never changes once written, so
  a rewrite copies the bytes it read. `FileRecord::write` encodes a new
  one and gives, with its bytes, the features it requires, worked out as
  a body's are, and `FileRecord::required` works them out again from a
  record's bytes, one kept whole too. Its file's `required` must hold them
  all before the record goes in. It sits in the top message before the
  records, so the kind writes the file whole instead of appending when a
  record needs a feature `Kept::required` (what the top message read
  said) lacks, its top message through `Kept::write_requiring` (or
  `FileBody::write_new_requiring`, for a new file) with every remaining
  record's features: a feature goes from `required` with the last record
  that needed it.
- **A text file** (JSON) carries `"required": [...]` beside its own keys;
  `read_json` reads it first and refuses the file, so it is left alone,
  when this release lacks one, before reading the rest. Every struct of a
  file that is rewritten, and every struct variant of its enums, has
  `#[serde(flatten)] other: OtherKeys`, the keys it doesn't know, and
  every enum is an `OrUnknown<T>`: a variant it
  doesn't know, or a known one that is malformed, is kept as it was,
  written back unchanged and never acted on. A number in a key it doesn't
  know comes back as the value read: every float exactly, and every
  integer within 64 bits (`i64` or `u64`). So Yori's text files hold no
  integer past 64 bits, a rule held in review rather than by a check:
  one past it would come back as the nearest float.

A file's header and its file major (the number after its magic, or alone)
are each kind's, read before its body as today: a newer one leaves the
file alone.

## Capabilities

`crates/proto/capabilities.toml` lists every capability once: its name,
the protocol it belongs to and the release it came in. To add one, add its
line with the release it comes in, run `just protos`, and name it in code
by its constant, `yori_proto::capability::<NAME>` (each protocol's list is
`<PROTOCOL>_PROTOCOL`, and the release each came in `<NAME>_SINCE`, which
words that name the release a capability needs say), so a name used is a
name registered. New behaviour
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
