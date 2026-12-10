# Design T9d.1, the wire: Protocol Buffers in the code

Part of [versioning.md](versioning.md) (promises 3, 9 and 10).

## Wire types and Yori's own

`yori-proto`'s public types stay Yori's own: the unions and invariants
the daemon, the client crate and the app work with (the app refers to
them in 266 files). The generated Protocol Buffers types are a private
module, `wire`, of the crate that owns each protocol (`yori-proto` for the
client and holder protocols and the file bodies, `yori-net` for pairing
and moving, the relay's protocol crate for the relay). Each crate's public
surface is its own types plus `encode` and `decode` functions; a wire type
is turned into Yori's own type where it arrives, and checked there, as the
standards ask of all outside input. What goes from the public API:
`PROTOCOL_VERSION`, every `*_SINCE`, `shape`, `BuildInfo`'s numbers, the
version bridge.

## Mapping rules

- Every field is numbered and the number is never reused. Within a major a
  field is never removed, only marked `deprecated` and no longer written;
  it is removed, its number and name `reserved`, only in a new major's
  package.
- `u8`, `u16` → `uint32`, `usize` → `uint64`, checked into range where they
  arrive: a value out of range refuses that message alone.
- `Option` of a scalar → `optional`; `Option` of a message → the message
  field, its presence meaning `Some`.
- An enum without data → an enum whose 0 is `…_UNSPECIFIED`. The
  library's enums are open: a number it doesn't know arrives as that
  number. Each conversion says what such a number means: in a message,
  refused or read as unknown; in a file, held as the number and written
  back as it was ([versioning-files.md](versioning-files.md)).
- An enum with data → a message with a `oneof`, which may arrive unset.
- Pairs (`Vec<(String, String)>`) → a repeated message of two fields; a map
  with a scalar key → `map`, else a repeated entry message with a key.
- Text → `string` (UTF-8 is checked by the library); a path or bytes that
  may not be UTF-8 → `bytes`; a key → `bytes`, its length checked; a time →
  `uint64` milliseconds since the epoch.
- A field the domain requires that arrives missing refuses that message,
  with its name.
- Signed content stays the bytes that were signed (`bytes`), never fields
  that are encoded again (promise 10): chat messages, history pieces,
  bindings, the relay proof.
- Packages are named by protocol and major: `yori.client.m1`,
  `yori.holder.m1`, `yori.pair.m1`, `yori.move.m1`, `yori.files.m1`,
  `yori.relay.m1`. File schemas are in `yori.files.*`. Yori's options
  (`yori/options.proto`, which `yori-schema` owns and gives every schema
  as an import, so no repository keeps a copy): `yori.file = "<kind>"` on
  a message marks a file's top message with its kind's name (the name
  `FileReading` and what a daemon says about a file use); `yori.record =
  "<kind>"` marks a message written on its own inside that kind's file (a
  history entry); `yori.key`
  marks a keyed list item's key; `yori.requires = "<feature>"` marks a
  `oneof` case, and `yori.value_requires = "<feature>"` an enum value,
  that needs a required feature (two names, as protobuf allows one
  extension of a name per package); whoever writes that case puts the
  feature in the file's `required`, through the one encoding function of
  that file.

## Generated code

The `.proto` files sit in the crate that owns them (`crates/proto/proto/`,
`crates/net/proto/`). The generated Rust and the schemas' descriptors
(which the keeping helper reads) are checked in beside them
(`src/wire/`): a person who runs `cargo install` builds them with no
schema compiler, no build script and nothing fetched. A workspace tool,
`yori-schema` (not a dependency of any shipped crate), makes them:
protox (pure Rust, MIT or Apache-2.0) compiles the schemas into
descriptors, and prost-build's `compile_fds` (Apache-2.0) writes the
code. `just protos` regenerates; `just check` regenerates into a scratch
folder and fails if anything differs from what is checked in.

