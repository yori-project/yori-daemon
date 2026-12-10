//! The structure documents through the daemon: edits ordered and told to every
//! subscriber, so a snapshot plus its events equals a fresh one; who may change
//! a session's layout and who is sent the pins; a pane going with its terminal
//! and a structure with its session; and `state/structure.state` across a
//! planned restart, newer, needing a feature this build lacks, damaged,
//! missing, and written by a later release. Only a shared
//! session has a structure: each test of one shares it first ([`share`]), and
//! the last tests here are the two homes': a solo session refusing every edit,
//! the shared fact following who has a role, a shared session's first tabs
//! from an Owner, its structure dropped when it goes solo, and a solo
//! session's tabs dropped from the file when the daemon starts.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::structure::body::{SessionTabs, StructureFile};
use yori_daemon::{Config, Daemon, Grant, Launch, structure, version};
use yori_net::DeviceKey;
use yori_proto::{
    self as proto, Arrange, Axis, Change, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, Part, PinEdit, Pinned, Pins,
    Role, ServerMsg, SessionInfo, Tab,
};

use crate::support;
use support::eventually;

const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home `/tmp/yori-XXXXXX`, deleted on drop once its
/// daemons have stopped writing.
struct Scratch(PathBuf, Vec<Arc<Daemon>>);

