//! Exec, files and put in major 1: an owner runs a command, writes, reads,
//! edits and lists files and puts one into a terminal, each transfer on a
//! channel of its own as in legacy, and more than a channel's credit
//! each way; a member of either role is refused each request an owner of
//! the machine alone may make, in legacy's words; an editor who drives a
//! terminal puts a file into it, and a viewer puts nothing.

use super::roles::{api_with_two, refused_in_each};
use super::*;
use yori_proto::{CHANNEL_CREDIT, EntryKind, ExecEnd, Replace, Stream, credit_for};

/// What a transfer said on its channel, from the message answering
/// request `id` to the one that ends it: the channel, and the messages.
pub(super) async fn transfer(one: &mut One, id: u64) -> (u16, Vec<ServerMsg>) {
    let channel = loop {
        let (channel, msg) = one.told().await;
        if channel != 0 && msg.id() == Some(id) {
            break channel;
        }
        assert!(msg.id() != Some(id), "refused: {msg:?}");
    };
    let mut said = Vec::new();
    loop {
        let (on, msg) = one.told().await;
        if on != channel {
            continue;
        }
        let ends = msg.ends_transfer();
        said.push(msg);
        if ends {
            one.send(channel, &ClientMsg::Close).await;
            return (channel, said);
        }
    }
}

/// Ask `msg` on channel 0 with the next id: that id.
pub(super) async fn asked(one: &mut One, msg: impl FnOnce(u64) -> ClientMsg) -> u64 {
    one.next += 1;
    let id = one.next;
    one.send(0, &msg(id)).await;
    id
}

#[tokio::test]
async fn an_owner_runs_a_command_in_major_1_its_output_on_a_channel_of_its_own() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let exec = |id| ClientMsg::Exec {
        id,
        argv: vec!["sh".into(), "-c".into(), "printf out; printf err >&2; exit 3".into()],
        cwd: None,
        env: Vec::new(),
        stdin: None,
        timeout: None,
    };
    let id = asked(&mut kai, exec).await;
    let (_, said) = transfer(&mut kai, id).await;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    for msg in &said {
        match msg {
            ServerMsg::ExecOutput { stream: Stream::Stdout, bytes } => stdout.extend_from_slice(bytes),
            ServerMsg::ExecOutput { stream: Stream::Stderr, bytes } => stderr.extend_from_slice(bytes),
            _ => {}
        }
    }
    assert_eq!((stdout.as_slice(), stderr.as_slice()), (&b"out"[..], &b"err"[..]));
    let ended = ExecEnd { code: Some(3), signal: None, timed_out: false, stdout_cut: false, stderr_cut: false };
    assert_eq!(said.last(), Some(&ServerMsg::ExecEnded(ended)));
}

#[tokio::test]
async fn an_owner_writes_reads_edits_and_lists_files_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let folder = home.0.join("files");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("note").display().to_string();

    let id = asked(&mut kai, |id| ClientMsg::WriteFile { id, path: path.clone(), size: 5, unchanged: None }).await;
    let channel = loop {
        if let (channel, ServerMsg::Ready { id: ready }) = kai.told().await {
            assert_eq!(ready, id);
            break channel;
        }
    };
    kai.send(channel, &ClientMsg::Data(Bytes::from_static(b"hello"))).await;
    let written = loop {
        if let (on, ServerMsg::Written { file }) = kai.told().await {
            assert_eq!(on, channel);
            break file;
        }
    };
    kai.send(channel, &ClientMsg::Close).await;
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");

    let id = asked(&mut kai, |id| ClientMsg::ReadFile { id, path: path.clone() }).await;
    let (_, said) = transfer(&mut kai, id).await;
    assert_eq!(said, [ServerMsg::Data(Bytes::from_static(b"hello")), ServerMsg::ReadEnded { cut: false }]);

    let edits = vec![Replace { old: "hello".into(), new: "howdy".into() }];
    let edit = |id| ClientMsg::EditFile { id, path: path.clone(), edits, unchanged: Some(written.stamp()) };
    let edited = kai.ask(edit).await;
    assert!(matches!(&edited, ServerMsg::Edited { file, .. } if file.size == 5), "{edited:?}");
    assert_eq!(std::fs::read(&path).unwrap(), b"howdy");

    let list = |id| ClientMsg::ListFolder { id, path: folder.display().to_string() };
    let ServerMsg::Listing { entries, cut: false, .. } = kai.ask(list).await else { panic!("not listed") };
    assert_eq!(
        entries.iter().map(|e| (e.name.as_str(), e.kind, e.size)).collect::<Vec<_>>(),
        [("note", EntryKind::File, 5)]
    );
}

/// How many bytes each upload message carries.
const UPLOAD_PIECE: usize = 64 << 10;

