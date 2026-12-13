//! A daemon the test plays in major 1, saying what this client can't
//! read: each leaves its request not answered or ends whoever opened its
//! channel, a channel an unreadable answer opened is closed again, an
//! event whose change it can't read has it subscribe again at once, its
//! listing the fresh snapshot, and none ends the connection; and a request
//! case no release has, which the daemon doesn't know, is not answered.

use super::*;
use crate::chat::{End, Event};
use crate::fake::in_major_one;
use crate::v17::greeting::Opened;
use proto::Made;
use proto::m1::{self, Request};
use proto::major::Major;

/// The channel the daemon opens a chat's watch or a terminal on.
const OPENED: u16 = 5;

/// The daemon's end of a connection in major 1, and the hello it heard.
pub(super) struct OneDaemon {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    hello: m1::Hello,
}

impl OneDaemon {
    /// The client's next message, and its channel, passing over credit.
    pub(super) async fn next(&mut self) -> (u16, ClientMsg) {
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(10), proto::recv_frame(&mut self.rd))
                .await
                .expect("the client sent nothing for 10 s")
                .unwrap()
                .expect("the client hung up");
            match m1::decode_request(&frame).unwrap() {
                Request::Message { msg: ClientMsg::Credit { .. }, .. } => {}
                Request::Message { channel, msg } => return (channel, msg),
                other => panic!("the client said {other:?}"),
            }
        }
    }

    pub(super) async fn send(&mut self, channel: u16, msg: &ServerMsg) {
        self.send_frame(m1::encode_server(channel, msg).expect("major 1 carries it")).await;
    }

    async fn send_frame(&mut self, frame: Vec<u8>) {
        proto::send_frame(&mut self.wr, Bytes::from(frame)).await.unwrap();
    }
}

/// A client greeted in major 1 by a daemon the test plays, its
/// subscription answered with an empty snapshot.
pub(super) async fn connected_in_major_one() -> (Arc<Core>, OneDaemon) {
    let empty = |id| {
        m1::encode_server(0, &ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 0, sessions: Vec::new(), pins: None })
    };
    let (core, established, d) = establishing(|id| empty(id).expect("major 1 carries it")).await;
    established.unwrap();
    (core, d)
}

/// The hello in major 1 lists the capabilities this client reads, each
/// once and registered for the client protocol: never the daemon's list,
/// which holds `in-place`, an answer only `yori restart` asks for. The
/// daemon uses a later release's behaviour only where the hello listed the
/// capability it came with.
#[tokio::test]
async fn the_hello_lists_what_this_client_reads() {
    let (_core, d) = connected_in_major_one().await;
    assert_eq!(d.hello.capabilities, crate::CAPABILITIES_READ);
    let registered = proto::capability::CLIENT_PROTOCOL;
    for (i, c) in d.hello.capabilities.iter().enumerate() {
        assert!(registered.contains(&c.as_str()), "{c} isn't registered for the client protocol");
        assert!(!d.hello.capabilities[..i].contains(c), "{c} said twice");
    }
    assert!(!d.hello.capabilities.iter().any(|c| c == proto::capability::IN_PLACE), "this client never reads it");
    let told = proto::capability::FILES_NOT_READ_NEWS;
    assert!(d.hello.capabilities.iter().any(|c| c == told), "it reads the files not read as its daemon tells them");
    let not_there = proto::capability::NOT_THERE;
    assert!(d.hello.capabilities.iter().any(|c| c == not_there), "it reads nothing at a path as a value");
}

/// A client greeted in major 1 by a daemon the test plays, its
/// subscription with id `id` answered with the frame `answer(id)`: the
/// client, what establishing the connection gave, and the daemon.
async fn establishing(answer: impl FnOnce(u64) -> Vec<u8>) -> (Arc<Core>, Result<(), Error>, OneDaemon) {
    establishing_welcomed(welcomed_as_an_owner(), answer).await
}

/// How a daemon of this release welcomes an Owner's client on its own
/// socket: every capability, and a build of its release.
pub(super) fn welcomed_as_an_owner() -> Welcomed {
    let capabilities = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let build = proto::Build { release: in_major_one::RELEASE.into(), build: "played".into(), made: Made::Unsaid };
    Welcomed { transport: LOCAL, capabilities, build }
}

/// How a daemon the test plays welcomes a client in major 1: over a
/// transport that says what it may see, saying `capabilities` and `build`.
pub(super) struct Welcomed {
    pub(super) transport: super::super::Transport,
    pub(super) capabilities: Vec<String>,
    pub(super) build: proto::Build,
}

