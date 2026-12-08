//! History from before a pane attached:
//! `AttachWithHistory` gets the newest lines of the terminal's scrollback
//! after `Attached` and before anything else, in pieces within the
//! channel's credit, at most `MAX_HISTORY_LINES` lines and
//! `MAX_HISTORY_BYTES` bytes; only where the connection may watch it.

use bytes::Bytes;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{DuplexStream, ReadHalf, WriteHalf};
use tokio::time::timeout;
use yori_daemon::{Daemon, Grant};
use yori_proto::{
    self as proto, CHANNEL_CREDIT, ClientMsg, Greeting, HISTORY_PIECE, Hello, MAX_HISTORY_BYTES, MAX_HISTORY_LINES,
    PROTOCOL_VERSION, Role, ServerMsg,
};
use yori_vt::Screen;

/// How long anything a test waits for may take: its terminals run real
/// programs, which a loaded machine can be slow to start.
const WAIT: Duration = Duration::from_secs(30);

struct Client {
    rd: proto::Reader<ReadHalf<DuplexStream>>,
    wr: proto::Writer<WriteHalf<DuplexStream>>,
    /// Credit is granted back for what it reads while this is set.
    granting: bool,
}

/// What one attach showed: the redraw `Attached` carried, the history's
/// pieces in order, and the screen they make, applied as a pane applies
/// them (fresh, the history, its end, then the redraw).
struct Shown {
    screen: Bytes,
    pieces: Vec<Bytes>,
    view: Screen,
}

impl Client {
    async fn connect(daemon: &Arc<Daemon>, name: &str, grant: Grant) -> Client {
        let (ours, theirs) = tokio::io::duplex(8 << 20);
        let (r, w) = tokio::io::split(theirs);
        tokio::spawn(daemon.clone().serve(r, w, grant));
        let (r, w) = tokio::io::split(ours);
        let mut c = Client { rd: proto::reader(r), wr: proto::writer(w), granting: true };
        proto::send_hello(&mut c.wr, &Hello { version: PROTOCOL_VERSION, name: name.into() }).await.unwrap();
        match proto::recv_greeting(&mut c.rd).await.unwrap() {
            Some(Greeting::Welcome(w)) => assert!(w.capabilities.iter().any(|c| c == "history")),
            other => panic!("expected Welcome, got {other:?}"),
        }
        c
    }

    async fn send(&mut self, channel: u16, msg: ClientMsg) {
        proto::send_on(&mut self.wr, channel, &msg).await.unwrap();
    }

    /// The next message (events passed over), granting its credit back
    /// while granting.
    async fn next(&mut self) -> (u16, ServerMsg) {
        loop {
            let (channel, msg): (u16, ServerMsg) = timeout(WAIT, proto::recv_on(&mut self.rd))
                .await
                .expect("timed out waiting for the daemon")
                .unwrap()
                .expect("the daemon hung up");
            if self.granting && msg.credited() > 0 {
                let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
                self.send(channel, credit).await;
            }
            if !matches!(msg, ServerMsg::Event { .. }) {
                return (channel, msg);
            }
        }
    }

    /// The next message within `within`, if one comes.
    async fn next_within(&mut self, within: Duration) -> Option<(u16, ServerMsg)> {
        timeout(within, self.next()).await.ok()
    }

    /// Start `command` as terminal `name` in a new session, `cols` wide:
    /// its address.
    async fn create(&mut self, name: &str, command: &str, cols: u16) -> String {
        let command = Some(vec!["/bin/sh".into(), "-c".into(), command.into()]);
        let create = ClientMsg::Create {
            id: 1,
            name: Some(name.into()),
            command,
            cwd: Some("/".into()),
            cols,
            rows: 24,
            keep: None,
            conversation: None,
        };
        self.send(0, create).await;
        loop {
            match self.next().await.1 {
                ServerMsg::Created { terminal, .. } => return terminal,
                ServerMsg::Error { message, .. } => panic!("couldn't start {name}: {message}"),
                _ => {}
            }
        }
    }

