# yori-daemon's schemas

The Protocol Buffers schemas of the bodies of the files the daemon keeps
in `YORI_HOME/state/`: the restart file, the terminals' records, the
sessions file, each exited terminal's last screen, the files of each
chat it relays, the structure file, and each session's history. Each
file sits at the path of its package, `yori/files/m1/…` for
`yori.files.m1`, which every file kind shares: only each file's top
message and its records sit at the package's top level, every other
message nested inside the one that uses it, so no two kinds' names clash.

`just protos` writes their Rust and descriptors into `../src/wire/`, a
private module: the daemon turns them into its own types where it reads
them, each kind through `src/file_body.rs`, which holds the descriptors
and the checks every conversion makes. `just check` refuses a change that
isn't an addition within its major. How to change or add a schema: [schemas](../../../docs/engineering/schemas.md).
