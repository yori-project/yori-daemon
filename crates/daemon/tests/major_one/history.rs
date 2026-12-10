//! History from before a pane attached, in major 1: the newest lines of
//! the terminal's scrollback after `Attached` and before anything else,
//! the lines asked for held at the most and none for 0; a long one in
//! pieces within the channel's credit and its bound; and only where the
//! connection may watch the terminal, whatever its role there.

use super::*;
use yori_proto::{CHANNEL_CREDIT, HISTORY_PIECE, MAX_HISTORY_BYTES, MAX_HISTORY_LINES};
use yori_vt::Screen;

/// A shell that prints `n` numbered lines, then `printed`, and waits.
fn prints(n: usize) -> String {
    format!("i=1; while [ $i -le {n} ]; do echo line-$i; i=$((i+1)); done; echo printed; exec cat")
}

/// What one attach showed: the redraw, the history's pieces in order, and
/// the screen they make as a pane makes it (fresh, the history, its end,
/// then the redraw).
struct Shown {
    pieces: Vec<Bytes>,
    view: Screen,
}

/// A connection in major 1 that grants back the credit of what it reads
/// while `granting`.
struct Pane {
    one: One,
    granting: bool,
}

impl Pane {
    async fn new(daemon: &Arc<Daemon>, grant: Grant) -> Pane {
        Pane { one: One::let_in(daemon, LetIn::Granted(grant), 8 << 20).await, granting: true }
    }

    /// The next message but events, its credit granted back while
    /// granting.
    async fn next(&mut self) -> (u16, ServerMsg) {
        loop {
            let (channel, msg) = self.one.told().await;
            if self.granting && msg.credited() > 0 {
                let credit = ClientMsg::Credit { bytes: u32::try_from(msg.credited()).unwrap() };
                self.one.send(channel, &credit).await;
            }
            if !matches!(msg, ServerMsg::Event { .. }) {
                return (channel, msg);
            }
        }
    }

    async fn next_within(&mut self, within: Duration) -> Option<(u16, ServerMsg)> {
        timeout(within, self.next()).await.ok()
    }

    /// `command` as terminal `name` of a new session, `cols` wide: its
    /// address.
    async fn create(&mut self, name: &str, command: &str, cols: u16) -> String {
        let command = Some(vec!["/bin/sh".into(), "-c".into(), command.into()]);
        let (name, cwd) = (Some(name.to_string()), Some("/".to_string()));
        let create = |id| ClientMsg::Create { id, name, command, cwd, cols, rows: 24, keep: None, conversation: None };
        match self.one.ask(create).await {
            ServerMsg::Created { terminal, .. } => terminal,
            other => panic!("not started: {other:?}"),
        }
    }

    /// Attach `terminal` plainly, and read until its screen shows `text`.
    async fn watch_until(&mut self, terminal: &str, cols: u16, text: &str) {
        self.one.send(0, &ClientMsg::Attach { id: 0, terminal: terminal.into(), cols, rows: 24 }).await;
        let mut view: Option<Screen> = None;
        while !view.as_ref().is_some_and(|v| v.text().contains(text)) {
            match self.next().await {
                (_, ServerMsg::Attached { cols, rows, screen, .. }) => view = Some(fed(cols, rows, &screen)),
                (_, ServerMsg::Output(b)) => view.as_mut().expect("output before Attached").feed(&b),
                // Fallen behind a program writing faster than it reads, it
                // is sent the screen from scratch.
                (_, ServerMsg::Screen(b)) => view = Some(fed(cols, 24, &b)),
                (_, ServerMsg::Error { message, .. }) => panic!("couldn't attach: {message}"),
                _ => {}
            }
        }
    }

