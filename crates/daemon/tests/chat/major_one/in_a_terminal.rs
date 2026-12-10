//! A call in major 1 from inside a terminal another key's person started
//! is never that person's device in chat: their keys aren't on this
//! machine, so every chat request is refused `NotThisHome`, as in legacy.
//! The call is this test binary run again as a process carrying that
//! terminal's token ([`a_chat_client_carrying_a_terminals_token`]).

use super::super::harness::{Major, Person, Room, WAIT};
use bytes::Bytes;
use std::path::Path;
use std::time::Instant;
use tokio::io::AsyncWriteExt as _;
use yori_daemon::Daemon;
use yori_proto::major::SPOKEN_AFTER_LEGACY;
use yori_proto::settle::answer::{Answer, Heard, read_answer};
use yori_proto::settle::preamble::encode_preamble;
use yori_proto::{self as proto, ClientMsg, Role, ServerMsg, m1};

#[tokio::test(flavor = "multi_thread")]
async fn a_call_from_a_members_terminal_is_refused_chat_as_not_this_home_in_major_1() {
    let room = Room::new_in(Major::One).await;
    let socket = room.home.0.join("t.sock");
    tokio::spawn(room.d.clone().serve_unix(Daemon::bind_unix(&socket).unwrap()));
    let mut kai = Person::member_in(&room.d, "kai", "api", Role::Editor, Major::One).await;
    let token_file = room.home.0.join("token");
    let script = format!("echo $YORI_TERMINAL_TOKEN > {}; exec cat", token_file.display());
    let command = Some(vec!["/bin/sh".to_string(), "-c".to_string(), script]);
    let start = |id, session| ClientMsg::Start {
        id,
        session,
        name: None,
        command,
        cwd: None,
        cols: 80,
        rows: 24,
        keep: None,
        conversation: None,
    };
    let started = kai.ask(start).await;
    assert!(matches!(started, ServerMsg::Created { .. }), "{started:?}");
    let token = token_written(&token_file).await;

    let exe = std::env::current_exe().unwrap();
    let child = tokio::task::spawn_blocking(move || {
        let mut child = std::process::Command::new(exe);
        child.args(["--exact", "chat::major_one::in_a_terminal::a_chat_client_carrying_a_terminals_token"]);
        child.args(["--ignored", "--nocapture"]).env("YORI_TEST_SOCKET", &socket);
        child.env("YORI_TERMINAL_TOKEN", token).stdin(std::process::Stdio::null());
        child.output().unwrap()
    });
    let output = child.await.unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(said.contains("ANSWER: ChatRefused { id: 1, refusal: NotThisHome }"), "{said}");
}

/// The token the terminal wrote to `file`, once it has.
async fn token_written(file: &Path) -> String {
    let deadline = Instant::now() + WAIT;
    loop {
        let token = std::fs::read_to_string(file).unwrap_or_default().trim().to_string();
        if token.len() == 32 {
            return token;
        }
        assert!(Instant::now() < deadline, "no token written: {token:?}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// Not a test: a client in major 1 run by the test above, carrying a
/// terminal's token. It asks to watch the chat of `api` on the socket
/// `YORI_TEST_SOCKET` and prints `ANSWER: <answer>`.
#[tokio::test]
#[ignore = "run by the test above, as a process carrying a terminal's token"]
async fn a_chat_client_carrying_a_terminals_token() {
    let Ok(socket) = std::env::var("YORI_TEST_SOCKET") else { return };
    let (mut r, mut w) = tokio::net::UnixStream::connect(socket).await.unwrap().into_split();
    w.write_all(&encode_preamble(SPOKEN_AFTER_LEGACY)).await.unwrap();
    assert_eq!(read_answer(&mut r).await.unwrap(), Heard::Answer(Answer::Chosen(1)));
    let (mut rd, mut wr) = (proto::reader(r), proto::writer(w));
    let hello = m1::Hello { name: "kai".into(), capabilities: vec![proto::capability::CHAT.into()] };
    proto::send_frame(&mut wr, Bytes::from(m1::encode_hello(&hello))).await.unwrap();
    let greeting = proto::recv_frame(&mut rd).await.unwrap().expect("a greeting");
    assert!(matches!(m1::decode_greeting(&greeting).unwrap(), m1::Greeting::Welcome(_)));
    let watch = m1::encode_client(0, &ClientMsg::ChatWatch { id: 1, session: "api".into() }).unwrap();
    proto::send_frame(&mut wr, Bytes::from(watch)).await.unwrap();
    let answer = proto::recv_frame(&mut rd).await.unwrap().expect("an answer");
    match m1::decode_told(&answer).unwrap() {
        m1::Told::Message { msg, .. } => println!("ANSWER: {msg:?}"),
        other => println!("ANSWER: not a message, {other:?}"),
    }
}