impl Scratch {
    fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        Scratch(PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap()), Vec::new())
    }

    async fn daemon(&mut self, build: &str) -> Arc<Daemon> {
        let config = Config::new(Some(self.0.clone()), None, version::info(build), Launch::InProcess);
        let d = Daemon::start(config).await.unwrap();
        self.1.push(d.clone());
        d
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for d in &self.1 {
            d.stop_writing();
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Client {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next_id: u64,
    /// What its subscription says: the last snapshot and every event since.
    sessions: Vec<SessionInfo>,
    pins: Option<Pins>,
    changes: Vec<Change>,
}

impl Client {
    async fn connect(daemon: &Arc<Daemon>, grant: Grant) -> Client {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        Client::over(ours).await
    }

    /// A connection of `key`, as the trust store lets it in.
    async fn trusted(daemon: &Arc<Daemon>, key: &yori_net::PublicKey) -> Client {
        let admission = daemon.admit(key).expect("a key the trust store lets in");
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve_admitted(r, w, admission));
        Client::over(ours).await
    }

    async fn over(ours: DuplexStream) -> Client {
        let (r, w) = tokio::io::split(ours);
        let mut c = Client {
            rd: proto::reader(r),
            wr: proto::writer(w),
            next_id: 1,
            sessions: Vec::new(),
            pins: None,
            changes: Vec::new(),
        };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: "alice".into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => assert!(w.capabilities.iter().any(|c| c == "structure"), "{w:?}"),
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    async fn owner(daemon: &Arc<Daemon>) -> Client {
        Client::connect(daemon, Grant::Machine).await
    }

    async fn member(daemon: &Arc<Daemon>, session: &str, role: Role) -> Client {
        let id = daemon.session_id(session).expect("no such session");
        Client::connect(daemon, Grant::sessions([(id, role)])).await
    }

    /// The next message on channel 0, taken into its listing.
    async fn next(&mut self) -> ServerMsg {
        loop {
            let (channel, msg) = timeout(WAIT, proto::recv_on::<_, ServerMsg>(&mut self.rd))
                .await
                .expect("timed out waiting for the daemon")
                .unwrap()
                .expect("the daemon hung up");
            if channel != 0 {
                continue;
            }
            match &msg {
                ServerMsg::Snapshot { sessions, pins, .. } => {
                    (self.sessions, self.pins) = (sessions.clone(), pins.clone())
                }
                ServerMsg::Event { change, .. } => {
                    change.apply(&mut self.sessions);
                    change.apply_pins(&mut self.pins);
                    self.changes.push(change.clone());
                }
                _ => {}
            }
            return msg;
        }
    }

    /// Ask, and wait for the answer to it: events meanwhile are taken in.
    async fn ask(&mut self, msg: impl FnOnce(u64) -> ClientMsg) -> ServerMsg {
        let id = self.next_id;
        self.next_id += 1;
        proto::send_on(&mut self.wr, 0, &msg(id)).await.unwrap();
        loop {
            let answer = self.next().await;
            if answer.id() == Some(id) {
                return answer;
            }
        }
    }

    async fn subscribe(&mut self) {
        let answer = self.ask(|id| ClientMsg::Subscribe { id, session: None, after: None }).await;
        assert!(matches!(answer, ServerMsg::Snapshot { .. }), "{answer:?}");
    }

    /// A new session `name` (a folder of that name in `home`) running `cat`.
    async fn create(&mut self, home: &Path, name: &str) {
        let folder = home.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let cwd = Some(folder.display().to_string());
        let command = Some(vec!["cat".to_string()]);
        let answer = self
            .ask(|id| ClientMsg::Create {
                id,
                name: None,
                command,
                cwd,
                cols: 80,
                rows: 24,
                keep: None,
                conversation: None,
            })
            .await;
        assert!(matches!(answer, ServerMsg::Created { .. }), "{answer:?}");
    }

    async fn start_in(&mut self, session: &str) {
        let command = Some(vec!["cat".to_string()]);
        let start = |id| ClientMsg::Start {
            id,
            session: session.into(),
            name: None,
            command,
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        };
        let answer = self.ask(start).await;
        assert!(matches!(answer, ServerMsg::Created { .. }), "{answer:?}");
    }

    async fn arrange(&mut self, session: &str, edit: Arrange) -> Result<(), String> {
        match self.ask(|id| ClientMsg::Arrange { id, session: session.into(), edit }).await {
            ServerMsg::Done { .. } => Ok(()),
            ServerMsg::Error { message, .. } => Err(message),
            other => panic!("expected Done, got {other:?}"),
        }
    }

    async fn edit_pins(&mut self, edit: PinEdit) -> Result<(), String> {
        match self.ask(|id| ClientMsg::EditPins { id, edit }).await {
            ServerMsg::Done { .. } => Ok(()),
            ServerMsg::Error { message, .. } => Err(message),
            other => panic!("expected Done, got {other:?}"),
        }
    }

    /// A fresh snapshot: sessions and pins as the daemon has them now.
    async fn fresh(&mut self) -> (Vec<SessionInfo>, Option<Pins>) {
        self.subscribe().await;
        (self.sessions.clone(), self.pins.clone())
    }

    fn session(&self, name: &str) -> &SessionInfo {
        self.sessions.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no session {name}"))
    }

    fn terminal(&self, session: &str, number: u32) -> u64 {
        self.session(session).terminals.iter().find(|t| t.number == number).expect("no such terminal").id
    }

    /// Wait until its listing passes `done`.
    async fn until(&mut self, done: impl Fn(&Client) -> bool) {
        while !done(self) {
            self.next().await;
        }
    }
}

/// Share `session`: a person other than the machine's owners has a role in
/// it (a keyed connection of a Viewer, as the harness's people are), so it
/// keeps a structure. The connection is returned, to keep.
async fn share(d: &Arc<Daemon>, session: &str) -> Client {
    Client::member(d, session, Role::Viewer).await
}

/// One tab of one pane showing `terminal`.
fn tab(id: u64, terminal: u64) -> Tab {
    Tab { id, parts: vec![Part::Pane { id: id + 1, terminal }] }
}

#[tokio::test]
async fn edits_reach_every_subscriber_in_order_and_a_snapshot_plus_its_events_is_a_fresh_one() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut laptop = Client::owner(&d).await;
    laptop.create(&home.0, "api").await;
    laptop.start_in("api").await;
    let _kai = share(&d, "api").await;
    let mut desktop = Client::owner(&d).await;
    desktop.subscribe().await;
    assert!(desktop.session("api").structure.tabs.is_empty(), "no tabs before an app opens it");
    laptop.subscribe().await;
    let (one, two) = (laptop.terminal("api", 1), laptop.terminal("api", 2));

    laptop.arrange("api", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap();
    desktop
        .arrange("api", Arrange::Split { pane: 11, axis: Axis::Right, split: 20, new: 21, terminal: two })
        .await
        .unwrap();
    laptop.until(|c| c.session("api").structure.tabs.first().is_some_and(|t| t.parts.len() == 3)).await;
    desktop.until(|c| c.session("api").structure.tabs.first().is_some_and(|t| t.parts.len() == 3)).await;
    let expected = vec![
        Part::Split { id: 20, axis: Axis::Right, ratio: 5000 },
        Part::Pane { id: 11, terminal: one },
        Part::Pane { id: 21, terminal: two },
    ];
    assert_eq!(laptop.session("api").structure.tabs[0].parts, expected);
    // Each change came as a structure event, after the terminal it shows.
    assert!(desktop.changes.iter().any(|c| matches!(c, Change::Structure { .. })), "{:?}", desktop.changes);
    let (told_laptop, told_desktop) = (laptop.sessions.clone(), desktop.sessions.clone());
    let mut third = Client::owner(&d).await;
    let (fresh, _) = third.fresh().await;
    assert_eq!(told_laptop, fresh);
    assert_eq!(told_desktop, fresh);
    // A refused edit is told to the one who asked only, and changes nothing.
    let refused = laptop.arrange("api", Arrange::Begin { tabs: vec![tab(30, two)] }).await.unwrap_err();
    assert_eq!(refused, "api has its tabs already: it keeps those");
    assert_eq!(third.fresh().await.0, fresh);
}

#[tokio::test]
async fn a_viewer_sees_the_layout_but_only_owners_and_editors_change_it() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.create(&home.0, "pair").await;
    alice.start_in("pair").await;
    alice.subscribe().await;
    let (one, two) = (alice.terminal("pair", 1), alice.terminal("pair", 2));
    let mut vera = Client::member(&d, "pair", Role::Viewer).await;
    alice.until(|c| c.session("pair").shared).await;
    alice.arrange("pair", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap();

    vera.subscribe().await;
    assert_eq!(vera.session("pair").structure.tabs, vec![tab(10, one)], "a viewer sees the tabs");
    let refused = vera.arrange("pair", Arrange::ClosePane { pane: 11 }).await.unwrap_err();
    assert_eq!(refused, "only owners and editors change pair's layout");
    let mut kai = Client::member(&d, "pair", Role::Editor).await;
    kai.arrange("pair", Arrange::AddTab { tab: 40, pane: 41, terminal: two, before: None }).await.unwrap();
    vera.until(|c| c.session("pair").structure.tabs.len() == 2).await;
}

#[tokio::test]
async fn a_member_is_sent_no_pins_and_no_structure_of_a_session_they_cant_see() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.create(&home.0, "pair").await;
    alice.create(&home.0, "private").await;
    alice.subscribe().await;
    let (pair, private) = (alice.terminal("pair", 1), alice.terminal("private", 1));
    let _vera = share(&d, "private").await;
    let _ben = share(&d, "pair").await;
    alice.arrange("private", Arrange::Begin { tabs: vec![tab(10, private)] }).await.unwrap();
    alice
        .edit_pins(PinEdit::Pin { pin: 1, path: home.0.join("pair").display().to_string(), before: None })
        .await
        .unwrap();
    alice.until(|c| c.pins.as_ref().is_some_and(|p| p.pinned.len() == 1)).await;

    let mut kai = Client::member(&d, "pair", Role::Editor).await;
    kai.subscribe().await;
    assert_eq!(kai.pins, None, "a member is sent no pins");
    assert_eq!(kai.sessions.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["pair"]);
    // Changes to the pins and to a session he can't see reach him not at
    // all; one to his session does, after them.
    alice
        .edit_pins(PinEdit::Pin { pin: 2, path: home.0.join("private").display().to_string(), before: None })
        .await
        .unwrap();
    alice.arrange("private", Arrange::CloseTab { tab: 10 }).await.unwrap();
    alice.arrange("pair", Arrange::Begin { tabs: vec![tab(30, pair)] }).await.unwrap();
    kai.until(|c| !c.session("pair").structure.tabs.is_empty()).await;
    let pair_id = kai.session("pair").id;
    assert!(kai.changes.iter().all(|c| c.session() == Some(pair_id)), "{:?}", kai.changes);
    // And he may not change them.
    let refused = kai.edit_pins(PinEdit::Unpin { item: 1 }).await.unwrap_err();
    assert_eq!(refused, "only an owner of this machine can pin its folders");
    // A pane may show only the session's own terminals.
    let refused = alice.arrange("pair", Arrange::Show { pane: 31, terminal: private }).await.unwrap_err();
    assert!(refused.starts_with("there is no terminal"), "{refused}");
}

#[tokio::test]
async fn a_pin_is_a_folder_as_resolved() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.subscribe().await;
    let real = home.0.join("src").join("api");
    std::fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink(&real, home.0.join("api-link")).unwrap();
    std::fs::write(home.0.join("notes.md"), "x").unwrap();
    alice
        .edit_pins(PinEdit::Pin { pin: 1, path: home.0.join("api-link").display().to_string(), before: None })
        .await
        .unwrap();
    alice.until(|c| c.pins.as_ref().is_some_and(|p| !p.pinned.is_empty())).await;
    let resolved = std::fs::canonicalize(&real).unwrap().display().to_string();
    assert_eq!(
        alice.pins.as_ref().unwrap().pinned,
        vec![Pinned::Pin(yori_proto::Pin { id: 1, path: resolved.clone() })]
    );
    // The same folder by its real path: pinned already.
    let again = alice.edit_pins(PinEdit::Pin { pin: 2, path: resolved.clone(), before: None }).await.unwrap_err();
    assert_eq!(again, format!("{resolved} is pinned already"));
    let file =
        alice.edit_pins(PinEdit::Pin { pin: 3, path: home.0.join("notes.md").display().to_string(), before: None });
    assert!(file.await.unwrap_err().ends_with("isn't a folder"));
    let missing =
        alice.edit_pins(PinEdit::Pin { pin: 4, path: home.0.join("gone").display().to_string(), before: None });
    assert!(missing.await.unwrap_err().starts_with("there is nothing at"));
}