    /// Attach `terminal` asking for `lines` of history: its channel, and
    /// `Attached`'s size and redraw.
    async fn attach_with_history(&mut self, terminal: &str, cols: u16, lines: u32) -> (u16, u16, u16, Bytes) {
        let attach = ClientMsg::AttachWithHistory { id: 0, terminal: terminal.into(), cols, rows: 24, lines };
        self.one.send(0, &attach).await;
        loop {
            match self.next().await {
                (c, ServerMsg::Attached { cols, rows, screen, .. }) => return (c, cols, rows, screen),
                (_, ServerMsg::Error { message, .. }) => panic!("couldn't attach: {message}"),
                _ => {}
            }
        }
    }

    /// Attached with `lines` of history: what came, up to its last piece.
    async fn shown(&mut self, terminal: &str, cols: u16, lines: u32) -> Shown {
        let (channel, cols, rows, screen) = self.attach_with_history(terminal, cols, lines).await;
        let pieces = self.pieces(channel).await;
        Shown { view: shown_by(cols, rows, &pieces, &screen), pieces }
    }

    /// The history's pieces on `channel`, up to the last: nothing else may
    /// come on it in between.
    async fn pieces(&mut self, channel: u16) -> Vec<Bytes> {
        let mut pieces = Vec::new();
        loop {
            match self.next().await {
                (c, ServerMsg::History { bytes, last }) if c == channel => {
                    pieces.push(bytes);
                    if last {
                        return pieces;
                    }
                }
                (c, other) if c == channel => panic!("{other:?} came before the history ended"),
                _ => {}
            }
        }
    }
}

/// A screen `cols` by `rows` fed `bytes`.
fn fed(cols: u16, rows: u16, bytes: &[u8]) -> Screen {
    let mut screen = Screen::new(cols, rows).unwrap();
    screen.feed(bytes);
    screen
}

/// The screen a pane makes of `pieces` and the redraw `screen`.
fn shown_by(cols: u16, rows: u16, pieces: &[Bytes], screen: &[u8]) -> Screen {
    let mut view = Screen::new(cols, rows).unwrap();
    for piece in pieces {
        view.feed(piece);
    }
    view.end_history();
    view.feed(screen);
    view
}

#[tokio::test]
async fn history_comes_first_in_major_1_held_at_the_most_and_none_for_none() {
    let daemon = Daemon::new();
    let mut owner = Pane::new(&daemon, Grant::Machine).await;
    let pair = owner.create("pair", &prints(300), 80).await;
    owner.watch_until(&pair, 80, "printed").await;

    // More than the most is held at the most, never refused: every row.
    let mut desk = Pane::new(&daemon, Grant::Machine).await;
    let all = desk.shown(&pair, 80, u32::MAX).await;
    let numbered = |r: &String| r.strip_prefix("line-").and_then(|n| n.parse::<usize>().ok());
    let lines: Vec<usize> = all.view.scrollback().iter().filter_map(numbered).collect();
    assert_eq!(lines.first(), Some(&1), "{lines:?}");
    assert_eq!(lines, (1..=lines.len()).collect::<Vec<_>>(), "every row printed, in order, none twice");
    assert!(all.view.text().contains("printed"), "the screen as it is, after the history");

    // 10 asked for: the newest 100.
    let mut few = Pane::new(&daemon, Grant::Machine).await;
    assert_eq!(few.shown(&pair, 80, 10).await.view.scrollback().len(), 100);

    // None: an empty last piece, then the screen.
    let mut none = Pane::new(&daemon, Grant::Machine).await;
    let shown = none.shown(&pair, 80, 0).await;
    assert_eq!(shown.pieces, [Bytes::new()]);
    assert!(shown.view.scrollback().is_empty() && shown.view.text().contains("printed"));
}