    /// Attach `terminal` plainly, and read until its screen shows `text`.
    async fn watch_until(&mut self, terminal: &str, cols: u16, text: &str) -> u16 {
        self.send(0, ClientMsg::Attach { id: 2, terminal: terminal.into(), cols, rows: 24 }).await;
        let mut view = None;
        let mut channel = 0;
        loop {
            match self.next().await {
                (c, ServerMsg::Attached { cols, rows, screen, .. }) => {
                    let mut v = Screen::new(cols, rows).unwrap();
                    v.feed(&screen);
                    view = Some(v);
                    channel = c;
                }
                (_, ServerMsg::Output(b)) => view.as_mut().expect("output before Attached").feed(&b),
                // A client that reads more slowly than the program writes
                // (a loaded machine) falls behind and is sent the screen
                // from scratch instead of the output it missed: what it
                // shows is that.
                (_, ServerMsg::Screen(b)) => {
                    let (cols, rows) = view.as_ref().map_or((cols, 24), Screen::size);
                    let mut v = Screen::new(cols, rows).unwrap();
                    v.feed(&b);
                    view = Some(v);
                }
                (_, ServerMsg::Error { id: Some(_), message }) => panic!("couldn't attach: {message}"),
                _ => {}
            }
            if view.as_ref().is_some_and(|v| v.text().contains(text)) {
                return channel;
            }
        }
    }

    /// Attach `terminal` asking for `lines` of history: what came, up to
    /// the history's last piece. Nothing else may come in between.
    async fn attach_with_history(&mut self, terminal: &str, cols: u16, lines: u32) -> Shown {
        let attach = ClientMsg::AttachWithHistory { id: 3, terminal: terminal.into(), cols, rows: 24, lines };
        self.send(0, attach).await;
        let (channel, cols, rows, screen) = loop {
            match self.next().await {
                (c, ServerMsg::Attached { cols, rows, screen, .. }) => break (c, cols, rows, screen),
                (_, ServerMsg::Error { id: Some(_), message }) => panic!("couldn't attach: {message}"),
                _ => {}
            }
        };
        self.history(channel, cols, rows, screen).await
    }

    /// The history after `Attached`, up to its last piece.
    async fn history(&mut self, channel: u16, cols: u16, rows: u16, screen: Bytes) -> Shown {
        let mut view = Screen::new(cols, rows).unwrap();
        let mut pieces = Vec::new();
        loop {
            match self.next().await {
                (c, ServerMsg::History { bytes, last }) if c == channel => {
                    view.feed(&bytes);
                    pieces.push(bytes);
                    if last {
                        break;
                    }
                }
                (c, other) if c == channel => panic!("{other:?} came before the history ended"),
                _ => {}
            }
        }
        view.end_history();
        view.feed(&screen);
        Shown { screen, pieces, view }
    }

    /// End the program of `terminal`.
    async fn end(&mut self, terminal: &str) {
        self.send(0, ClientMsg::Kill { id: 9, terminal: terminal.into() }).await;
        while !matches!(self.next().await.1, ServerMsg::Done { id: 9 } | ServerMsg::Error { id: Some(9), .. }) {}
    }
}

/// A shell that prints `n` numbered lines, then `printed`, and waits.
fn prints(n: usize) -> String {
    format!("i=1; while [ $i -le {n} ]; do echo line-$i; i=$((i+1)); done; echo printed; exec cat")
}

#[tokio::test]
async fn history_comes_before_anything_else_and_fills_the_scrollback() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Grant::Machine).await;
    let pair = owner.create("pair", &prints(300), 80).await;
    let driving = owner.watch_until(&pair, 80, "printed").await;

    let mut desk = Client::connect(&daemon, "desk", Grant::Machine).await;
    let shown = desk.attach_with_history(&pair, 80, MAX_HISTORY_LINES).await;
    let scrollback = shown.view.scrollback();
    assert!(scrollback.iter().any(|r| r == "line-1"), "{scrollback:?}");
    assert!(scrollback.iter().any(|r| r == "line-250"), "{scrollback:?}");
    assert!(shown.view.text().contains("printed"), "the screen as it is, after the history");
    // What it shows is what the daemon's screen has: its scrollback, row
    // for row, and the same visible rows as a plain attach.
    let mut plain = Screen::new(80, 24).unwrap();
    plain.feed(&shown.screen);
    assert_eq!(shown.view.rows(), plain.rows());
    let numbered = |r: &String| r.strip_prefix("line-").and_then(|n| n.parse::<usize>().ok());
    let lines: Vec<usize> = scrollback.iter().filter_map(numbered).collect();
    assert_eq!(lines, (1..=scrollback.len()).collect::<Vec<_>>(), "every row printed, in order, none twice");

    // Live output carries on after it, on the same channel.
    owner.send(driving, ClientMsg::Input(Bytes::from_static(b"after\n"))).await;
    loop {
        if let (_, ServerMsg::Output(b)) = desk.next().await
            && String::from_utf8_lossy(&b).contains("after")
        {
            break;
        }
    }
    owner.end(&pair).await;
}