/// As [`establishing`], welcomed as `welcomed` says.
pub(super) async fn establishing_welcomed(
    welcomed: Welcomed,
    answer: impl FnOnce(u64) -> Vec<u8>,
) -> (Arc<Core>, Result<(), Error>, OneDaemon) {
    let core = new_core();
    let answering = |mut d: OneDaemon, id| async move {
        d.send_frame(answer(id)).await;
        d
    };
    let (established, d) = establishing_on(&core, welcomed, answering).await;
    (core, established, d)
}

/// `core` establishing a connection to a daemon the test plays, welcomed
/// as `welcomed` says, which `serve` plays from the subscription on (its
/// id given): what establishing gave, and the daemon. `core` may have a
/// connection already: this one is then dialed beside it.
pub(super) async fn establishing_on<F: Future<Output = OneDaemon>>(
    core: &Arc<Core>,
    welcomed: Welcomed,
    serve: impl FnOnce(OneDaemon, u64) -> F,
) -> (Result<(), Error>, OneDaemon) {
    let Welcomed { transport, capabilities, build } = welcomed;
    let (client, daemon) = tokio::io::duplex(64 << 10);
    let (cr, cw) = tokio::io::split(client);
    let (dr, dw) = tokio::io::split(daemon);
    let playing = async {
        let mut rd = proto::reader(dr);
        let hello = in_major_one::hello(&mut rd).await.expect("a hello");
        let mut d = OneDaemon { rd, wr: proto::writer(dw), hello };
        in_major_one::welcome_as(&mut d.wr, capabilities, build).await.expect("welcomed");
        let (0, ClientMsg::Subscribe { id, .. }) = d.next().await else { panic!("no subscription") };
        serve(d, id).await
    };
    let opened = Opened { halves: (Box::new(cr), Box::new(cw)), major: Major::One };
    let (established, d) = tokio::join!(core.establish(opened, transport, None), playing);
    (established.map(|_| ()), d)
}

/// A watch of the chat of session `api`, as the client's task runs it.
fn watching(core: &Arc<Core>) -> tokio::sync::mpsc::Receiver<Event> {
    let (told, events) = tokio::sync::mpsc::channel(8);
    tokio::spawn(crate::v17::chat::run(core.clone(), "api".into(), told));
    events
}

async fn next_event(events: &mut tokio::sync::mpsc::Receiver<Event>) -> Option<Event> {
    tokio::time::timeout(Duration::from_secs(10), events.recv()).await.expect("nothing told")
}

/// An envelope on `channel` answering `id`, holding the `oneof` case of
/// field `field` with `body`, in Protocol Buffers' bytes.
fn envelope(channel: u8, id: u8, field: [u8; 2], body: &[u8]) -> Vec<u8> {
    let length = u8::try_from(body.len()).unwrap();
    [&[0x08, channel, 0x10, id][..], &field, &[length], body].concat()
}

/// A watch answered with a status that can't be read (no chat in it, on
/// the channel the answer opens): the watch ends not answered, never as
/// the daemon's refusal, and the channel is closed again, so the daemon's
/// watch stops.
#[tokio::test]
async fn an_answer_that_opened_a_channel_but_cant_be_read_fails_its_request_and_closes_the_channel() {
    let (core, mut d) = connected_in_major_one().await;
    let mut events = watching(&core);
    let (0, ClientMsg::ChatWatch { id, .. }) = d.next().await else { panic!("no watch asked for") };
    // `chat_watching` (110), whose status (1) is empty.
    d.send_frame(envelope(OPENED as u8, id as u8, [0xf2, 0x06], &[0x0a, 0x00])).await;
    let Some(Event::Ended(End::Failed(Error::NotAnswered(why)))) = next_event(&mut events).await else {
        panic!("the watch didn't fail")
    };
    assert!(why.contains("couldn't be read: the session's chat is missing"), "{why}");
    assert_eq!(d.next().await, (OPENED, ClientMsg::Close), "the channel it opened is closed again");
}

/// The same for a terminal attached with a size past a terminal's: the
/// attach fails, and its channel is closed again.
#[tokio::test]
async fn an_attach_answered_unreadably_fails_and_closes_the_channel_it_opened() {
    let (core, mut d) = connected_in_major_one().await;
    let opening = attachment::open(core.clone(), "#0000000000000001".into(), Size::new(80, 24), false);
    let answer = async {
        let (0, ClientMsg::Attach { id, .. }) = d.next().await else { panic!("no attach") };
        // `attached` (20), its rows (4) 70000.
        d.send_frame(envelope(OPENED as u8, id as u8, [0xa2, 0x01], &[0x20, 0xf0, 0xa2, 0x04])).await;
    };
    let (opened, ()) = tokio::join!(opening, answer);
    let Err(Error::NotAnswered(why)) = opened.map(|_| ()) else { panic!("the attach didn't fail") };
    assert!(why.contains("rows 70000"), "{why}");
    assert_eq!(d.next().await, (OPENED, ClientMsg::Close));
}

