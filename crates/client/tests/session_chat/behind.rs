//! A home whose client falls behind the chat as it reads, on a machine holding
//! 16 items a chat and sending a watch 4 past what its device took
//! (`YORI_TEST_CHAT_BOUNDS=small`): the machine begins its watch with
//! more held than it sends at once, then lets go of what the client
//! hadn't taken. The client is told it is behind and is up to date then,
//! never waiting for what won't come (`yori chat` prints and ends,
//! `--add` ends); a client opened while it is behind is up to date at
//! once; and one that follows sees it asked out, start afresh, wait, be
//! let in again and read on. The real `yori chat` of the home does the
//! same at the command line: a read ends (exit 1, saying it fell behind),
//! so does `--add`, and `--follow` goes on, printing the chat once the
//! home is in it again. The other device in the chat is the
//! machine's own, its chat done by hand here, so nothing commits the
//! removal until the test says. Linux only: the test learns that kai's
//! client waits for its chat folder from the kernel's list of locks.

#![cfg(target_os = "linux")]

use super::{Chatting, device_of, member, session_of};
use crate::support::{Machine, WAIT, eventually, within};
use std::io::{BufRead as _, BufReader};
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::MetadataExt as _;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use yori_chat::store::{InMemoryKeyPackageStorage, MemoryCounters, MemoryGroups};
use yori_chat::{Chat, ChatKey, Clock, Home, MemoryStores, Received, RelayIdentity, Text, Time};
use yori_client::chat::{DeviceKey, Event, Passed, Post, Refusal, Watch};
use yori_client::session_chat::{ChatEvent, Standing};
use yori_client::{Client, Role, SessionId};

/// More messages than the machine holds untaken for a device away.
const MOST_SAID: usize = 64;

/// Said while kai's client is away: more than a watch is sent at once.
const SAID_AWAY: usize = 6;

#[tokio::test]
async fn a_client_that_falls_behind_as_it_reads_is_up_to_date_then_is_asked_out_and_is_let_in_again() {
    let studio = Machine::holding_little();
    let bob = studio.connect("bob").await;
    let session = session_of(&bob).await.session;
    let mut by_hand = ByHand::open(&studio, bob, &session).await;
    let (kai_home, kai) = member(&studio, &by_hand.client, &session, "kai", Role::Editor).await;
    let kai_device = device_of(&kai_home.home);
    let mut kais = Chatting::open(&kai, &session);
    kais.until_standing(Standing::Waiting).await;
    by_hand.let_in(&kai_device).await;
    kais.until_standing(Standing::Inside).await;
    by_hand.say("before you left").await;
    kais.until_said("before you left").await;
    kais.until_up_to_date_inside().await;
    let up_to_date_before = kais.up_to_dates();

    // Kai's client is away while more is said than a watch is sent at once.
    kai.hold_disconnected(true);
    for n in 0..SAID_AWAY {
        by_hand.say(&format!("while you were away {n}")).await;
    }
    // Back, but busy: another client of kai's home holds its chat folder.
    // The machine begins its watch, the newest held named and the first
    // few sent, and kai's client waits for the folder to take them.
    let busy = ChatFolderLock::take(&kai_home.home);
    kai.hold_disconnected(false);
    let waiting = eventually(WAIT, async || busy.waited_for().then_some(()).ok_or(())).await;
    assert_eq!(waiting, Ok(()), "kai's client never waited for its chat folder");
    // The chat moves on until what was held for kai goes.
    let mut said = 0;
    while !by_hand.asked_to_remove {
        assert!(said < MOST_SAID, "kai never fell behind");
        by_hand.say(&format!("more {said}")).await;
        said += 1;
    }
    drop(busy);
    // Told it is behind, it waits for nothing more: up to date.
    kais.until("up to date again", |c| c.up_to_dates() > up_to_date_before).await;
    assert_eq!(kais.standing(), Some(Standing::Behind), "{:?}", kais.seen);

    // A client opened while it is behind is up to date at once.
    let mut once = Chatting::open(&kai, &session);
    once.until("up to date", |c| c.seen.contains(&ChatEvent::UpToDate)).await;
    assert_eq!(once.standing(), Some(Standing::Behind), "{:?}", once.seen);
    drop(once);

    // At the command line too: a read ends, saying so; so does `--add`;
    // and `--follow` goes on.
    let kai_cli = KaiCli::of(&kai_home, &session);
    for asked in [&[][..], &["--add", "ffffffff", "--yes"]] {
        let said = kai_cli.run(asked);
        assert_eq!(said.status.code(), Some(1), "yori chat {asked:?}: {said:?}");
        let stderr = String::from_utf8_lossy(&said.stderr);
        assert!(stderr.contains("this home fell behind"), "yori chat {asked:?}: {stderr}");
    }
    let follows_too = kai_cli.follow();

    // Asked out, it starts afresh and waits; let in again, it reads on.
    by_hand.commit_removal().await;
    kais.until_standing(Standing::Waiting).await;
    by_hand.let_in(&kai_device).await;
    kais.until_standing(Standing::Inside).await;
    by_hand.say("welcome back").await;
    kais.until_said("welcome back").await;
    follows_too.prints(r#""text":"welcome back""#);
}

/// Kai's `yori chat` of the session, on the session's machine (`--on`).
struct KaiCli<'a> {
    home: &'a Machine,
    args: Vec<String>,
}

