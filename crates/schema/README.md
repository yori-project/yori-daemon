# yori-schema

Yori's Protocol Buffers tooling, for every repository whose crates speak a
Yori protocol: it generates each crate's Rust and descriptors from its
schemas, generates the constants of its capability registry, and checks
that every change since the last release is an addition within its
protocol major. Published, so each repository installs it at a pinned
version and runs the same rules; the crates that speak a protocol depend
on `prost` and `prost-reflect`, never on this.

```sh
cargo install --locked yori-schema@<version>   # the version the repository pins
yori-schema generate    # write the generated files (`just protos` here)
yori-schema check       # refuse what the rules don't allow (in `just check`)
yori-schema baseline    # at each release (`just schema-baseline` here)
```

Each runs in the folder of the repository's `schemas.toml`:

```toml
# The last release's schemas and capability registry.
released = "crates/proto/released"

# Each crate's schemas, and the folder its generated files go to, which
# holds nothing else (a file no schema makes any more is removed).
[[schemas]]
source = "crates/proto/proto"
generated = "crates/proto/src/wire"
redacted_debug = [] # fully qualified messages with crate-supplied redacted Debug
separate_files = [] # import paths to emit as separate Rust files

# The capability registry, and the Rust file of its constants.
[capabilities]
registry = "crates/proto/capabilities.toml"
generated = "crates/proto/src/capability.rs"
```

A generated folder that is or holds a schema folder, or that holds a
folder, is refused: it holds generated files alone.

- `generate` compiles every `.proto` file under each `source` (protox,
  in Rust: no `protoc`), writes the Rust prost-build makes (each message
  naming itself, `prost::Name`), a `mod.rs`
  that includes each package's file, and `descriptors.binpb` (every schema
  and what it imports, with every option, without comments) into
  `generated`, and the registry's constants into the capabilities'
  `generated` file. A crate declares the folder `#[rustfmt::skip] mod
  wire;` and the constants `#[rustfmt::skip] pub mod capability;`: they
  stay as generated. The constants file has no inner doc comment, so it
  can be `include!`d too.
  To split out an area, list its import path in `separate_files`.
  The package includes the separate Rust file in the same module. This
  leaves protobuf names, descriptor bytes and the Rust paths unchanged.
- `check` makes them all again in a scratch folder and refuses any
  difference; compares every schema with the baseline's,
  `<released>/descriptors.binpb`; and compares the registry with the
  baseline's copy, `<released>/capabilities.toml`. Each refusal is a line
  naming where and what; it exits non-zero if there is any.
- `baseline` runs `check` first, and writes nothing if it refuses
  anything; then it writes those two files from the schemas and the
  registry as they are.

The rules it holds, how to change a schema and how to add a capability:
[schemas](../../docs/engineering/schemas.md).

## Yori's options

`proto/yori/options.proto` is built in and given to every schema as
`import "yori/options.proto";` (a repository's own file of that name is
refused): `(yori.file)` marks a file's top message with its kind's
name, `(yori.record)` a message written on its own inside a file of the
kind it names (nothing holds it, it is never also a top message, and its
kind holds within a major), `(yori.key)` the key of a keyed list's items,
`(yori.text)` a `bytes` field a release holds as text (an item holding
one that isn't UTF-8 is one it can't understand, kept whole),
`(yori.requires)` the required feature a `oneof` case needs and
`(yori.value_requires)` an enum value's (two options, as an extension's
name is one per package).

## Adding a rule

A rule of the schema check goes in `src/schema_check/`: one compared with
the baseline in `compare.rs` (reserved entries in `reserved.rs`, Yori's
options in `option_changes.rs`), one that holds for every schema in
`every_schema.rs` (where a key may be, `keys.rs`), one for file schemas
in `file_rules.rs` (a `oneof` alone in its message, growth only where
it is kept, with `file_types.rs`, what a file body can hold,
`top_messages.rs`, each file's top message, `records.rs`, each
record, and `texts.rs`, where `(yori.text)` may be). Yori's options are read
through `options.rs` alone. Give it a `Rule` in
`src/breach.rs`, and a test in `src/schema_check/tests.rs` that a schema
breaking it is refused and the change it allows passes. A rule of the
registry goes in `src/capabilities/`.

## Tests

`src/schema_check/tests.rs` and `src/capabilities/tests.rs` test each
rule. `tests/example_repository.rs` runs the commands on an example
repository (`tests/example/`, whose generated files `yori-schema
generate` run there makes): its checked-in files are what its schemas
make, its generated code compiles and round-trips, its descriptors keep
the options, and a hand edit, a schema change and a removal after a
baseline are each caught.

```sh
cargo nextest run -E 'package(yori-schema)'
```