/// A watch's end for a reason this client can't read ends that watch with
/// an error: never as its connection ending, after which the watch would
/// be asked for again; the connection carries on.
#[tokio::test]
async fn an_unreadable_end_of_a_watch_ends_it_with_an_error_and_the_connection_carries_on() {
    let (core, mut d) = connected_in_major_one().await;
    let mut events = watching(&core);
    let (0, ClientMsg::ChatWatch { id, .. }) = d.next().await else { panic!("no watch asked for") };
    let status = proto::ChatStatus { chat: proto::ChatNow::None { relay: "r".into(), next: [3; 16] } };
    d.send(OPENED, &ServerMsg::ChatWatching { id, status, session: 9, held: 0 }).await;
    assert!(matches!(next_event(&mut events).await, Some(Event::Watching { .. })));
    // `chat_ended` (113), for reason 9, which no release has.
    d.send_frame(envelope(OPENED as u8, 0, [0x8a, 0x07], &[0x08, 0x09])).await;
    let Some(Event::Ended(End::Failed(Error::NotAnswered(why)))) = next_event(&mut events).await else {
        panic!("the watch didn't end with an error")
    };
    assert!(why.contains("reason 9"), "{why}");
    assert_eq!(next_event(&mut events).await, None, "nothing after its end: no `Away`");
    assert_eq!(d.next().await, (OPENED, ClientMsg::Close));
    assert!(core.current().is_ok(), "the connection carries on");
}

/// A request of a case no release has, said on the connection as any
/// request is: the daemon, which doesn't know it, says so, and the request
/// is not answered, never the daemon's refusal; one the daemon refuses by
/// itself (a value out of range) is its refusal; and the connection
/// carries on.
#[tokio::test]
async fn a_request_case_no_release_has_is_not_answered_and_the_connection_carries_on() {
    let (core, mut d) = connected_in_major_one().await;
    let link = core.current().unwrap();
    let id = core.id();
    let (reply, answer) = tokio::sync::oneshot::channel();
    link.waiting.lock().unwrap().insert(id, super::super::link::Waiter::Answer(reply));
    // Its id, then field 900 (empty), a case of `ToDaemon` no release has.
    let frame = [&[0x10, u8::try_from(id).unwrap()][..], &[0xa2, 0x38, 0]].concat();
    link.out_now(Bytes::from(frame)).unwrap();
    let asked = tokio::time::timeout(Duration::from_secs(10), proto::recv_frame(&mut d.rd)).await.unwrap();
    let Request::Unknown(unknown) = m1::decode_request(&asked.unwrap().unwrap()).unwrap() else {
        panic!("the daemon knows it")
    };
    assert_eq!((unknown.id, unknown.field), (id, 900));
    d.send_frame(m1::encode_unsupported(&unknown)).await;
    let answered = tokio::time::timeout(Duration::from_secs(10), answer).await.unwrap().unwrap();
    let Err(Error::NotAnswered(why)) = answered else { panic!("{answered:?}") };
    assert_eq!(why, "the daemon doesn't know this request (field 900): it runs an older release");

    let asking = tokio::spawn({
        let core = core.clone();
        async move { core.last_update().await }
    });
    let (0, ClientMsg::LastUpdate { id }) = d.next().await else { panic!("not asked") };
    d.send_frame(m1::encode_refusal(&m1::Refusal { id, why: "refused by itself".into() })).await;
    let refused = asking.await.unwrap();
    assert!(matches!(&refused, Err(Error::Refused(why)) if why == "refused by itself"), "{refused:?}");
    assert!(core.current().is_ok(), "the connection carries on");
}

/// An answer to the subscription that can't be read (one of a kind this
/// build doesn't know) is no daemon to work with: said as `NoDaemon`,
/// naming why, as a refusal is, so `yori --json` still says `no_daemon`.
#[tokio::test]
async fn an_unreadable_answer_to_the_subscription_is_no_daemon() {
    // Field 900 (empty), a case of `FromDaemon` no release has.
    let (_core, established, _d) = establishing(|id| envelope(0, id as u8, [0xa2, 0x38], &[])).await;
    let Err(Error::NoDaemon(why)) = established else { panic!("{established:?}") };
    assert!(why.starts_with("its answer to the subscription couldn't be read: "), "{why}");
}

