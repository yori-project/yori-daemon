//! What `file-ops` adds, on a connection: anyone but an Owner refused as a
//! value, whatever they ask and changing nothing; which refusals each
//! client reads as values; a new file that finds something at its path as
//! it ends; how much of a file a read sends; and how much an older client
//! may write.

use super::files::{asked, transfer};
use super::not_there::daemon_with_a_user;
use super::*;
use std::io::Write as _;
use std::path::Path;
use yori_proto::file_ops::{FileOpAsk, FileOpTold};
use yori_proto::{CHANNEL_CREDIT, MAX_WRITE, Refusal};

const FILE_OPS: [&str; 3] = [capability::SESSIONS, capability::NOT_THERE, capability::FILE_OPS];
/// As the releases between the two capabilities list.
const NOT_THERE_ALONE: [&str; 2] = [capability::SESSIONS, capability::NOT_THERE];

/// A request, given its id.
type Ask = Box<dyn FnOnce(u64) -> ClientMsg>;

async fn owner_listing(daemon: &Arc<Daemon>, capabilities: &[&str]) -> One {
    One::let_in_listing(daemon, LetIn::Granted(Grant::Machine), 1 << 20, capabilities).await
}

fn text(path: &Path) -> String {
    path.display().to_string()
}

/// Every request `file-ops` adds or changes, each of something it could do
/// to `file`, `folder` or beside them.
fn every_request(user: &Path) -> Vec<(&'static str, Ask)> {
    let at = |name: &str| text(&user.join(name));
    let (file, folder, new) = (at("file"), at("folder"), at("new"));
    let op = |op: Box<dyn FnOnce(u64) -> FileOpAsk>| -> Ask { Box::new(move |id| ClientMsg::FileOp(op(id))) };
    let (read, write, write_new) = (file.clone(), file.clone(), new.clone());
    let (made, made_deep, from, to) = (new.clone(), new.clone(), file.clone(), new);
    vec![
        ("CreateFile", op(Box::new(|id| FileOpAsk::CreateFile { id, path: made }))),
        ("CreateFolder", op(Box::new(|id| FileOpAsk::CreateFolder { id, path: made_deep, parents: true }))),
        ("RenamePath", op(Box::new(|id| FileOpAsk::RenamePath { id, from, to }))),
        ("DeletePath", op(Box::new(|id| FileOpAsk::DeletePath { id, path: file, recursive: false }))),
        ("DeletePath, recursive", op(Box::new(|id| FileOpAsk::DeletePath { id, path: folder, recursive: true }))),
        ("ReadFile, whole", op(Box::new(|id| FileOpAsk::ReadFile { id, path: read, max_bytes: 0 }))),
        ("WriteFile, new", op(Box::new(|id| FileOpAsk::WriteFileNew { id, path: write_new, size: 1 }))),
        ("WriteFile", Box::new(|id| ClientMsg::WriteFile { id, path: write, size: 1, unchanged: None })),
    ]
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[tokio::test]
async fn anyone_but_an_owner_is_refused_every_file_operation_and_nothing_changes() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    std::fs::write(user.join("file"), "kept").unwrap();
    std::fs::create_dir(user.join("folder")).unwrap();
    std::fs::write(user.join("folder/inside"), "kept").unwrap();
    for role in [Role::Editor, Role::Viewer] {
        let let_in = || LetIn::Granted(Grant::sessions([(1, role)]));
        let mut reads_values = One::let_in_listing(&daemon, let_in(), 1 << 20, &FILE_OPS).await;
        for (what, ask) in every_request(&user) {
            let answer = reads_values.ask(ask).await;
            let not_allowed = matches!(answer, ServerMsg::Refused { refusal: Refusal::NotAllowed, .. });
            assert!(not_allowed, "{role:?}, {what}: {answer:?}");
        }
        let mut older = One::let_in_listing(&daemon, let_in(), 1 << 20, &NOT_THERE_ALONE).await;
        for (what, ask) in every_request(&user) {
            let answer = older.ask(ask).await;
            let in_words = matches!(&answer, ServerMsg::Error { message, .. } if message.contains("only an owner"));
            assert!(in_words, "{role:?}, an older client, {what}: {answer:?}");
        }
    }
    assert_eq!(names_in(&user), ["file", "folder"]);
    assert_eq!(std::fs::read_to_string(user.join("file")).unwrap(), "kept");
    assert_eq!(names_in(&user.join("folder")), ["inside"]);
}