#[tokio::test]
async fn a_pane_goes_with_its_terminal_and_a_structure_with_its_session() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.create(&home.0, "api").await;
    alice.start_in("api").await;
    alice.subscribe().await;
    let (one, two) = (alice.terminal("api", 1), alice.terminal("api", 2));
    let _kai = share(&d, "api").await;
    alice.arrange("api", Arrange::Begin { tabs: vec![tab(10, one), tab(20, two)] }).await.unwrap();
    // Ended, a terminal's pane stays (panes don't vanish); removed, it goes.
    let address = "api/2".to_string();
    alice.ask(|id| ClientMsg::Kill { id, terminal: address }).await;
    alice
        .until(|c| {
            c.session("api").terminals.iter().any(|t| matches!(t.state, yori_proto::TerminalState::Exited { .. }))
        })
        .await;
    assert_eq!(alice.session("api").structure.tabs.len(), 2);
    alice.ask(|id| ClientMsg::Remove { id, terminal: "api/2".into() }).await;
    alice.until(|c| c.session("api").structure.tabs.len() == 1).await;
    let late = alice.arrange("api", Arrange::CloseTab { tab: 20 }).await.unwrap_err();
    assert_eq!(late, "that tab was closed with its last pane: its terminal api/2 was removed");
    // The file keeps it, then the session's structure goes with it.
    let saved = until_saved(&home.0, |f| f.sessions.len() == 1 && f.sessions[0].1.shown.len() == 1).await;
    assert_eq!(saved.sessions[0].1.shown, vec![tab(10, one)]);
    alice.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
    alice
        .until(|c| c.session("api").terminals.iter().all(|t| !matches!(t.state, yori_proto::TerminalState::Running)))
        .await;
    alice.ask(|id| ClientMsg::Remove { id, terminal: "api".into() }).await;
    alice.until(|c| c.sessions.is_empty()).await;
    until_saved(&home.0, |f| f.sessions.is_empty()).await;
}

