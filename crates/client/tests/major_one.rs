//! The client in major 1, against a real daemon of this build, which every
//! client of this build reaches in major 1: on this machine's socket by
//! the preamble, over the network by the protocol name (`remote`, an
//! Editor of another machine). Sessions and terminals, a session's layout,
//! the pins and the private move, histories, how the last update went,
//! exec and files (`files`), what an agent asks (`orchestration`) and
//! worktrees (`worktrees`) said in major 1 reach the same daemon, and the
//! same terminals, as a legacy client's: one that offers legacy alone, as
//! 0.1.1's client does, so an app of 0.1.1 beside one of this release
//! works on one daemon of this release.

use crate::support;

mod access;
mod files;
mod history;
mod orchestration;
mod remote;
mod worktrees;

use support::{Machine, Pane, find, until_listed, within};
use yori_client::{Build, Client, Event, FilesNotRead, Made, Size, StartTerminal, Started, TerminalId, TerminalState};
use yori_proto::major::Major;

const SIZE: Size = Size { cols: 80, rows: 24 };

/// A client called `name` of `m`'s socket, which settles major 1 with
/// its daemon, as every client of this build does.
async fn in_major_one(m: &Machine, name: &str) -> Client {
    let client = m.connect(name).await;
    assert_eq!(client.major_for_tests(), Some(Major::One), "settled on major 1 with this build's daemon");
    client
}

async fn start(client: &Client, argv: &[&str]) -> Started {
    within("starting a terminal", client.start(starting(argv))).await.expect("started")
}

/// `argv` in a session of its own.
fn starting(argv: &[&str]) -> StartTerminal {
    StartTerminal {
        session: None,
        folder: None,
        command: Some(argv.iter().map(|a| a.to_string()).collect()),
        size: SIZE,
        keep: Some(false),
        conversation: None,
    }
}

async fn attach(client: &Client, terminal: &yori_client::TerminalId) -> Pane {
    Pane::new(within("attaching", client.attach(terminal, SIZE)).await.expect("attached"), SIZE)
}

#[tokio::test]
async fn a_client_in_major_one_starts_lists_drives_and_ends_terminals_beside_a_legacy_one() {
    let m = Machine::new();
    let legacy = m.connect_as_0_1_1("alice").await;
    let one = in_major_one(&m, "alice").await;
    let started = start(&one, &["/bin/cat"]).await;
    // Listed to both, each in its own major.
    for client in [&one, &legacy] {
        let mut list = client.sessions().await.unwrap();
        let running =
            |s: &[yori_client::Session]| find(s, &started.terminal).is_some_and(|t| t.state == TerminalState::Running);
        until_listed(&mut list, "the terminal to be listed running", running).await;
    }
    // Attached in major 1: the size, the redraw, who drives; keys reach
    // the program, and the legacy client watching sees its output.
    let mut pane = attach(&one, &started.terminal).await;
    pane.until("the redraw", |e| matches!(e, Event::Redraw(_))).await;
    pane.until("driving", |e| matches!(e, Event::Driver(Some(d)) if d.is_you)).await;
    let mut watching = attach(&legacy, &started.terminal).await;
    pane.attachment.input("said in major one\r").unwrap();
    pane.until_shows("said in major one").await;
    watching.until_shows("said in major one").await;
    // Resized by its driver: everyone hears the new size.
    pane.attachment.resize(Size::new(100, 30)).unwrap();
    watching.until("the new size", |e| matches!(e, Event::Size { cols: 100, rows: 30 })).await;
    // Ended in major 1: its program and both attachments end.
    within("ending", one.end(&started.terminal)).await.expect("ended");
    pane.until("the exit", |e| matches!(e, Event::Exited(_))).await;
    watching.until("the exit", |e| matches!(e, Event::Exited(_))).await;
}

/// The daemon's build is the same release and build id in either major;
/// major 1 says how it was made too, in its welcome as in its status, and
/// legacy, which can't, says the release alone, in its status: an Owner's
/// client in legacy, whose welcome says no build, asks it of its status.
#[tokio::test]
async fn the_daemons_build_is_the_same_in_either_major() {
    let m = Machine::new();
    let legacy = m.connect_as_0_1_1("alice").await;
    let one = in_major_one(&m, "alice").await;
    let in_legacy = within("the build in legacy", legacy.version()).await.unwrap();
    let in_one = within("the build in major 1", one.version()).await.unwrap();
    assert_eq!(in_legacy, Build { made: Made::Unsaid, ..in_one.clone() }, "legacy says the release alone");
    assert!(!in_one.release.contains('+'), "{in_one}: the release alone");
    assert_eq!(one.build().now(), Some(in_one), "its welcome says it as its status does");
    let mut asked = legacy.build();
    let asked = within("the build an owner's client asks in legacy", async {
        loop {
            if let Some(build) = asked.now() {
                return build;
            }
            asked.next().await.expect("the client shut down");
        }
    });
    assert_eq!(asked.await, in_legacy, "as legacy's status says it");
}