/// An exec's output this client can't read, mid-stream (a stream of a
/// later release's): its bytes are lost, so the exec fails not answered,
/// never returning output with a hole in it, and its channel is closed,
/// so the daemon ends the command.
#[tokio::test]
async fn an_unreadable_output_mid_exec_fails_it_and_closes_its_channel() {
    let (core, mut d) = connected_in_major_one().await;
    let running = tokio::spawn({
        let core = core.clone();
        async move {
            let argv = vec!["sh".into()];
            core.exec(Exec { argv, cwd: None, env: Vec::new(), stdin: None, timeout: None }).await
        }
    });
    let (0, ClientMsg::Exec { id, .. }) = d.next().await else { panic!("no exec asked for") };
    d.send(OPENED, &ServerMsg::ExecStarted { id }).await;
    d.send(OPENED, &ServerMsg::ExecOutput { stream: Stream::Stdout, bytes: Bytes::from_static(b"ab") }).await;
    // `exec_output` (320), from stream 7, which no release has, "x".
    d.send_frame(envelope(OPENED as u8, 0, [0x82, 0x14], &[0x08, 0x07, 0x12, 0x01, b'x'])).await;
    let ran = tokio::time::timeout(Duration::from_secs(10), running).await.expect("the exec never ended").unwrap();
    let Err(Error::NotAnswered(why)) = ran else { panic!("{ran:?}") };
    assert!(why.contains("output 7 isn't one this release knows"), "{why}");
    assert_eq!(d.next().await, (OPENED, ClientMsg::Close), "its channel closed, ending the command");
}

/// A message on a file read's channel this client can't read (one of a
/// kind no release has), mid-read: the file can't be whole, so the read
/// fails not answered, and its channel is closed, so the daemon stops.
#[tokio::test]
async fn an_unreadable_message_mid_read_fails_it_and_closes_its_channel() {
    let (core, mut d) = connected_in_major_one().await;
    let reading = tokio::spawn({
        let core = core.clone();
        async move { core.read_file(std::path::Path::new("/note")).await }
    });
    let (0, ClientMsg::ReadFile { id, .. }) = d.next().await else { panic!("no read asked for") };
    let modified = proto::Modified { secs: 1, nanos: 0 };
    let file = proto::FileInfo { path: "/note".into(), size: 4, modified, mode: 0o644, inode: 2, changed: modified };
    d.send(OPENED, &ServerMsg::Reading { id, file }).await;
    d.send(OPENED, &ServerMsg::Data(Bytes::from_static(b"ab"))).await;
    // Field 900 (empty), a case of `FromDaemon` no release has, on the read's channel.
    d.send_frame(envelope(OPENED as u8, 0, [0xa2, 0x38], &[])).await;
    let read = tokio::time::timeout(Duration::from_secs(10), reading).await.expect("the read never ended").unwrap();
    let Err(Error::NotAnswered(why)) = read else { panic!("{read:?}") };
    assert!(why.contains("(field 900)"), "{why}");
    assert_eq!(d.next().await, (OPENED, ClientMsg::Close), "its channel closed, stopping the read");
}

/// Event `seq` of a change no release has: `Change`'s field 900, a varint,
/// in the envelope's `event` (field 12).
fn event_of_a_change_no_release_has(seq: u8) -> Vec<u8> {
    let change = [0xa0, 0x38, 0x01];
    let event = [&[0x08, seq, 0x12, change.len() as u8][..], &change].concat();
    [&[0x62, event.len() as u8][..], &event].concat()
}

#[tokio::test]
async fn an_event_whose_change_it_cant_read_has_it_subscribe_again_and_list_the_fresh_snapshot() {
    let (core, mut d) = connected_in_major_one().await;
    d.send_frame(event_of_a_change_no_release_has(1)).await;
    let (0, ClientMsg::Subscribe { id, .. }) = d.next().await else { panic!("no subscription again") };
    let api = proto::SessionInfo {
        id: 7,
        name: "api".into(),
        members: Vec::new(),
        terminals: Vec::new(),
        structure: Default::default(),
        role: Some(proto::Role::Owner),
        shared: false,
    };
    d.send(0, &ServerMsg::Snapshot { id: Some(id), epoch: 1, seq: 1, sessions: vec![api], pins: None }).await;
    let mut listing = core.subscribe();
    let listed = tokio::time::timeout(Duration::from_secs(10), listing.wait_for(|s| !s.is_empty())).await;
    let listed = listed.expect("the fresh snapshot never listed").unwrap();
    let names: Vec<&str> = listed.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["api"], "the fresh snapshot's sessions");
}
