//! What the chat tests share: a daemon in a scratch home with a session,
//! and people whose devices chat through it as a client will.

pub use super::person::{Person, Took, stranger};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Admission, Config, Daemon, Grant, Launch, version};
use yori_proto::{self as proto, ClientMsg, Greeting, Hello, PROTOCOL_VERSION, Role, ServerMsg};

pub const WAIT: Duration = Duration::from_secs(30);

/// A private scratch home, removed on drop.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new() -> Scratch {
        let mut template = *b"/tmp/yori-XXXXXX\0";
        // SAFETY: a writable NUL-terminated template that outlives the call.
        let made = unsafe { libc::mkdtemp(template.as_mut_ptr().cast()) };
        assert!(!made.is_null(), "mkdtemp: {}", std::io::Error::last_os_error());
        let home = PathBuf::from(std::str::from_utf8(&template[..template.len() - 1]).unwrap());
        std::fs::write(home.join("config.toml"), "[network]\nlisten = [\"127.0.0.1\"]\nlan = false\n").unwrap();
        Scratch(home)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub async fn daemon(home: &Scratch, build: &str) -> Arc<Daemon> {
    let mut config = Config::new(Some(home.0.clone()), None, version::info(build), Launch::InProcess, Vec::new());
    config.any_port = true;
    Daemon::start(config).await.unwrap()
}

/// One connection to the daemon.
pub struct Link {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    next_id: u64,
    /// What came on other channels while an answer was waited for.
    told: VecDeque<(u16, ServerMsg)>,
    /// The version it said hello in, whose shape it reads.
    version: u32,
}

impl Link {
    /// `admission`'s connection; the machine's own socket with none.
    pub async fn connect(d: &Arc<Daemon>, name: &str, admission: Option<Admission>) -> Link {
        Link::connect_speaking(d, name, admission, PROTOCOL_VERSION).await
    }

    /// As [`Link::connect`], a client of `version`.
    pub async fn connect_speaking(d: &Arc<Daemon>, name: &str, admission: Option<Admission>, version: u32) -> Link {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (r, w) = tokio::io::split(theirs);
        match admission {
            Some(a) => drop(tokio::spawn(d.clone().serve_admitted(r, w, a))),
            None => drop(tokio::spawn(d.clone().serve(r, w, Grant::Machine))),
        }
        let (r, w) = tokio::io::split(ours);
        let mut link = Link { rd: proto::reader(r), wr: proto::writer(w), next_id: 1, told: VecDeque::new(), version };
        proto::send_hello(&mut link.wr, &Hello { version, name: name.into() }).await.unwrap();
        assert!(matches!(proto::recv_greeting(&mut link.rd).await.unwrap(), Some(Greeting::Welcome(_))));
        link
    }

    async fn read(&mut self) -> (u16, ServerMsg) {
        let frame = timeout(WAIT, proto::recv_frame(&mut self.rd)).await.expect("the daemon is quiet").unwrap();
        let (channel, msg) = proto::decode_server_on(&frame.expect("the daemon hung up"), self.version).unwrap();
        if msg.credited() > 0 {
            let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
            proto::send_on(&mut self.wr, channel, &credit).await.unwrap();
        }
        (channel, msg)
    }

    /// Send `ask` with a fresh id: its answer and the channel it came on.
    pub async fn ask(&mut self, ask: impl FnOnce(u64) -> ClientMsg) -> (u16, ServerMsg) {
        let id = self.next_id;
        self.next_id += 1;
        proto::send_on(&mut self.wr, 0, &ask(id)).await.unwrap();
        loop {
            let (channel, msg) = self.read().await;
            if msg.id() == Some(id) {
                return (channel, msg);
            }
            self.told.push_back((channel, msg));
        }
    }

    /// The next message on `channel` that no request was answered with.
    pub async fn told_on(&mut self, channel: u16) -> ServerMsg {
        loop {
            if let Some(at) = self.told.iter().position(|(on, _)| *on == channel) {
                return self.told.remove(at).unwrap().1;
            }
            let told = self.read().await;
            self.told.push_back(told);
        }
    }

    pub async fn close(&mut self, channel: u16) {
        proto::send_on(&mut self.wr, channel, &ClientMsg::Close).await.unwrap();
    }
}

/// A daemon with the session `api` (one terminal running `cat`), and its
/// machine's own user watching the session's chat, which they opened.
pub struct Room {
    pub home: Scratch,
    pub d: Arc<Daemon>,
    pub alice: Person,
}

impl Room {
    /// The session, with no chat yet.
    pub async fn unopened() -> Room {
        let home = Scratch::new();
        let d = daemon(&home, "chat").await;
        let mut alice = Person::owner(&d, &home, "api").await;
        start_session(&home, &mut alice.link, "api").await;
        Room { home, d, alice }
    }

    pub async fn new() -> Room {
        let mut room = Room::unopened().await;
        assert_eq!(room.alice.watch().await.open(), None);
        assert!(matches!(room.alice.open().await, ServerMsg::Done { .. }));
        room.alice.news().await;
        room
    }

    /// `name` joins the session with `role`, opens chat (gives key
    /// packages) and is let in by alice: in the chat, watching.
    pub async fn joined(&mut self, name: &str, role: Role) -> Person {
        let person = Person::member(&self.d, name, "api", role).await;
        self.let_in(person).await
    }

    /// Another device of alice's, an owner of the machine, let into the
    /// chat by alice: in the chat, watching. Only an owner's device adds.
    pub async fn paired(&mut self, name: &str) -> Person {
        let person = Person::paired(&self.d, &mut self.alice.link, name, "api").await;
        self.let_in(person).await
    }

    async fn let_in(&mut self, mut person: Person) -> Person {
        person.watch().await;
        assert!(matches!(person.give_key_packages(2).await, ServerMsg::Done { .. }));
        self.alice.let_in(&person.key()).await;
        person.join().await;
        person
    }
}

impl Room {
    /// The items the machine holds of the session's chat, by file name.
    pub fn kept(&self) -> Vec<String> {
        let session = self.d.session_id("api").map_or(String::new(), |id| format!("{id:016x}"));
        let Ok(folder) = std::fs::read_dir(self.home.0.join("state/chat-relay").join(session)) else { return vec![] };
        let names = folder.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut items: Vec<String> = names.filter(|name| name.ends_with(".item")).collect();
        items.sort();
        items
    }

    /// Take `who` out of `session` (an Owner's `Untrust`).
    pub async fn untrust(&mut self, who: &str, session: &str) {
        let (who, session) = (who.to_string(), Some(session.to_string()));
        let (_, answer) = self.alice.link.ask(|id| ClientMsg::Untrust { id, who, session, check: false }).await;
        assert!(matches!(answer, ServerMsg::Untrusted { .. }), "{answer:?}");
    }
}

/// Start session `name` (its folder in the daemon's home), one terminal
/// running `cat`.
pub async fn start_session(home: &Scratch, link: &mut Link, name: &str) {
    let folder = home.0.join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let cwd = Some(folder.display().to_string());
    let command = Some(vec!["cat".to_string()]);
    let (_, created) = link
        .ask(move |id| ClientMsg::Create {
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
    assert!(matches!(&created, ServerMsg::Created { .. }), "{created:?}");
}