/// The daemon tells an owner's client the files it didn't read, as its
/// status says them: here none.
#[tokio::test]
async fn an_owners_client_is_told_the_files_its_daemon_didnt_read() {
    let m = Machine::new();
    let one = in_major_one(&m, "alice").await;
    let mut told = one.files_not_read();
    let said = within("the files not read", async {
        loop {
            if let Some(files) = told.now() {
                return files;
            }
            told.next().await.expect("the client shut down");
        }
    });
    assert_eq!(said.await, FilesNotRead { left_alone: Vec::new(), set_aside: Vec::new() });
}

#[tokio::test]
async fn how_the_last_update_went_is_the_same_in_either_major() {
    let m = Machine::new();
    let legacy = m.connect_as_0_1_1("alice").await;
    let one = in_major_one(&m, "alice").await;
    let in_one = within("the last update in major 1", one.last_update()).await.unwrap();
    assert_eq!(in_one, None, "never updated");
    assert_eq!(in_one, within("the last update in legacy", legacy.last_update()).await.unwrap());
}

/// Whether `session` lists the terminal `terminal`.
fn lists(sessions: &[yori_client::Session], session: &yori_client::SessionId, terminal: &TerminalId) -> bool {
    sessions.iter().any(|s| s.id == *session && s.terminals.iter().any(|t| t.id == *terminal))
}

/// A shared session with `/bin/cat` in two terminals, started by
/// `legacy`: the first terminal started, and the member who shares it, to
/// keep.
async fn shared_with_two(m: &Machine, legacy: &Client) -> (Started, (Machine, String)) {
    let started = start(legacy, &["/bin/cat"]).await;
    let bob = support::member::joined_as_editor(m, legacy, &started.session, "bob").await;
    let beside = StartTerminal { session: Some(started.session.clone()), ..starting(&["/bin/cat"]) };
    within("starting another", legacy.start(beside)).await.expect("started");
    let mut list = legacy.sessions().await.unwrap();
    until_listed(&mut list, "the session to be shared", |s| {
        s.iter().any(|x| x.id == started.session && x.shared && x.terminals.len() == 2)
    })
    .await;
    (started, bob)
}

/// A terminal moved to a private session in major 1 is listed in its new
/// session alone, to a client of either major.
#[tokio::test]
async fn a_terminal_moved_private_in_major_one_is_listed_in_its_new_session_in_either_major() {
    let m = Machine::new();
    let legacy = m.connect_as_0_1_1("alice").await;
    let one = in_major_one(&m, "alice").await;
    let (started, _bob) = shared_with_two(&m, &legacy).await;
    let mut listings = [one.sessions().await.unwrap(), legacy.sessions().await.unwrap()];
    for list in &mut listings {
        until_listed(list, "the terminal", |s| lists(s, &started.session, &started.terminal)).await;
    }
    let private = within("moving it in major 1", one.move_to_private(&started.terminal)).await.expect("moved");
    for list in &mut listings {
        until_listed(list, "the terminal in its new session alone", |s| {
            lists(s, &private, &started.terminal) && !lists(s, &started.session, &started.terminal)
        })
        .await;
    }
}

/// A layout and a pin edited in major 1 are shown to the client that asked
/// as each call returns, and reach a legacy client of the same machine.
#[tokio::test]
async fn a_layout_and_a_pin_edited_in_major_one_reach_a_legacy_client() {
    use yori_client::{Arrange, Node, PaneId, PinEdit, PinId, Pinned, Tab, TabId};
    let m = Machine::new();
    let legacy = m.connect_as_0_1_1("alice").await;
    let one = in_major_one(&m, "alice").await;
    let (started, _bob) = shared_with_two(&m, &legacy).await;
    let pane = PaneId::fresh();
    let begin = Arrange::Begin(vec![Tab {
        id: TabId::fresh(),
        root: Node::Pane { id: pane, terminal: started.terminal.clone() },
    }]);
    within("opening it in major 1", one.arrange(&started.session, begin)).await.expect("arranged");
    let shown = one.sessions().await.unwrap().now();
    let ours = shown.iter().find(|x| x.id == started.session).expect("listed");
    assert_eq!(ours.structure.pane_of(&started.terminal), Some(pane), "shown to the client that asked, as it returns");
    let mut list = legacy.sessions().await.unwrap();
    until_listed(&mut list, "the tab to reach legacy", |s| {
        s.iter().any(|x| x.id == started.session && x.structure.pane_of(&started.terminal) == Some(pane))
    })
    .await;

    let folder = m.home.join("work");
    std::fs::create_dir_all(&folder).unwrap();
    let pin = PinId::fresh();
    within("pinning in major 1", one.edit_pins(PinEdit::Pin { pin, folder, before: None })).await.expect("pinned");
    let pinned = |p: Option<yori_client::Pins>| {
        p.is_some_and(|p| matches!(p.pinned.as_slice(), [Pinned::Pin(x)] if x.id == pin))
    };
    assert!(pinned(one.pins().now()), "shown to the client that asked, as it returns");
    let mut pins = legacy.pins();
    while !pinned(pins.now()) {
        within("the pin to reach legacy", pins.next()).await.expect("the client shut down");
    }
}
