# yori-client's schemas

The Protocol Buffers schemas of the bodies of the files the client keeps
in a home's chat folder, `YORI_HOME/chat/`: each chat's state, the devices
its clients let in, and of each session its record of its chats, the
devices it knows, what it can't follow, the chat it keeps and the messages
a chat never opened set aside. Each file sits at the path of its package,
`yori/files/m1/…` for `yori.files.m1`, which every file kind shares: only
each file's top message sits at the package's top level, every other
message nested inside the one that uses it, so no two kinds' names clash.

`just protos` writes their Rust and descriptors into `../src/wire/`, a
private module: the client turns them into its own types where it reads
them, each kind through `src/file_body.rs`, which holds the descriptors.
`just check` refuses a change that isn't an addition within its major.
How to change or add a schema: [schemas](../../../docs/engineering/schemas.md).