#[tokio::test]
async fn a_plain_attach_gets_no_history() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Grant::Machine).await;
    let pair = owner.create("pair", &prints(100), 80).await;
    owner.watch_until(&pair, 80, "printed").await;
    let mut desk = Client::connect(&daemon, "desk", Grant::Machine).await;
    desk.send(0, ClientMsg::Attach { id: 2, terminal: pair.clone(), cols: 80, rows: 24 }).await;
    while let Some((_, msg)) = desk.next_within(Duration::from_millis(500)).await {
        assert!(!matches!(msg, ServerMsg::History { .. }), "history came unasked");
    }
    owner.end(&pair).await;
}

#[tokio::test]
async fn only_the_newest_lines_come_and_no_more_than_the_most() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Grant::Machine).await;
    let pair = owner.create("pair", &prints(300), 80).await;
    owner.watch_until(&pair, 80, "printed").await;

    // Asking for 10 gets the newest 100: what's asked for is rounded up to
    // 100, 1,000 or the most.
    let mut desk = Client::connect(&daemon, "desk", Grant::Machine).await;
    let shown = desk.attach_with_history(&pair, 80, 10).await;
    let scrollback = shown.view.scrollback();
    assert_eq!(scrollback.len(), 100, "{scrollback:?}");
    assert!(scrollback.first().is_some_and(|r| r.starts_with("line-")) && !scrollback.contains(&"line-1".into()));

    // Asking for more than the most is held at the most, never refused.
    let mut more = Client::connect(&daemon, "more", Grant::Machine).await;
    let all = more.attach_with_history(&pair, 80, u32::MAX).await;
    assert!(all.view.scrollback().iter().any(|r| r == "line-1"));

    // None at all: an empty last piece, then the screen.
    let mut none = Client::connect(&daemon, "none", Grant::Machine).await;
    let shown = none.attach_with_history(&pair, 80, 0).await;
    assert_eq!(shown.pieces, [Bytes::new()]);
    assert!(shown.view.scrollback().is_empty());
    assert!(shown.view.text().contains("printed"));
    owner.end(&pair).await;
}

#[tokio::test]
async fn joiners_at_the_same_state_share_one_history() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Grant::Machine).await;
    let pair = owner.create("pair", &prints(200), 80).await;
    owner.watch_until(&pair, 80, "printed").await;
    let before = daemon.histories_built(&pair).unwrap();
    for name in ["one", "two", "three"] {
        let mut c = Client::connect(&daemon, name, Grant::Machine).await;
        let shown = c.attach_with_history(&pair, 80, MAX_HISTORY_LINES).await;
        assert!(shown.view.scrollback().iter().any(|r| r == "line-1"));
    }
    assert_eq!(daemon.histories_built(&pair).unwrap() - before, 1);
    owner.end(&pair).await;
}

#[tokio::test]
async fn asking_for_other_numbers_of_lines_shares_a_few_histories() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Grant::Machine).await;
    let pair = owner.create("pair", &prints(1500), 80).await;
    owner.watch_until(&pair, 80, "printed").await;
    let before = daemon.histories_built(&pair).unwrap();
    // Every attach asks for a number of its own: each is rounded up to 100,
    // 1,000 or the most, so the screen's history is written out three
    // times at most, however many ask.
    let asked = [1, 2, 99, 100, 101, 555, 999, 1_000, 1_001, 5_000, 9_999, MAX_HISTORY_LINES, u32::MAX];
    for (n, lines) in asked.into_iter().enumerate() {
        let mut c = Client::connect(&daemon, &format!("c{n}"), Grant::Machine).await;
        let shown = c.attach_with_history(&pair, 80, lines).await;
        let got = shown.view.scrollback().len();
        match lines {
            ..=100 => assert_eq!(got, 100, "{lines} lines asked for"),
            101..=1_000 => assert_eq!(got, 1_000, "{lines} lines asked for"),
            // Every row it has (fewer than the most).
            _ => assert!(got > 1_400 && got < 1_501, "{lines} lines asked for, {got} came"),
        }
    }
    assert_eq!(daemon.histories_built(&pair).unwrap() - before, 3);
    owner.end(&pair).await;
}