/// More than the bound (12,000 lines of 501 characters, about 6 MB) is
/// cut to it, the oldest rows left out, in pieces of at most
/// `HISTORY_PIECE`; a client that grants nothing back is sent no more than
/// its channel's credit until it does.
#[tokio::test]
async fn a_long_history_goes_in_pieces_within_the_credit_and_its_bound_in_major_1() {
    let daemon = Daemon::new();
    let mut owner = Pane::new(&daemon, Grant::Machine).await;
    let awk = r#"awk 'BEGIN { for (i = 0; i < 12000; i++) { printf "%05d ", i; for (j = 0; j < 99; j++) printf "abcde"; print "" } }'; echo printed; exec cat"#;
    let long = owner.create("long", awk, 600).await;
    owner.watch_until(&long, 600, "printed").await;

    let mut slow = Pane::new(&daemon, Grant::Machine).await;
    slow.granting = false;
    let (channel, cols, rows, screen) = slow.attach_with_history(&long, 600, MAX_HISTORY_LINES).await;
    let mut first = Vec::new();
    while let Some((_, msg)) = slow.next_within(Duration::from_millis(500)).await {
        first.push(msg);
    }
    let sent: usize = first.iter().map(ServerMsg::credited).sum();
    assert!(sent <= CHANNEL_CREDIT as usize, "{sent} bytes of credit taken without a grant");
    let mut pieces: Vec<Bytes> = first
        .into_iter()
        .map(|msg| match msg {
            ServerMsg::History { bytes, last: false } => bytes,
            other => panic!("{other:?} came before the history ended"),
        })
        .collect();
    // Credit back for those, and from now on: the rest comes.
    slow.granting = true;
    slow.one.send(channel, &ClientMsg::Credit { bytes: u32::try_from(sent).unwrap() }).await;
    pieces.extend(slow.pieces(channel).await);

    assert!(pieces.iter().all(|p| p.len() <= HISTORY_PIECE));
    let total: usize = pieces.iter().map(Bytes::len).sum();
    assert!(total <= MAX_HISTORY_BYTES && total > MAX_HISTORY_BYTES / 2, "{total} bytes");
    let scrollback = shown_by(cols, rows, &pieces, &screen).scrollback();
    let number = |r: &String| r.split(' ').next().and_then(|n| n.parse::<usize>().ok());
    assert!(scrollback.last().and_then(number).is_some_and(|n| n > 11_950), "the newest are kept");
    assert!(!scrollback.iter().any(|r| r.starts_with("00000 ")), "the oldest are left out");
}

/// The roles in a terminal's session, and whether each is sent its
/// history (as it is its screen).
#[tokio::test]
async fn history_goes_in_major_1_only_where_the_terminal_may_be_watched() {
    let daemon = Daemon::new();
    let mut owner = Pane::new(&daemon, Grant::Machine).await;
    let secret = owner.create("secret", &prints(100), 80).await;
    owner.watch_until(&secret, 80, "printed").await;
    let open = owner.create("open", "exec cat", 80).await;
    let id_of = |address: &str| daemon.session_id(address.split('/').next().unwrap()).unwrap();
    let (its, other) = (id_of(&secret), id_of(&open));

    for (grant, sent) in [
        (Grant::Machine, true),
        (Grant::sessions([(its, Role::Owner)]), true),
        (Grant::sessions([(its, Role::Editor)]), true),
        (Grant::sessions([(its, Role::Viewer)]), true),
        (Grant::sessions([(other, Role::Owner)]), false),
    ] {
        let mut pane = Pane::new(&daemon, grant).await;
        if sent {
            let shown = pane.shown(&secret, 80, 100).await;
            assert!(shown.view.scrollback().iter().any(|r| r.starts_with("line-")));
            continue;
        }
        // Refused, with nothing opened.
        let attach = ClientMsg::AttachWithHistory { id: 3, terminal: secret.clone(), cols: 80, rows: 24, lines: 100 };
        pane.one.send(0, &attach).await;
        loop {
            match pane.next().await {
                (0, ServerMsg::Error { id: Some(3), .. }) => break,
                (_, msg @ (ServerMsg::History { .. } | ServerMsg::Attached { .. })) => panic!("{msg:?} came"),
                _ => {}
            }
        }
    }
}