impl<'a> KaiCli<'a> {
    fn of(home: &'a Machine, session: &SessionId) -> KaiCli<'a> {
        let machines: serde_json::Value = serde_json::from_str(&home.yori(&["machines", "--json"])).unwrap();
        let studio = machines[0]["name"].as_str().expect("kai's home dials the session's machine").to_string();
        let args = ["chat", session.as_str(), "--on", &studio].map(String::from).to_vec();
        KaiCli { home, args }
    }

    fn command(&self, more: &[&str]) -> std::process::Command {
        let args: Vec<&str> = self.args.iter().map(String::as_str).chain(more.iter().copied()).collect();
        self.home.yori_command(&args)
    }

    fn run(&self, more: &[&str]) -> std::process::Output {
        self.command(more).output().unwrap()
    }

    fn follow(&self) -> Following {
        let mut child = self.command(&["--follow", "--json"]).stdout(Stdio::piped()).spawn().unwrap();
        let (lines, printed) = std::sync::mpsc::channel();
        let stdout = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if lines.send(line).is_err() {
                    return;
                }
            }
        });
        Following { child, printed }
    }
}

/// A `yori chat --follow` running: what it prints, line by line. Ended
/// when dropped.
struct Following {
    child: std::process::Child,
    printed: std::sync::mpsc::Receiver<String>,
}

impl Following {
    /// Waits until it prints a line holding `text`.
    fn prints(&self, text: &str) {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match self.printed.recv_timeout(left) {
                Ok(line) if line.contains(text) => return,
                Ok(_) => {}
                Err(why) => panic!("`yori chat --follow` never printed {text}: {why}"),
            }
        }
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A home's chat folder, held as another client of the home holds it.
struct ChatFolderLock(std::fs::File);

impl ChatFolderLock {
    fn take(home: &Path) -> ChatFolderLock {
        let file = std::fs::OpenOptions::new().write(true).open(home.join("chat/lock")).unwrap();
        // SAFETY: flock on a descriptor this owns; dropping it lets go.
        assert_eq!(unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) }, 0);
        ChatFolderLock(file)
    }

    /// Whether someone waits for it, as the kernel lists locks.
    fn waited_for(&self) -> bool {
        let inode = self.0.metadata().unwrap().ino();
        let locks = std::fs::read_to_string("/proc/locks").unwrap();
        locks.lines().any(|line| line.contains("->") && line.contains(&format!(":{inode} ")))
    }
}

type HandChat = Chat<MemoryGroups, InMemoryKeyPackageStorage, MemoryCounters>;

