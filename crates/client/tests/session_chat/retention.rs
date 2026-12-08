//! How long a home keeps a session's chat, as a client at work on a chat
//! decides it, against a session's machine and a home
//! daemon the test plays: the machines this home dials are asked of its
//! daemon before each look, never kept from before, so a machine not
//! reached for 30 days has its chats deleted by what the daemon says then,
//! and one it no longer dials too; and a chat still at work as its
//! machine is forgotten keeps nothing more of it.

use super::ended::{Played, SESSION, WATCH, asked};
use crate::support::WAIT;
use std::path::{Path, PathBuf};
use tokio::sync::mpsc;
use yori_client::SessionId;
use yori_client::fake::proto;
use yori_client::session_chat::{Backlog, ChatEvent, forget_machine_chats};

const DAY: u64 = 24 * 60 * 60;

/// Another machine this home dials.
const OTHER: [u8; 32] = [8; 32];

#[tokio::test]
async fn each_look_deletes_by_the_reach_its_home_daemon_says_then_and_a_machine_it_no_longer_dials_keeps_nothing() {
    let (played, client, mut d) = Played::start().await;
    let other = kept_session_of(&played.home, &OTHER);
    let mut home = PlayedHome::start(&played.home);
    let chat = client.chat(&SessionId::new(proto::id_address(SESSION)), Backlog::Nothing).unwrap();
    // As the chat begins: reached 29 days ago.
    home.answers(vec![dialed(OTHER, 29 * DAY)]).await;
    let (0, proto::ClientMsg::ChatWatch { id, .. }) = asked(&mut d).await else { panic!("no watch") };
    let status = played.status(None, 1);
    d.send(WATCH, &proto::ServerMsg::ChatWatching { id, status, session: SESSION, held: 0 }).await;
    // Its first look asks again: now 30 days.
    home.asked().await;
    assert!(other.exists(), "deleted 30 days from a reach of 29");
    home.answer(vec![dialed(OTHER, 30 * DAY)]);
    let (0, proto::ClientMsg::ChatOpen { id, .. }) = asked(&mut d).await else { panic!("not opened") };
    assert!(!other.exists(), "kept past 30 days from the last reach");
    d.send(0, &proto::ServerMsg::ChatRefused { id, refusal: proto::ChatRefusal::NotNext }).await;

    // A machine the daemon no longer dials keeps nothing, at the next look.
    let other = kept_session_of(&played.home, &OTHER);
    d.send(WATCH, &proto::ServerMsg::ChatNews(played.status(None, 2))).await;
    home.answers(vec![]).await;
    let (0, proto::ClientMsg::ChatOpen { .. }) = asked(&mut d).await else { panic!("not opened") };
    assert!(!other.exists(), "kept for a machine this home no longer dials");
    drop(chat);
}

#[tokio::test]
async fn a_chat_at_work_as_its_machine_is_forgotten_writes_nothing_more_of_it_and_ends_saying_so() {
    let (played, client, mut d) = Played::start().await;
    let mut chat = played.watch(&client, &mut d, 1).await;
    played.opened(&mut d).await;
    while !matches!(chat.next().await, Some(ChatEvent::UpToDate)) {}
    forget_machine_chats(&played.home, &played.me()).unwrap();
    assert!(!played.session_folder().exists(), "not deleted at once");
    // The machine tells the chat's status again: nothing of it is kept.
    d.send(WATCH, &proto::ServerMsg::ChatNews(played.status(None, 2))).await;
    let failure = tokio::time::timeout(WAIT, async {
        loop {
            match chat.next().await {
                Some(ChatEvent::Failed(failure)) => return failure,
                Some(_) => {}
                None => panic!("ended without saying"),
            }
        }
    });
    let failure = failure.await.expect("the chat went on");
    assert!(failure.to_string().contains("no longer dials"), "{failure}");
    assert!(!played.session_folder().exists(), "its session's folder was written again");
}

/// A session of `machine` this home keeps something of: its folder.
fn kept_session_of(home: &Path, machine: &[u8; 32]) -> PathBuf {
    let hex = |bytes: &[u8]| bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    let folder = home.join("chat/machines").join(hex(machine)).join(hex(b"#1"));
    std::fs::create_dir_all(folder.join("stillborn")).unwrap();
    std::fs::write(folder.join("stillborn/00000000000000000001-g01"), b"set aside").unwrap();
    folder
}

/// `machine`, dialed by this home, last reached `ago` seconds ago.
fn dialed(machine: [u8; 32], ago: u64) -> proto::MachineInfo {
    proto::MachineInfo {
        name: "other".into(),
        fingerprint: proto::Fingerprint(machine[..8].try_into().unwrap()),
        key: machine,
        addresses: vec!["127.0.0.1:4710".into()],
        gives: proto::Gives::Owner,
        since: 0,
        refused: None,
        ssh: None,
        seen_ago: Some(ago),
        relay: None,
        let_in: vec![],
    }
}

/// This home's daemon, as the test plays it on the home's socket: each
/// connection asks the machines it dials once, and is answered with the
/// list the test gives next.
struct PlayedHome {
    asked: mpsc::UnboundedReceiver<()>,
    answers: mpsc::UnboundedSender<Vec<proto::MachineInfo>>,
    task: tokio::task::JoinHandle<()>,
}

impl PlayedHome {
    fn start(home: &Path) -> PlayedHome {
        let listener = tokio::net::UnixListener::bind(home.join("daemon.sock")).unwrap();
        let (asking, asked) = mpsc::unbounded_channel();
        let (answers, mut answering) = mpsc::unbounded_channel::<Vec<proto::MachineInfo>>();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (r, w) = stream.into_split();
                let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
                proto::recv_hello(&mut rd).await.unwrap().expect("a hello");
                let welcome = proto::Welcome {
                    client_id: 1,
                    role: proto::Role::Owner,
                    capabilities: yori_client::fake::capabilities(proto::PROTOCOL_VERSION),
                };
                proto::send_greeting(&mut wr, &proto::Greeting::Welcome(welcome)).await.unwrap();
                let Some((_, proto::ClientMsg::Machines { id })) = proto::recv_on(&mut rd).await.unwrap() else {
                    panic!("not asked the machines it dials")
                };
                let _ = asking.send(());
                let machines = answering.recv().await.expect("an answer");
                proto::send_on(&mut wr, 0, &proto::ServerMsg::Machines { id, machines }).await.unwrap();
            }
        });
        PlayedHome { asked, answers, task }
    }

    /// Until a client asks.
    async fn asked(&mut self) {
        tokio::time::timeout(WAIT, self.asked.recv()).await.expect("never asked").unwrap();
    }

    /// Answers the next ask with `machines`.
    fn answer(&self, machines: Vec<proto::MachineInfo>) {
        self.answers.send(machines).unwrap();
    }

    /// Until a client asks, answered with `machines`.
    async fn answers(&mut self, machines: Vec<proto::MachineInfo>) {
        self.asked().await;
        self.answer(machines);
    }
}

impl Drop for PlayedHome {
    fn drop(&mut self) {
        self.task.abort();
    }
}