/// A file three times a channel's credit, each way: an upload sends only
/// as much as the daemon has granted back, and a read's bytes keep coming
/// only as this client grants them, so credit flows both ways in major 1.
#[tokio::test]
async fn an_owner_writes_and_reads_a_file_bigger_than_a_channels_credit_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut kai = One::owner(&daemon).await;
    let size = 3 * CHANNEL_CREDIT as usize;
    let bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    let path = home.0.join("big").display().to_string();

    let write = |id| ClientMsg::WriteFile { id, path: path.clone(), size: size as u64, unchanged: None };
    let id = asked(&mut kai, write).await;
    let channel = loop {
        if let (channel, ServerMsg::Ready { id: ready }) = kai.told().await {
            assert_eq!(ready, id);
            break channel;
        }
    };
    let mut credit = CHANNEL_CREDIT as usize;
    for piece in bytes.chunks(UPLOAD_PIECE) {
        while credit < credit_for(piece.len()) {
            if let (on, ServerMsg::Credit { bytes }) = kai.told().await {
                assert_eq!(on, channel);
                credit += bytes as usize;
            }
        }
        credit -= credit_for(piece.len());
        kai.send(channel, &ClientMsg::Data(Bytes::copy_from_slice(piece))).await;
    }
    let written = loop {
        match kai.told().await {
            (on, ServerMsg::Written { file }) if on == channel => break file,
            (on, ServerMsg::Failed { message, .. }) if on == channel => panic!("{message}"),
            _ => {}
        }
    };
    kai.send(channel, &ClientMsg::Close).await;
    assert_eq!(written.size, size as u64);
    assert!(std::fs::read(&path).unwrap() == bytes, "written otherwise");

    let id = asked(&mut kai, |id| ClientMsg::ReadFile { id, path: path.clone() }).await;
    let channel = loop {
        if let (channel, ServerMsg::Reading { id: reading, .. }) = kai.told().await {
            assert_eq!(reading, id);
            break channel;
        }
    };
    let mut read = Vec::new();
    loop {
        let (on, msg) = kai.told().await;
        if on != channel {
            continue;
        }
        let granted = msg.credited();
        match msg {
            ServerMsg::Data(piece) => read.extend_from_slice(&piece),
            ServerMsg::ReadEnded { cut } => {
                assert!(!cut, "cut");
                break;
            }
            other => panic!("{other:?}"),
        }
        kai.send(channel, &ClientMsg::Credit { bytes: u32::try_from(granted).unwrap() }).await;
    }
    kai.send(channel, &ClientMsg::Close).await;
    assert!(read == bytes, "read otherwise: {} bytes of {size}", read.len());
}

#[tokio::test]
async fn an_owner_puts_a_file_into_a_terminal_in_major_1_and_a_viewer_puts_none() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    let mut kai = One::owner(&daemon).await;
    put_abc(&mut kai).await;

    let [legacy, one] = refused_in_each(&daemon, api.id, Role::Viewer, PUT).await;
    assert!(one.contains("driv"), "{one}");
    assert_eq!(one, legacy);
}

#[tokio::test]
async fn an_editor_who_drives_a_terminal_puts_a_file_into_it_in_major_1() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    let mut bob = One::member(&daemon, api.id, Role::Editor).await;
    let me = bob.welcome.client_id;
    let attach = |id| ClientMsg::Attach { id, terminal: "api/1".into(), cols: 80, rows: 24 };
    let id = asked(&mut bob, attach).await;
    let channel = loop {
        if let (channel, ServerMsg::Attached { id: attached, .. }) = bob.told().await {
            assert_eq!(attached, id);
            break channel;
        }
    };
    bob.until_on(channel, |m| matches!(m, ServerMsg::Presence(p) if p.driver == Some(me))).await;
    put_abc(&mut bob).await;
}

/// `Put` of `shot.txt`, three bytes, into `api/1`.
const PUT: fn(u64) -> ClientMsg =
    |id| ClientMsg::Put { id, terminal: "api/1".into(), name: "shot.txt".into(), size: 3 };

/// Put `abc` into `api/1` as `one`: put, and every byte where the daemon
/// says it wrote them.
async fn put_abc(one: &mut One) {
    let id = asked(one, PUT).await;
    let channel = loop {
        match one.told().await {
            (channel, ServerMsg::Ready { id: ready }) if ready == id => break channel,
            (0, ServerMsg::Error { id: Some(refused), message }) if refused == id => panic!("refused: {message}"),
            _ => {}
        }
    };
    one.send(channel, &ClientMsg::Data(Bytes::from_static(b"abc"))).await;
    let file = loop {
        if let (_, ServerMsg::Written { file }) = one.told().await {
            break file;
        }
    };
    assert!(file.path.ends_with("/shot.txt"), "{}", file.path);
    assert_eq!(std::fs::read(&file.path).unwrap(), b"abc");
}

/// Each request an owner of the machine alone may make, asked on
/// channel 0.
const OWNERS_ALONE: [fn(u64) -> ClientMsg; 9] = [
    |id| ClientMsg::Exec { id, argv: vec!["true".into()], cwd: None, env: Vec::new(), stdin: None, timeout: None },
    |id| ClientMsg::ReadFile { id, path: "/etc/hostname".into() },
    |id| ClientMsg::WriteFile { id, path: "note".into(), size: 1, unchanged: None },
    |id| ClientMsg::EditFile { id, path: "note".into(), edits: Vec::new(), unchanged: None },
    |id| ClientMsg::ListFolder { id, path: "/".into() },
    |id| ClientMsg::Worktrees { id },
    |id| ClientMsg::RemoveWorktree { id, path: "/w".into(), force: false, delete_branch: false },
    |id| ClientMsg::Update { id, version: None },
    |id| ClientMsg::LastUpdate { id },
];

#[tokio::test]
async fn an_editor_and_a_viewer_are_refused_what_an_owner_alone_may_do_in_major_1_as_in_legacy() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let (_alice, api) = api_with_two(&home, &daemon).await;
    for role in [Role::Editor, Role::Viewer] {
        for (n, msg) in OWNERS_ALONE.into_iter().enumerate() {
            let [legacy, one] = refused_in_each(&daemon, api.id, role, msg).await;
            assert!(one.contains("owner"), "{role:?}, request {n}: {one}");
            assert_eq!(one, legacy, "{role:?}, request {n}");
        }
    }
}