/// Each session's tabs a structure file shows.
fn shown(file: &StructureFile) -> Vec<(u64, Vec<Tab>)> {
    file.sessions.iter().map(|(id, tabs)| (*id, tabs.shown.clone())).collect()
}

/// The structure file once it passes `done`: written a moment after a change.
async fn until_saved(home: &Path, done: impl Fn(&StructureFile) -> bool) -> StructureFile {
    eventually(WAIT, async || match structure::load(home) {
        Ok(structure::Loaded::Read(read)) if done(&read.file) => Ok(read.file),
        _ => Err(()),
    })
    .await
    .expect("the structure file never got there")
}

#[tokio::test]
async fn the_structure_and_pins_come_back_after_a_planned_restart() {
    let mut home = Scratch::new();
    let old = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    alice.create(&home.0, "api").await;
    alice.subscribe().await;
    let one = alice.terminal("api", 1);
    // Shared by the trust store, which the next daemon reads too.
    let kai = DeviceKey::generate().unwrap().public();
    old.trust_member(&kai, "kai", old.session_id("api").unwrap(), Role::Viewer).await.unwrap();
    alice.until(|c| c.session("api").shared).await;
    alice.arrange("api", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap();
    alice
        .edit_pins(PinEdit::Pin { pin: 1, path: home.0.join("api").display().to_string(), before: None })
        .await
        .unwrap();
    let (before, pins) = alice.fresh().await;
    let successor = version::info("bbbbbbbbbbbb");
    let answer = alice.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(answer, ServerMsg::HandoverOk { .. }), "{answer:?}");
    drop(alice);

    let new = home.daemon("bbbbbbbbbbbb").await;
    let mut bob = Client::owner(&new).await;
    let (after, pins_after) = bob.fresh().await;
    assert_eq!(
        after.iter().map(|s| &s.structure).collect::<Vec<_>>(),
        before.iter().map(|s| &s.structure).collect::<Vec<_>>()
    );
    assert_eq!(pins_after, pins);
    // And the next edit carries on from there.
    bob.arrange("api", Arrange::CloseTab { tab: 10 }).await.unwrap();
    let address = "api".to_string();
    bob.ask(|id| ClientMsg::Kill { id, terminal: address }).await;
}