/// A client that lists `not-there` alone was built when a write's refusals
/// were all words: it would take a value as no answer to a write.
#[tokio::test]
async fn a_write_that_finds_no_folder_is_told_as_a_value_only_to_a_client_that_lists_file_ops() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let missing = user.join("missing");
    let write = |id| ClientMsg::WriteFile { id, path: "missing/file".into(), size: 1, unchanged: None };
    let answer = owner_listing(&daemon, &NOT_THERE_ALONE).await.ask(write).await;
    let words = format!("there is nothing at {}", missing.display());
    assert!(matches!(&answer, ServerMsg::Error { message, .. } if *message == words), "{answer:?}");
    let answer = owner_listing(&daemon, &FILE_OPS).await.ask(write).await;
    let ServerMsg::Refused { refusal: Refusal::NotThere { path }, .. } = answer else { panic!("{answer:?}") };
    assert_eq!(path, text(&missing));
}

#[tokio::test]
async fn an_owner_is_told_what_stops_a_file_operation_as_a_value() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let mut kai = owner_listing(&daemon, &FILE_OPS).await;
    std::fs::create_dir(user.join("folder")).unwrap();
    std::fs::write(user.join("folder/inside"), "").unwrap();
    let there = kai.ask(|id| ClientMsg::FileOp(FileOpAsk::CreateFile { id, path: "folder".into() })).await;
    let ServerMsg::Refused { refusal: Refusal::AlreadyExists { path }, .. } = there else { panic!("{there:?}") };
    assert_eq!(path, text(&user.join("folder")));
    let delete =
        |recursive| move |id| ClientMsg::FileOp(FileOpAsk::DeletePath { id, path: "folder".into(), recursive });
    let full = kai.ask(delete(false)).await;
    let ServerMsg::Refused { refusal: Refusal::NotEmpty { path }, .. } = full else { panic!("{full:?}") };
    assert_eq!(path, text(&user.join("folder")));
    assert!(matches!(kai.ask(delete(true)).await, ServerMsg::Done { .. }));
    let gone = kai.ask(delete(true)).await;
    assert!(matches!(gone, ServerMsg::Refused { refusal: Refusal::NotThere { .. }, .. }), "{gone:?}");
    let made = kai.ask(|id| ClientMsg::FileOp(FileOpAsk::CreateFile { id, path: "file".into() })).await;
    assert!(matches!(made, ServerMsg::FileOp(FileOpTold::CreatedFile { .. })), "{made:?}");
}

/// The channel an upload `ask` opened, with the daemon ready for its bytes.
async fn ready(one: &mut One, ask: impl FnOnce(u64) -> ClientMsg) -> u16 {
    let id = asked(one, ask).await;
    loop {
        match one.told().await {
            (channel, ServerMsg::Ready { id: ready }) if ready == id => return channel,
            (_, msg) if msg.id() == Some(id) => panic!("refused: {msg:?}"),
            _ => {}
        }
    }
}