/// A long history (wider lines than a screen keeps, more than it keeps)
/// is cut to `MAX_HISTORY_BYTES`, the oldest rows left out, in pieces of
/// at most `HISTORY_PIECE`, and a client that grants nothing back is sent
/// no more than its channel's credit until it does.
#[tokio::test]
async fn a_long_history_goes_in_pieces_within_the_credit_and_its_bound() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Grant::Machine).await;
    // 12,000 lines of 501 characters: about 6 MB, more than the bound.
    let awk = r#"awk 'BEGIN { for (i = 0; i < 12000; i++) { printf "%05d ", i; for (j = 0; j < 99; j++) printf "abcde"; print "" } }'; echo printed; exec cat"#;
    let long = owner.create("long", awk, 600).await;
    owner.watch_until(&long, 600, "printed").await;

    let mut slow = Client::connect(&daemon, "slow", Grant::Machine).await;
    slow.granting = false;
    let attach =
        ClientMsg::AttachWithHistory { id: 3, terminal: long.clone(), cols: 600, rows: 24, lines: MAX_HISTORY_LINES };
    slow.send(0, attach).await;
    let (channel, cols, rows, screen) = loop {
        match slow.next().await {
            (c, ServerMsg::Attached { cols, rows, screen, .. }) => break (c, cols, rows, screen),
            (_, ServerMsg::Error { id: Some(_), message }) => panic!("couldn't attach: {message}"),
            _ => {}
        }
    };
    // Without credit back, at most a channel's worth comes.
    let mut first = Vec::new();
    while let Some((_, msg)) = slow.next_within(Duration::from_millis(500)).await {
        first.push(msg);
    }
    let sent: usize = first.iter().map(ServerMsg::credited).sum();
    assert!(sent <= CHANNEL_CREDIT as usize, "{sent} bytes of credit taken without a grant");
    assert!(first.iter().all(|m| matches!(m, ServerMsg::History { last: false, .. })), "nothing else yet");
    let mut view = Screen::new(cols, rows).unwrap();
    let mut pieces: Vec<Bytes> = Vec::new();
    for msg in &first {
        if let ServerMsg::History { bytes, .. } = msg {
            view.feed(bytes);
            pieces.push(bytes.clone());
        }
    }
    // Credit back for those, and from now on: the rest comes.
    slow.granting = true;
    slow.send(channel, ClientMsg::Credit { bytes: u32::try_from(sent).unwrap() }).await;
    let rest = slow.history(channel, cols, rows, screen).await;
    pieces.extend(rest.pieces.iter().cloned());
    for piece in &rest.pieces {
        view.feed(piece);
    }
    view.end_history();
    view.feed(&rest.screen);

    assert!(pieces.iter().all(|p| p.len() <= HISTORY_PIECE));
    let total: usize = pieces.iter().map(Bytes::len).sum();
    assert!(total <= MAX_HISTORY_BYTES && total > MAX_HISTORY_BYTES / 2, "{total} bytes");
    let scrollback = view.scrollback();
    assert!(scrollback.len() < 12_000, "the oldest are left out: {}", scrollback.len());
    // The newest are kept: up to the row just above the screen.
    let number = |r: &String| r.split(' ').next().and_then(|n| n.parse::<usize>().ok());
    let newest = scrollback.last().and_then(number);
    assert!(newest.is_some_and(|n| n > 11_950), "{newest:?}");
    assert!(!scrollback.iter().any(|r| r.starts_with("00000 ")));
    owner.end(&long).await;
}

#[tokio::test]
async fn history_goes_only_where_the_terminal_may_be_watched() {
    let daemon = Daemon::new();
    let mut owner = Client::connect(&daemon, "owner", Grant::Machine).await;
    let secret = owner.create("secret", &prints(100), 80).await;
    owner.watch_until(&secret, 80, "printed").await;
    let open = owner.create("open", "exec cat", 80).await;

    // A member of another session only: refused, with nothing opened.
    let other = daemon.session_id(open.split('/').next().unwrap()).unwrap();
    let mut kai = Client::connect(&daemon, "kai", Grant::sessions([(other, Role::Viewer)])).await;
    let attach = ClientMsg::AttachWithHistory { id: 3, terminal: secret.clone(), cols: 80, rows: 24, lines: 100 };
    kai.send(0, attach).await;
    loop {
        match kai.next().await {
            (0, ServerMsg::Error { id: Some(3), .. }) => break,
            (_, msg @ (ServerMsg::History { .. } | ServerMsg::Attached { .. })) => panic!("{msg:?} reached kai"),
            _ => {}
        }
    }
    // A viewer of it gets it, as they get its screen.
    let its = daemon.session_id(secret.split('/').next().unwrap()).unwrap();
    let mut vera = Client::connect(&daemon, "vera", Grant::sessions([(its, Role::Viewer)])).await;
    let shown = vera.attach_with_history(&secret, 80, 100).await;
    assert!(shown.view.scrollback().iter().any(|r| r.starts_with("line-")));
    owner.end(&secret).await;
    owner.end(&open).await;
}