#[tokio::test]
async fn while_the_sessions_cant_be_read_a_sessions_tabs_are_written_back_as_they_were() {
    let mut home = Scratch::new();
    let old = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    alice.create(&home.0, "api").await;
    alice.subscribe().await;
    let one = alice.terminal("api", 1);
    let session = old.session_id("api").unwrap();
    let kai = DeviceKey::generate().unwrap().public();
    old.trust_member(&kai, "kai", session, Role::Viewer).await.unwrap();
    alice.until(|c| c.session("api").shared).await;
    alice.arrange("api", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap();
    // No terminal of it runs: only the sessions file brings it back.
    alice.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
    support::later_sessions::until_ended_on_disk(&home.0, session, WAIT).await;
    let successor = version::info("bbbbbbbbbbbb");
    let answer = alice.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(answer, ServerMsg::HandoverOk { .. }), "{answer:?}");
    let readable = support::later_sessions::needing_a_later_feature(&home.0);

    // A daemon that can't read the sessions file holds none of the
    // session, and the structure file it writes keeps the session's tabs.
    let earlier = home.daemon("bbbbbbbbbbbb").await;
    assert_eq!(earlier.session_id("api"), None, "the session came back without its file");
    let pin = PinEdit::Pin { pin: 1, path: home.0.join("api").display().to_string(), before: None };
    Client::owner(&earlier).await.edit_pins(pin).await.unwrap();
    let saved = until_saved(&home.0, |f| !f.pins.shown.is_empty()).await;
    assert_eq!(shown(&saved), [(session, vec![tab(10, one)])], "the session's tabs went");
    earlier.stop_writing();

    // The release that reads the sessions file gives the session its tabs.
    std::fs::write(yori_daemon::state::sessions_file(&home.0), readable).unwrap();
    let later = home.daemon("cccccccccccc").await;
    let (sessions, _) = Client::owner(&later).await.fresh().await;
    let api = sessions.iter().find(|s| s.id == session).expect("the session came back");
    assert_eq!(api.structure.tabs, vec![tab(10, one)]);
}

#[tokio::test]
async fn a_newer_structure_file_is_left_alone_and_every_edit_says_why() {
    let mut newer = (structure::FORMAT + 1).to_be_bytes().to_vec();
    newer.extend(b"a newer build's");
    left_alone_and_every_edit_says_why(newer, "newer build's").await;
}

#[tokio::test]
async fn a_structure_file_needing_a_feature_this_build_lacks_is_left_alone_and_every_edit_says_why() {
    let mut needing = structure::FORMAT.to_be_bytes().to_vec();
    needing.extend(text_field(1, "holograms"));
    left_alone_and_every_edit_says_why(needing, "needs features this build lacks (holograms)").await;
}

