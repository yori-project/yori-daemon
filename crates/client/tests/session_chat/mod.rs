//! Chat in a session through the client crate: homes
//! that open a session's chat with [`Client::chat`], each in a scratch
//! home of its own with its own daemon, against the session's machine's
//! real daemon, which relays. The cryptography is the client crate's
//! own; nothing here makes a key or seals a message but where a test
//! plays a client that does it by hand.

mod again;
mod away;
mod behind;
mod caller;
mod cannot_follow;
mod commit_unknown;
mod continuity;
mod crash;
mod early_welcome;
mod ended;
mod follow;
mod full;
mod in_the_clear;
mod letters;
mod lock;
mod major_one;
mod offers;
mod owner_removal;
mod owners;
mod played;
mod reading;
mod refused_posts;
mod removal;
mod retention;
mod room;
mod sessions_left_alone;
mod signals;
mod stale;
mod together;
mod unexpected;

use crate::support::{Machine, WAIT, within};
use std::path::Path;
use yori_client::chat::DeviceKey;
use yori_client::session_chat::{Backlog, ChatEvent, ChatStatus, Entry, Happened, NotAccepted, SessionChat, Standing};
use yori_client::{
    Client, InviteEvent, Options, PairWith, PairingEvent, Role, SessionId, Size, StartTerminal, Started,
};

/// A session's chat as one client sees it: everything it was told.
pub struct Chatting {
    pub chat: SessionChat,
    pub seen: Vec<ChatEvent>,
    /// Its client's machine, as the client sees it: said when a wait
    /// times out (the daemon's log is said by the [`Machine`] it ran on).
    machine: yori_client::MachineStates,
    /// A person here accepts a welcome the session's machine's own device
    /// offers (always offered), as each home of these tests
    /// whose adder is the studio's own client would.
    accepts_the_machine: bool,
}

impl Chatting {
    /// `client`'s chat of `session`, as it opens.
    pub fn open(client: &Client, session: &SessionId) -> Chatting {
        let chat = client.chat(session, Backlog::All).expect("the chat opens");
        Chatting { chat, seen: Vec::new(), machine: client.state(), accepts_the_machine: true }
    }

    /// Stop this client's work on the chat, as dropping it does, once
    /// nothing of it writes to its home's chat folder any more: before a
    /// test changes that folder by hand.
    pub async fn close(self) {
        within("the chat to stop", self.chat.close_for_tests()).await;
    }

    /// As [`Chatting::open`], nobody here accepting any offered welcome.
    pub fn open_accepting_nothing(client: &Client, session: &SessionId) -> Chatting {
        Chatting { accepts_the_machine: false, ..Chatting::open(client, session) }
    }

    /// Takes what the chat tells until `check` holds of all it was told.
    pub async fn until(&mut self, what: &str, check: impl Fn(&Chatting) -> bool) {
        let waiting = async {
            while !check(self) {
                let event = self.chat.next().await.unwrap_or_else(|| panic!("the chat ended before {what}"));
                if let ChatEvent::Failed(failure) = &event {
                    panic!("the chat failed before {what}: {failure}");
                }
                // Once as each offer comes: a status told again changes nothing.
                if let ChatEvent::Status(ChatStatus { standing, .. }) = &event
                    && let Standing::Offered { by, the_machine: true } = standing
                    && self.accepts_the_machine
                    && self.standing() != Some(*standing)
                {
                    // One that moved on meanwhile (its chat ended) is no
                    // offer any more: nothing is accepted.
                    let accepted = self.chat.accept(*by).await;
                    assert!(matches!(accepted, Ok(Ok(()) | Err(NotAccepted::NotOffered))), "{accepted:?}");
                }
                self.seen.push(event);
            }
        };
        if tokio::time::timeout(WAIT, waiting).await.is_err() {
            let machine = self.machine.now();
            panic!(
                "timed out after {} s waiting for {what}, its machine {machine:?}; the chat told {:#?}",
                WAIT.as_secs(),
                self.seen
            );
        }
    }

    /// Until this home stands as `standing` in the chat.
    pub async fn until_standing(&mut self, standing: Standing) {
        self.until(&format!("standing {standing:?}"), |c| c.standing() == Some(standing)).await;
    }

    /// Until this home is in the chat and was told it is up to date.
    pub async fn until_up_to_date_inside(&mut self) {
        self.until("in the chat and up to date", |c| {
            c.standing() == Some(Standing::Inside) && c.seen.contains(&ChatEvent::UpToDate)
        })
        .await;
    }

    /// How many times it was told it is up to date: asked only by the
    /// tests of a device that fell behind, which run on Linux alone.
    #[cfg(target_os = "linux")]
    pub fn up_to_dates(&self) -> usize {
        self.seen.iter().filter(|event| **event == ChatEvent::UpToDate).count()
    }

    /// Until a message saying `text` is kept.
    pub async fn until_said(&mut self, text: &str) {
        self.until(&format!("{text:?} kept"), |c| c.texts().iter().any(|said| said == text)).await;
    }

    /// Sends `text`, and waits until the machine ordered it.
    pub async fn say(&self, text: &str) {
        let said = within("sending", self.chat.send(text)).await;
        assert!(matches!(said, Ok(Ok(_))), "{text:?} wasn't sent: {said:?}");
    }

    /// Where this home stood last.
    pub fn standing(&self) -> Option<Standing> {
        self.seen.iter().rev().find_map(|event| match event {
            ChatEvent::Status(status) => Some(status.standing),
            _ => None,
        })
    }