Dependencies and their licences, all within D11: prost, prost-build and
prost-types (Apache-2.0); prost-reflect, protox, protox-parse and their
parser's dependencies (MIT or Apache-2.0). Only prost and prost-reflect
are in shipped crates.

## The schema check

`yori-schema check` (in `just check`) compares the descriptors of every
schema with a baseline committed at each release,
`crates/proto/released/descriptors.binpb` (no network, no tag needed).
Within a package of the same major it fails on:

- a field removed (it may only be marked `deprecated`);
- a number or name a message or an enum reserved used again, or no
  longer reserved (a range split in two is kept);
- a field's number, type, label or `oneof` changed, or a field moved into
  or out of a `oneof`;
- an enum value removed or renumbered, an enum's zero not `UNSPECIFIED`;
- a message, enum or `oneof` removed;
- one of Yori's options changed on what the baseline had: a message's
  `yori.file` or `yori.record` kind renamed, added or removed; a list's
  items' `yori.key`
  moved to another field or given up (a message with none may gain one);
  a `yori.requires` or `yori.value_requires` added, removed or changed on
  a released case or value;
- in a file schema: a repeated message field whose items haven't exactly
  one `yori.key` field; a top message (marked `yori.file`) whose kind is
  empty, whose field 1 isn't `repeated string required`, that is outside
  a `yori.files.*` package, or whose kind another top message of its
  package has; a record (marked `yori.record`) whose kind is empty, that
  is outside a `yori.files.*` package, whose kind no top message of its
  package has, or that is also a top message; a message of a
  `yori.files.*` package that nothing holds and that is neither a top
  message nor a record; a `oneof` with another field beside it in its
  message; a `oneof` case or enum value added since the baseline that is
  neither reached only through a keyed list's items, a map's values or a
  record, nor marked `yori.requires` (`yori.value_requires`).

Every schema, new or not, also fails when it isn't `syntax = "proto3";`,
on a package not named `yori.<protocol>.m<major>`, an enum whose zero
isn't `…_UNSPECIFIED`, and a `yori.key` anywhere but a singular integer,
string or bytes field, in no `oneof` (nor `optional`), of a message that
is a list's items or a map's values.

A package of a new major is compared with nothing; the major before must
still be there until the release after it (the baseline already holds
a later major of its protocol). `just schema-baseline` runs the check
first, writing nothing if it fails, then writes the new baseline at each
release, committed with the version, beside a copy of
the capability registry (`crates/proto/released/capabilities.toml`),
which the capability check compares with; the tag's release workflow
runs the check against the previous tag's baseline, then writes its own
again and fails the tag if anything changes. Each rule has a
test that makes the check fail.

## Capabilities

`crates/proto/capabilities.toml` lists each capability once: its name,
the protocol it belongs to, and the release it came in. Code names a
capability through the constant generated from it, so a name used is a
name registered (`yori_proto::capability`). The schema check refuses
removing an entry, or moving it to another protocol, within a major: it may
go only once its protocol has dropped a major (the baseline holds two of
its protocol's majors, and the schemas no longer hold the earlier). Whether each fallback still works is not a thing a tool can see in
the code: it is proven by the released runs, every scenario tagged
`released` against the major's first release and its latest one, before
each release. The capabilities 0.1.1's daemon lists today stay registered
as major 1's first, so a legacy peer and a major-1 peer read them alike.

## Golden bytes

`golden/<release>/`, in the crate that owns each message, file or
output (`crates/proto/golden/<release>/` for the client and holder
protocols' messages), keeps, for each release, encoded examples of every
message and every file kind, made by a test that writes them when asked.
Every later release of the major must read each one to the same value of
Yori's own types. 0.1.1's are captured from its
published crates and its released build before anything changes; they
prove the legacy speaker and readers byte for byte.

## Crates' own versions

At release, the release recipe compares each published crate's API with
its last published version (cargo-semver-checks, a tool fetched at release
time only) and refuses a breaking change without a minor bump, unless the
owner chose otherwise for that release, as for 0.1.2. Not in `just check`,
which needs no network.
