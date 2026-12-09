# yori-daemon's schemas

The Protocol Buffers schemas of the bodies of the files the daemon keeps
in `YORI_HOME/state/`: the files of each chat it relays. Each file sits at
the path of its package, `yori/files/m1/…` for `yori.files.m1`.

`just protos` writes their Rust and descriptors into `../src/wire/`, a
private module: the daemon turns them into its own types where it reads
them. `just check` refuses a change that isn't an addition within its
major. How to change or add a schema: [schemas](../../../docs/engineering/schemas.md).