/// The machine's own device in the session's chat, its cryptography done
/// here as a client would, and nothing more than the test says.
struct ByHand {
    client: Client,
    session: SessionId,
    watch: Watch,
    chat: HandChat,
    /// The machine asked the chat to remove a device: no message is
    /// sealed until it is committed.
    asked_to_remove: bool,
}

impl ByHand {
    /// Opens `session`'s chat, the first device in it.
    async fn open(studio: &Machine, client: Client, session: &SessionId) -> ByHand {
        let mut watch = client.watch_chat(session).unwrap();
        let Some(Event::Watching { status, .. }) = within("watching", watch.next()).await else { panic!("no watch") };
        let device_key = yori_net::key::load(&studio.home).unwrap();
        let key = ChatKey::generate().unwrap();
        let bound = key.bind(&device_key);
        let home = Home::new(key, bound, MemoryStores::default(), Arc::new(WallClock)).unwrap();
        let yori_client::chat::Now::None { next, .. } = &status.chat else { panic!("a chat already: {status:?}") };
        let id = yori_chat::ChatId::from_bytes(yori_proto::chat_id::chat_id(next, &[4; 16]).to_vec());
        let chat = home.create(&RelayIdentity::from_bytes(status.relay().expect("a relay")).unwrap(), &id).unwrap();
        assert_eq!(within("opening", client.open_chat(session, chat.public_state().unwrap())).await, Ok(Ok(())));
        let session = session.clone();
        ByHand { client, session, watch, chat, asked_to_remove: false }
    }

    async fn say(&mut self, text: &str) {
        let sent = self.chat.send(Text::new(text).unwrap()).unwrap();
        self.post(Post::ToChat(sent.ciphertext)).await;
    }

    /// Adds `device`, which waits, with the key package the machine gives.
    async fn let_in(&mut self, device: &DeviceKey) {
        let asked = within("a key package", self.client.chat_key_package(&self.session, *device)).await;
        let package = asked.unwrap().unwrap();
        let change = self.chat.add(&package, &yori_net::PublicKey::from_bytes(*device).unwrap()).unwrap();
        self.post(Post::Add { commit: change.commit, welcome: change.welcome.unwrap() }).await;
    }

    /// Commits the removal the machine asked for.
    async fn commit_removal(&mut self) {
        let change = self.chat.commit().unwrap();
        self.post(Post::ToChat(change.commit)).await;
        self.asked_to_remove = false;
    }

    /// Posts `post`, then takes everything held for this device through
    /// it, saying so. A message refused as the machine's request to remove
    /// a device waits for its commit is dropped, and that request taken.
    async fn post(&mut self, post: Post) {
        match within("posting", self.client.post_chat(&self.session, post)).await.unwrap() {
            Ok(posted) => self.take_until(|_, order| order >= posted.order).await,
            Err(Refusal::CommitFirst(_)) => self.take_until(|by_hand, _| by_hand.asked_to_remove).await,
            Err(refusal) => panic!("refused: {refusal:?}"),
        }
    }

    /// Takes what is held for this device, saying so, until `done` holds
    /// after an item, by its order.
    async fn take_until(&mut self, done: impl Fn(&ByHand, u64) -> bool) {
        loop {
            let Some(event) = within("taking", self.watch.next()).await else { panic!("the watch ended") };
            let Event::Item(item) = event else { continue };
            if let Passed::ToChat(bytes) = &item.what
                && let Ok(Received::Proposal(_)) = self.chat.receive(bytes)
            {
                self.asked_to_remove = true;
            }
            within("taken", self.client.chat_taken(&self.session, self.chat.id().as_bytes(), item.order))
                .await
                .unwrap()
                .unwrap();
            if done(self, item.order) {
                return;
            }
        }
    }
}

struct WallClock;

impl Clock for WallClock {
    fn now(&self) -> Time {
        let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
        Time::from_unix_millis(u64::try_from(since.as_millis()).unwrap())
    }
}