/// A daemon starting on the structure file `contents` leaves it as it is,
/// and refuses every edit, saying why (which says `said`).
async fn left_alone_and_every_edit_says_why(contents: Vec<u8>, said: &str) {
    let mut home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    std::fs::write(structure::file(&home.0), &contents).unwrap();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.create(&home.0, "api").await;
    let (sessions, pins) = alice.fresh().await;
    let why = sessions[0].structure.read_only.clone().expect("said read-only");
    assert!(why.contains(said), "{why}");
    assert_eq!(pins.and_then(|p| p.read_only), Some(why.clone()));
    let one = alice.terminal("api", 1);
    let refused = alice.arrange("api", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap_err();
    assert_eq!(refused, format!("the layout can't be changed: {why}"));
    let refused = alice.edit_pins(PinEdit::Unpin { item: 1 }).await.unwrap_err();
    assert_eq!(refused, format!("the pins can't be changed: {why}"));
    assert_eq!(std::fs::read(structure::file(&home.0)).unwrap(), contents, "never written over");
    alice.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
}

/// A file a later release of the structure file's major wrote: a field at
/// the top and a pinned item of a kind this build doesn't know are written
/// back around an edit, the item after the nearest earlier one still
/// there, else first.
#[tokio::test]
async fn a_later_releases_pinned_item_and_field_are_written_back_around_an_edit() {
    let mut home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    let later_item = pinned(2, &text_field(20, "a later kind"));
    let later_field = number_field(30, 7);
    let mut later = structure::FORMAT.to_be_bytes().to_vec();
    for part in [folder(1, "/src/api"), later_item.clone(), folder(3, "/src/web"), later_field.clone()] {
        later.extend(part);
    }
    std::fs::write(structure::file(&home.0), &later).unwrap();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    let (_, pins) = alice.fresh().await;
    let pin = |id, path: &str| Pinned::Pin(yori_proto::Pin { id, path: path.into() });
    assert_eq!(pins.map(|p| p.pinned), Some(vec![pin(1, "/src/api"), pin(3, "/src/web")]), "the later item unseen");
    alice.edit_pins(PinEdit::Unpin { item: 1 }).await.unwrap();
    until_saved(&home.0, |f| f.pins.shown == vec![pin(3, "/src/web")]).await;
    let mut kept = structure::FORMAT.to_be_bytes().to_vec();
    for part in [later_item, folder(3, "/src/web"), later_field] {
        kept.extend(part);
    }
    assert_eq!(std::fs::read(structure::file(&home.0)).unwrap(), kept);
}

/// A pinned folder as the structure file's body holds it (field 3).
pub(crate) fn folder(id: u64, path: &str) -> Vec<u8> {
    pinned(id, &message_field(1, &text_field(1, path)))
}

/// A pinned item `id` at the top whose kind is `kind`, its kind's fields.
pub(crate) fn pinned(id: u64, kind: &[u8]) -> Vec<u8> {
    let mut fields = number_field(1, id);
    fields.extend(message_field(3, kind));
    message_field(3, &fields)
}

/// Field `number` of a Protocol Buffers message: text.
pub(crate) fn text_field(number: u64, text: &str) -> Vec<u8> {
    message_field(number, text.as_bytes())
}

/// Field `number`: a length and the bytes.
fn message_field(number: u64, bytes: &[u8]) -> Vec<u8> {
    let mut field = varint(number << 3 | 2);
    field.extend(varint(bytes.len() as u64));
    field.extend(bytes);
    field
}

/// Field `number`: a number.
fn number_field(number: u64, value: u64) -> Vec<u8> {
    let mut field = varint(number << 3);
    field.extend(varint(value));
    field
}

fn varint(mut value: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    while value >= 0x80 {
        bytes.push(value as u8 | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
    bytes
}

#[tokio::test]
async fn a_damaged_structure_file_is_moved_aside_and_sessions_start_with_no_tabs() {
    let mut home = Scratch::new();
    yori_daemon::state::make_dir(&home.0).unwrap();
    let mut damaged = structure::FORMAT.to_be_bytes().to_vec();
    damaged.extend([0xff; 7]);
    std::fs::write(structure::file(&home.0), &damaged).unwrap();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let aside: Vec<PathBuf> = std::fs::read_dir(home.0.join("state"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("structure.state.corrupt-"))
        .collect();
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert_eq!(std::fs::read(&aside[0]).unwrap(), damaged, "kept as it was");
    let mut alice = Client::owner(&d).await;
    alice.create(&home.0, "api").await;
    alice.subscribe().await;
    assert!(alice.session("api").structure.tabs.is_empty());
    assert_eq!(alice.pins, Some(Pins::default()));
    let one = alice.terminal("api", 1);
    let _kai = share(&d, "api").await;
    alice.arrange("api", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap();
    until_saved(&home.0, |f| f.sessions.len() == 1).await;
    alice.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
}

#[tokio::test]
async fn an_edit_caught_by_a_handover_sealing_the_structure_is_refused_never_answered_and_lost() {
    let mut home = Scratch::new();
    let old = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    alice.create(&home.0, "api").await;
    alice.subscribe().await;
    alice
        .edit_pins(PinEdit::Pin { pin: 1, path: home.0.join("api").display().to_string(), before: None })
        .await
        .unwrap();
    // A pin let through (nothing hands over yet), stopped before it is
    // applied; meanwhile another connection asks for a handover, which
    // writes the structure for the last time.
    let pause = old.pause_while_pinning();
    let folder = home.0.join("late");
    std::fs::create_dir_all(&folder).unwrap();
    let late = PinEdit::Pin { pin: 2, path: folder.display().to_string(), before: None };
    let editing = tokio::spawn(async move {
        let answer = alice.edit_pins(late).await;
        (alice, answer)
    });
    timeout(WAIT, pause.reached.notified()).await.expect("the pin never got that far");
    let mut bob = Client::owner(&old).await;
    let successor = version::info("bbbbbbbbbbbb");
    let answer = bob.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(answer, ServerMsg::HandoverOk { .. }), "{answer:?}");
    pause.go.notify_one();
    let (alice, answer) = timeout(WAIT, editing).await.unwrap().unwrap();
    assert_eq!(answer, Err("the daemon is restarting; try again in a moment".to_string()));
    drop((alice, bob));
    // What the next daemon finds is what the old one said: one pin.
    let new = home.daemon("bbbbbbbbbbbb").await;
    let mut carol = Client::owner(&new).await;
    let (_, pins) = carol.fresh().await;
    assert_eq!(pins.map(|p| p.pinned.len()), Some(1));
    carol.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
}

#[tokio::test]
async fn an_edit_is_answered_only_after_its_change_is_told() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.create(&home.0, "api").await;
    alice.subscribe().await;
    alice.start_in("api").await;
    // Its listing comes as an event, apart from the answer to the start.
    alice.until(|c| c.session("api").terminals.len() == 2).await;
    let (one, two) = (alice.terminal("api", 1), alice.terminal("api", 2));
    let _kai = share(&d, "api").await;
    alice.arrange("api", Arrange::Begin { tabs: vec![tab_of(100, one), tab_of(102, two)] }).await.unwrap();
    assert_eq!(tab_ids(&alice), [100, 102], "answered before the change");
    // Each answer comes after its event: no waiting for the list after it.
    // The first tab moves to the end each time, so every edit changes the
    // order (an event each), and the list says so the moment it is answered.
    for n in 0..20u64 {
        let first = tab_ids(&alice)[0];
        alice.arrange("api", Arrange::MoveTab { tab: first, before: None }).await.unwrap();
        assert_eq!(tab_ids(&alice).last(), Some(&first), "answered before the change, edit {n}");
    }
    alice
        .edit_pins(PinEdit::Pin { pin: 9, path: home.0.join("api").display().to_string(), before: None })
        .await
        .unwrap();
    assert_eq!(alice.pins.as_ref().map(|p| p.pinned.len()), Some(1), "answered before the pins changed");
    alice.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
}

fn tab_of(id: u64, terminal: u64) -> Tab {
    tab(id, terminal)
}

/// The tabs of `api` as `c` was told them, by id, in order.
fn tab_ids(c: &Client) -> Vec<u64> {
    c.session("api").structure.tabs.iter().map(|t| t.id).collect()
}

/// Linux only: it pins real folders of about 4000 bytes, and macOS stops a
/// path at 1024 (`PATH_MAX`), where 256 pins never pass 256 KiB. The
/// bound itself is checked on every system by `yori_proto::structure`'s
/// `the_pins_stop_at_256_kib_encoded`.
#[cfg(not(target_os = "macos"))]
#[tokio::test]
async fn the_pins_stop_at_256_kib_saying_so() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.subscribe().await;
    // Folders whose paths are about 4000 bytes (under the 4096 a path may
    // have), deep in one chain: some 64 of them pass 256 KiB.
    let mut chain = home.0.clone();
    while chain.as_os_str().len() < 3700 {
        chain = chain.join("d".repeat(200));
    }
    let leaf = |i: usize| chain.join(format!("{i:03}{}", "p".repeat(250)));
    let mut refused = None;
    for i in 0..70 {
        let folder = leaf(i);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.display().to_string();
        assert!(path.len() < 4096, "{}", path.len());
        let pin = PinEdit::Pin { pin: 1000 + i as u64, path, before: None };
        if let Err(why) = alice.edit_pins(pin).await {
            refused = Some((i, why));
            break;
        }
    }
    let (at, why) = refused.expect("70 pins of 4 KB fit in 256 KiB");
    assert!(why.contains("more than the 262144 kept"), "{why}");
    assert!((60..70).contains(&at), "refused at pin {at}");
    assert_eq!(alice.pins.as_ref().map(|p| p.pinned.len()), Some(at), "a refused pin changes nothing");
}

/// A session nobody but the machine's owners
/// has a role in is solo. Its machine keeps no tabs of it and refuses every
/// edit, so each device keeps its own; another of the owners' devices
/// trusted here doesn't make it shared.
#[tokio::test]
async fn a_solo_session_keeps_no_structure_and_every_edit_to_it_is_refused() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.create(&home.0, "api").await;
    alice.subscribe().await;
    let one = alice.terminal("api", 1);
    assert!(!alice.session("api").shared, "nobody else has a role in it");
    let refused = alice.arrange("api", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap_err();
    assert_eq!(refused, "api isn't shared: its tabs are each device's own");
    // Her desktop, trusted as a device of this machine, is the owners' too.
    let desk = DeviceKey::generate().unwrap().public();
    let answer = alice.ask(|id| ClientMsg::TrustAdd { id, key: *desk.as_bytes(), name: "desk".into() }).await;
    assert!(matches!(answer, ServerMsg::Trusted { .. }), "{answer:?}");
    let mut on_desk = Client::trusted(&d, &desk).await;
    let (fresh, _) = on_desk.fresh().await;
    assert!(!fresh[0].shared && fresh[0].structure.tabs.is_empty(), "{fresh:?}");
    let refused = on_desk.arrange("api", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap_err();
    assert_eq!(refused, "api isn't shared: its tabs are each device's own");
    alice.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
}

/// A session is
/// shared once a second person has a role in it, said by an event to
/// every subscriber; it has no tabs until an Owner's device gives it its
/// first (an Editor's edit waits for that, refused saying so); from then
/// on it is a structure as before. When the last other person leaves it
/// goes solo: told before its structure is dropped, so a device copies it
/// first, and the file keeps it no more.
#[tokio::test]
async fn a_session_is_shared_while_someone_else_has_a_role_its_first_tabs_come_from_an_owner_and_go_once_solo() {
    let mut home = Scratch::new();
    let d = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&d).await;
    alice.create(&home.0, "api").await;
    alice.start_in("api").await;
    alice.subscribe().await;
    alice.until(|c| c.session("api").terminals.len() == 2).await;
    let (one, two) = (alice.terminal("api", 1), alice.terminal("api", 2));
    let id = d.session_id("api").unwrap();
    let kai_key = DeviceKey::generate().unwrap().public();
    d.trust_member(&kai_key, "kai", id, Role::Editor).await.unwrap();
    alice.until(|c| c.session("api").shared).await;
    assert!(alice.changes.contains(&Change::Shared { session: id, shared: true }), "{:?}", alice.changes);
    assert!(alice.session("api").structure.tabs.is_empty(), "no tabs until an owner's device sends its own");

    // Kai, an editor, waits for them.
    let mut kai = Client::trusted(&d, &kai_key).await;
    kai.subscribe().await;
    assert!(kai.session("api").shared);
    let refused = kai.arrange("api", Arrange::AddTab { tab: 40, pane: 41, terminal: two, before: None });
    assert_eq!(refused.await.unwrap_err(), "api's tabs come from its owner's device first");
    alice.arrange("api", Arrange::Begin { tabs: vec![tab(10, one)] }).await.unwrap();
    kai.arrange("api", Arrange::AddTab { tab: 40, pane: 41, terminal: two, before: None }).await.unwrap();
    alice.until(|c| c.session("api").structure.tabs.len() == 2).await;
    until_saved(&home.0, |f| f.sessions.len() == 1).await;

    // Kai leaves for good: api is solo, said before its tabs go.
    let seen = alice.changes.len();
    let answer = kai.ask(|rid| ClientMsg::LeaveForGood { id: rid, session: "api".into() }).await;
    assert!(matches!(answer, ServerMsg::Done { .. }), "{answer:?}");
    alice.until(|c| !c.session("api").shared && c.session("api").structure.tabs.is_empty()).await;
    let after: Vec<&Change> = alice.changes[seen..].iter().filter(|c| c.session() == Some(id)).collect();
    let shared_at = after.iter().position(|c| matches!(c, Change::Shared { shared: false, .. }));
    let dropped_at =
        after.iter().position(|c| matches!(c, Change::Structure { structure, .. } if structure.tabs.is_empty()));
    assert!(shared_at.is_some() && shared_at < dropped_at, "solo first, then no tabs: {after:?}");
    until_saved(&home.0, |f| f.sessions.is_empty()).await;
    let refused = alice.arrange("api", Arrange::CloseTab { tab: 10 }).await.unwrap_err();
    assert_eq!(refused, "api isn't shared: its tabs are each device's own");
    // A fresh snapshot says the same as the events did.
    let mut third = Client::owner(&d).await;
    assert_eq!(third.fresh().await.0, alice.sessions);
    alice.ask(|rid| ClientMsg::Kill { id: rid, terminal: "api".into() }).await;
}

/// The tabs a daemon kept
/// for a solo session are dropped when this build first starts, nothing
/// copied, and the file is written again without them; a shared
/// session's come back as before.
#[tokio::test]
async fn a_solo_sessions_tabs_are_dropped_from_the_file_when_the_daemon_starts() {
    let mut home = Scratch::new();
    let old = home.daemon("aaaaaaaaaaaa").await;
    let mut alice = Client::owner(&old).await;
    alice.create(&home.0, "api").await;
    alice.create(&home.0, "web").await;
    alice.subscribe().await;
    let (api, web) = (alice.terminal("api", 1), alice.terminal("web", 1));
    let (api_id, web_id) = (old.session_id("api").unwrap(), old.session_id("web").unwrap());
    let kai = DeviceKey::generate().unwrap().public();
    old.trust_member(&kai, "kai", api_id, Role::Viewer).await.unwrap();
    alice.until(|c| c.session("api").shared).await;
    alice.arrange("api", Arrange::Begin { tabs: vec![tab(10, api)] }).await.unwrap();
    let successor = version::info("bbbbbbbbbbbb");
    let answer = alice.ask(|id| ClientMsg::Handover { id, successor, force: false, check: false }).await;
    assert!(matches!(answer, ServerMsg::HandoverOk { .. }), "{answer:?}");
    drop(alice);
    // The file as a build from before only shared sessions had a structure
    // left it: web, solo, has tabs too.
    let mut kept = match structure::load(&home.0).unwrap() {
        structure::Loaded::Read(read) => read.file,
        other => panic!("{other:?}"),
    };
    assert_eq!(shown(&kept), vec![(api_id, vec![tab(10, api)])]);
    kept.sessions.push((web_id, SessionTabs { shown: vec![tab(20, web)], ..SessionTabs::default() }));
    structure::save(&home.0, &kept, None).unwrap();

    let new = home.daemon("bbbbbbbbbbbb").await;
    let mut bob = Client::owner(&new).await;
    let (after, _) = bob.fresh().await;
    let of = |name: &str| after.iter().find(|s| s.name == name).unwrap().clone();
    assert_eq!(of("api").structure.tabs, vec![tab(10, api)], "a shared session's come back");
    assert!(of("web").structure.tabs.is_empty() && !of("web").shared, "a solo session's are dropped");
    until_saved(&home.0, |f| shown(f) == vec![(api_id, vec![tab(10, api)])]).await;
    bob.ask(|id| ClientMsg::Kill { id, terminal: "api".into() }).await;
    bob.ask(|id| ClientMsg::Kill { id, terminal: "web".into() }).await;
}