    /// Every entry kept, as told.
    pub fn entries(&self) -> Vec<&Entry> {
        self.seen
            .iter()
            .filter_map(|event| match event {
                ChatEvent::Kept(entry) => Some(entry),
                _ => None,
            })
            .collect()
    }

    /// The text of every message kept, as told.
    pub fn texts(&self) -> Vec<String> {
        self.messages().into_iter().map(|(_, text)| text).collect()
    }

    /// Every message kept, by its sender's device.
    pub fn messages(&self) -> Vec<(DeviceKey, String)> {
        let message = |entry: &&Entry| match &entry.what {
            Happened::Message { number, text, .. } => Some((number.sender, text.clone())),
            _ => None,
        };
        self.entries().iter().filter_map(message).collect()
    }
}

/// A session of `client`'s machine, with a terminal running in it.
pub async fn session_of(client: &Client) -> Started {
    let what = StartTerminal {
        session: None,
        folder: None,
        command: Some(vec!["/bin/cat".into()]),
        size: Size { cols: 80, rows: 24 },
        keep: Some(false),
        conversation: None,
    };
    within("starting a terminal", client.start(what)).await.unwrap()
}

/// Another person: `name`, at a machine of their own, given `role` in
/// `session` on `studio` by an invite `owner` makes and confirms
/// ([`let_in`]). Their machine (kept for the test) and their client of
/// `studio`.
pub async fn member(
    studio: &Machine,
    owner: &Client,
    session: &SessionId,
    name: &str,
    role: Role,
) -> (Machine, Client) {
    let home = Machine::new();
    let client = let_in(studio, owner, session, &home, name, role).await;
    (home, client)
}

/// `name`, at `home`, given `role` in `session` on `studio` by an invite
/// `owner` makes and confirms, both saying yes: their client of
/// `studio`. The invite is waited on until it says they were let in, as
/// the app does: that is when `owner`'s home remembers it let them in.
pub async fn let_in(
    studio: &Machine,
    owner: &Client,
    session: &SessionId,
    home: &Machine,
    name: &str,
    role: Role,
) -> Client {
    let_in_as(studio, owner, session, home, (name, role), |options| options).await
}

/// [`let_in`], their client of `studio` connecting with the options
/// `client` makes of their home's.
pub async fn let_in_as(
    studio: &Machine,
    owner: &Client,
    session: &SessionId,
    home: &Machine,
    (name, role): (&str, Role),
    client: fn(Options) -> Options,
) -> Client {
    let local = home.connect(name).await;
    let ten = std::time::Duration::from_secs(600);
    let mut invitation =
        within("inviting", owner.invite(session, role, ten, yori_client::JoinFrom::Networks)).await.unwrap();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("it listens").to_string();
    let joining = within("joining", local.join(invitation.code(), &at, Some(name))).await.unwrap();
    let Some(InviteEvent::JoinRequest { join, .. }) = within("asked", invitation.next()).await else {
        panic!("the owner wasn't asked")
    };
    invitation.confirm(join, true).unwrap();
    let joined = within("joined", joining.confirm(true)).await.unwrap();
    loop {
        match within("let in", invitation.next()).await {
            Some(InviteEvent::Joined { .. }) => break,
            Some(InviteEvent::Notice(_)) => {}
            other => panic!("not let in: {other:?}"),
        }
    }
    within("reaching it", Client::connect_to_with(client(home.options(name)), &joined.machine.name)).await.unwrap()
}

/// The chat's own files of `home`: each chat's state, by chat.
pub fn chat_states(home: &Path) -> Vec<std::path::PathBuf> {
    files_under(&home.join("chat/chats")).into_iter().filter(|file| file.ends_with("state")).collect()
}

/// Another of the owner's machines, paired with `studio` by `owner`'s
/// window, both people saying yes: an owner of `studio` now, so in every
/// session there. Its machine and its client of `studio`.
pub async fn paired(studio: &Machine, owner: &Client, name: &str) -> (Machine, Client) {
    let laptop = Machine::new();
    let local = laptop.connect(name).await;
    let mut window = within("opening a window", owner.open_pairing()).await.unwrap();
    let net: serde_json::Value = serde_json::from_str(&studio.yori(&["net", "--json"])).unwrap();
    let at = net["listening"][0].as_str().expect("a window listens").to_string();
    let mut dial = within("pairing", local.pair(&at, PairWith::default())).await.unwrap();
    for pairing in [&mut window, &mut dial] {
        let code = within("a code", pairing.next()).await;
        assert!(matches!(code, Some(PairingEvent::Code { .. })), "{code:?}");
        pairing.confirm(true).unwrap();
    }
    let mut called = String::new();
    for pairing in [&mut window, &mut dial] {
        loop {
            match within("paired", pairing.next()).await {
                Some(PairingEvent::Paired { name, .. }) => break called = name,
                Some(PairingEvent::PeerConfirmed | PairingEvent::Notice(_)) => {}
                other => panic!("not paired: {other:?}"),
            }
        }
    }
    let client = within("reaching it", Client::connect_to_with(laptop.options(name), &called)).await.unwrap();
    (laptop, client)
}

/// The device key of `home`: what it is in every chat.
pub fn device_of(home: &Path) -> DeviceKey {
    *yori_net::key::load(home).unwrap().public().as_bytes()
}

/// Every file under `folder`, followed into folders.
pub fn files_under(folder: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else { return files };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files.extend(files_under(&path)),
            Ok(kind) if kind.is_file() => files.push(path),
            _ => {}
        }
    }
    files
}
