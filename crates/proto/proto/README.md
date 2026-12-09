# yori-proto's schemas

The Protocol Buffers schemas of the protocols `yori-proto` owns (the
client and holder protocols) and of the bodies of the files Yori keeps.
Each file sits at the path of its package, `yori.<protocol>.m<major>`:
`yori/client/m1/<topic>.proto`, `yori/holder/m1/…`, file schemas in
`yori/files/m1/…`. A crate that owns a kind of file keeps that kind's
schema itself, as the daemon does its state files.

`just protos` writes their Rust and descriptors into `../src/wire/`, and
`just check` refuses a change that isn't an addition within its major.
How to change or add a schema: [schemas](../../../docs/engineering/schemas.md).
