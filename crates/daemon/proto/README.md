# yori-daemon's schemas

The Protocol Buffers schemas of the files only the daemon keeps, in the
package `yori.files.m<major>`: each file sits at the path of its package,
`yori/files/m1/<kind>.proto`. Only a file's top message and its records
sit at the package's top level; every other message is nested inside the
message that uses it, so no two kinds' names clash.

`just protos` writes their Rust and descriptors into `../src/wire/`, and
`just check` refuses a change that isn't an addition within its major.
How to change or add a schema: [schemas](../../../docs/engineering/schemas.md).