/// How the transfer on `channel` failed.
async fn failed(one: &mut One, channel: u16) -> (String, Option<Refusal>) {
    loop {
        match one.told().await {
            (on, ServerMsg::Failed { message, refusal }) if on == channel => return (message, refusal),
            (on, ServerMsg::Written { file }) if on == channel => panic!("written: {file:?}"),
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_new_file_that_finds_something_at_its_path_as_it_ends_says_so_as_a_value() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let new = user.join("new");
    for (capabilities, told) in [(&FILE_OPS[..], true), (&NOT_THERE_ALONE[..], false)] {
        let mut kai = owner_listing(&daemon, capabilities).await;
        let write = |id| ClientMsg::FileOp(FileOpAsk::WriteFileNew { id, path: "new".into(), size: 4 });
        let channel = ready(&mut kai, write).await;
        std::fs::write(&new, "theirs").unwrap();
        kai.send(channel, &ClientMsg::Data(Bytes::from_static(b"mine"))).await;
        let (message, refusal) = failed(&mut kai, channel).await;
        assert_eq!(message, format!("{} already exists", new.display()));
        assert_eq!(refusal, told.then(|| Refusal::AlreadyExists { path: text(&new) }));
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "theirs");
        assert_eq!(names_in(&user), ["new"], "no temporary file is left");
        std::fs::remove_file(&new).unwrap();
    }
}

#[tokio::test]
async fn a_read_up_to_a_limit_is_cut_only_where_the_file_has_more() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    std::fs::write(user.join("ten"), "0123456789").unwrap();
    let mut kai = owner_listing(&daemon, &FILE_OPS).await;
    for (max_bytes, bytes, cut) in
        [(1, "0", true), (9, "012345678", true), (10, "0123456789", false), (11, "0123456789", false)]
    {
        let read = |id| ClientMsg::FileOp(FileOpAsk::ReadFile { id, path: "ten".into(), max_bytes });
        let id = asked(&mut kai, read).await;
        let (_, said) = transfer(&mut kai, id).await;
        assert_eq!(said, [ServerMsg::Data(Bytes::from(bytes)), ServerMsg::ReadEnded { cut }], "at most {max_bytes}");
    }
}

/// The file grows while the read waits for credit: a whole read is of the
/// file as it was opened, so it ends, and wasn't cut.
#[tokio::test]
async fn a_whole_read_of_a_file_still_being_written_to_ends_where_it_was_opened() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let size = 2 * CHANNEL_CREDIT as usize;
    std::fs::write(user.join("log"), vec![b'a'; size]).unwrap();
    let mut kai = owner_listing(&daemon, &FILE_OPS).await;
    let id =
        asked(&mut kai, |id| ClientMsg::FileOp(FileOpAsk::ReadFile { id, path: "log".into(), max_bytes: 0 })).await;
    let channel = loop {
        if let (channel, ServerMsg::Reading { id: reading, file }) = kai.told().await {
            assert_eq!((reading, file.size), (id, size as u64));
            break channel;
        }
    };
    let mut log = std::fs::File::options().append(true).open(user.join("log")).unwrap();
    log.write_all(&vec![b'b'; size]).unwrap();
    let mut read = Vec::new();
    loop {
        let (on, msg) = kai.told().await;
        if on != channel {
            continue;
        }
        let granted = u32::try_from(msg.credited()).unwrap();
        match msg {
            ServerMsg::Data(piece) => read.extend_from_slice(&piece),
            ServerMsg::ReadEnded { cut } => {
                assert!(!cut, "what came since isn't of the file as opened");
                break;
            }
            other => panic!("{other:?}"),
        }
        kai.send(channel, &ClientMsg::Credit { bytes: granted }).await;
    }
    assert!(read == vec![b'a'; size], "{} bytes of {size}", read.len());
}

#[tokio::test]
async fn a_client_without_file_ops_still_writes_at_most_8_mib() {
    let home = Scratch::new();
    let (daemon, user) = daemon_with_a_user(&home).await;
    let write = |size| move |id| ClientMsg::WriteFile { id, path: "big".into(), size, unchanged: None };
    let mut older = owner_listing(&daemon, &NOT_THERE_ALONE).await;
    let answer = older.ask(write(MAX_WRITE + 1)).await;
    assert!(matches!(&answer, ServerMsg::Error { message, .. } if message.contains("too big to write")), "{answer:?}");
    assert_eq!(names_in(&user), Vec::<String>::new());
    let channel = ready(&mut older, write(MAX_WRITE)).await;
    older.send(channel, &ClientMsg::Close).await;
    let mut kai = owner_listing(&daemon, &FILE_OPS).await;
    let channel = ready(&mut kai, write(MAX_WRITE + 1)).await;
    kai.send(channel, &ClientMsg::Close).await;
}
