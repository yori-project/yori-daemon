//! Attached to a terminal in this one. Keys after Ctrl-] are yori's;
//! everything else goes to the terminal (when you drive it). The window
//! title shows yori's status with the program's own title in it: who is
//! here and who drives.
//!
//! It reaches the daemon through the client crate (`yori-client`), as the
//! app does (D27): the connection and its versions, attaching
//! and attaching again, credit, who drives, who is here, who is you, the
//! order of asks, what of control is news, and every request are the
//! crate's, the same for both, so the two can't disagree. What is here is
//! the window: raw mode, the `^]` keys, the person's look, the crop, and
//! the status line and its notes, in the command line's words.
//!
//! The client keeps its own copy of the terminal's screen (`crates/vt`).
//! While the person's window fits the terminal, the program's bytes pass
//! straight through; while it is smaller (someone else drives at a bigger
//! size), the window shows the part of the copy that fits, following the
//! cursor (`crop`). Before it applies a redraw it prepares its own
//! window: the person's look back, its alternate screen cleared. And
//! it undoes only what the terminal's program changed of the person's palette,
//! default colours, cursor shape and alternate scroll when it detaches
//! (`look`).
//!
//! The terminal's credit is granted back as what it was sent is written to
//! the person's terminal: a window that can't keep up is sent the latest
//! screen when it does, never a backlog.
//!
//! When the daemon restarts (`yori restart`, `just install`), the client
//! crate reconnects by itself to the new daemon, never starting one (this
//! binary may be older than the one restarting), and the window shows the
//! terminal's current screen again; one that hasn't come back within 30 s
//! is given up on. A terminal on another machine (`--on`) is
//! dialed again whenever its connection ends: at once, then with a growing
//! wait (250 ms doubling to 30 s), until it answers, refuses this machine's
//! key (then it stops, saying why), or the person detaches (`^] d`). Keys
//! typed meanwhile are never sent on the next connection: the title
//! says so.
//!
//! An attached window **sees** its terminal's agent
//! while the person's terminal has the focus: it turns focus reports on
//! (mode 1004) and counts itself focused until one says otherwise (a
//! terminal that never sends one is focused while attached); each turn of
//! the agent that has ended while it is is told to the daemon once
//! (`Attachment::seen`). Focus reports are the window's own: they reach
//! the program only when it asked for them (its own mode 1004) and its
//! person drives.

mod clipboard;
mod crop;
mod input;
mod keys;
mod look;
mod scan;
mod shown;
mod status;
mod window;

use crate::machines::Target;
use crate::saying::ToWindow;
use anyhow::Result;
use input::Input;
use look::Look;
use status::Status;
use std::io::{Read as _, Write};
use std::time::Duration;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::mpsc;
use window::Window;
use yori_client::{Attachment, Client, SessionList, Size, TerminalId};

/// How long to wait for a restarting daemon to come back.
const RECONNECT_WAIT: Duration = Duration::from_secs(30);

/// How long attaching waits for the person's terminal to answer what its
/// look is. Answers that come later still count (a terminal answers in
/// order, before it shows anything of the terminal).
const QUERY_WAIT: Duration = Duration::from_millis(100);

/// If the person's terminal has answered nothing by this long after it was
/// asked, it isn't going to: anything shaped like an answer is their keys
/// again.
const QUERY_GIVE_UP: Duration = Duration::from_secs(2);

/// Once it has answered something, answers are looked for until the last
/// one (the device attributes) is in, however slow the link, but never
/// for longer than this after asking.
const QUERY_CAP: Duration = Duration::from_secs(30);

/// Leaving while a terminal that has answered is still answering: how
/// long to take in what is on its way before raw mode goes off (anything
/// later would be echoed).
const QUERY_EXIT_WAIT: Duration = Duration::from_secs(1);

/// While cropped, at most this many events that are ready are taken in
/// before the window is drawn once for all of them.
const MAX_BATCH: usize = 256;

/// Turns the person's terminal's focus reports on (mode 1004): whether the
/// window has the focus decides what its person has seen.
const FOCUS_REPORTS_ON: &[u8] = b"\x1b[?1004h";

/// What turns them off, as a program writes it.
const FOCUS_REPORTS_OFF: &[u8] = b"\x1b[?1004l";

/// How this home's clients reach their daemon: as this person, with this
/// build's `yori` should one need starting, and never starting one again
/// after a connection ended.
pub(crate) fn options(dials: &yori_client::Dials) -> Result<yori_client::Options> {
    let mut options = yori_client::Options::new(crate::home::dir()?);
    options.dials = dials.clone();
    options.name = Some(crate::user_name());
    options.yori = std::env::current_exe().ok();
    options.start_again = false;
    Ok(options)
}

/// A client of `target`'s daemon: this machine's, or another this home
/// dials, by its fingerprint, with `dials`.
pub(crate) async fn client_of(target: &Target, dials: &yori_client::Dials) -> Result<Client> {
    Ok(match target {
        Target::Here => Client::connect_with(options(dials)?).await?,
        Target::On(m) => Client::connect_to_with(options(dials)?, &m.fingerprint.hex()).await?,
    })
}

/// Attach to the terminal at `address` on `target` in this terminal, shown
/// in the title as `shown` (what the person called it), until they detach
/// or it ends. What `dials` say meanwhile, through `saying`, goes on the
/// title as a note, never into the raw terminal.
pub async fn run(
    target: Target,
    address: String,
    shown: String,
    dials: &yori_client::Dials,
    saying: &crate::saying::Saying,
) -> Result<()> {
    let (client, attachment, status, window) = attached(&target, &address, shown, dials).await?;

    // Raw mode and the alternate screen, and the person's terminal asked
    // what its look is, before anything of the terminal reaches it; what
    // the dials say from then on is the window's (dropped after `term`).
    let mut said = saying.to_window();
    let term = RawTerminal::enter()?;
    let keys = typed();

    let state = client.state();
    // The listing, for the agent state its title shows.
    let mut listing = client.sessions().await?;
    let mut c = Window {
        client,
        attachment,
        state,
        status,
        shown: shown::Shown::new(window)?,
        size: window,
        redrawn: false,
        fed: 0,
        gives_up: None,
        quiet: false,
        detaching: false,
        term,
        out: std::io::stdout(),
        prefixed: false,
        seeing: keys::Seeing::new(),
    };

    let mut input = Input::asked(keys);
    let early = input.first_answers(&mut c.term.look.own).await;
    c.show_status()?;
    let farewell = until_goodbye(&mut c, &mut input, early, &mut said, &mut listing).await?;
    leave(c, input, said, farewell, dials).await;
    std::process::exit(0);
}

/// Attached to the terminal at `address` on `target`, before anything of
/// the window changes: the client, the attachment, the status line of a
/// terminal the person called `shown`, and the window's size.
async fn attached(
    target: &Target,
    address: &str,
    shown: String,
    dials: &yori_client::Dials,
) -> Result<(Client, Attachment, Status, (u16, u16))> {
    let client = client_of(target, dials).await?;
    let window = crate::term_size();
    // Refused here (no such terminal, or one of several), in the daemon's
    // words, before anything of the window changes.
    let attachment = client.attach(&TerminalId::new(address), Size::new(window.0, window.1)).await?;
    // A window attached is looked at while it is: said again
    // by the client crate on every attach, a reconnect's too.
    let _ = attachment.look(true);
    let machine = target.name().map(str::to_string);
    let shown = match &machine {
        Some(machine) => format!("{shown} on {machine}"),
        None => shown,
    };
    Ok((client, attachment, Status::new(shown, machine), window))
}

/// The window attached: what its attachment, the person, their window,
/// its machine, the dials and the listing say, until it says goodbye
/// (`early`: keys typed while the look was asked). The goodbye.
async fn until_goodbye(
    c: &mut Window,
    input: &mut Input,
    early: Vec<u8>,
    said: &mut ToWindow,
    listing: &mut SessionList,
) -> Result<String> {
    let mut winch = signal(SignalKind::window_change())?;
    let mut farewell = None;
    if !early.is_empty() {
        farewell = c.keys(early).await;
    }
    loop {
        if let Some(f) = farewell.take() {
            return Ok(f);
        }
        tokio::select! {
            event = c.attachment.next() => farewell = c.events(event)?,
            Some(bytes) = input.keys.recv() => {
                let bytes = input.filter(bytes, &mut c.term.look.own);
                if !bytes.is_empty() {
                    farewell = c.keys(bytes).await;
                }
            }
            _ = &mut input.give_up, if input.replies.is_some() => {
                let held = input.waited();
                if !held.is_empty() {
                    farewell = c.keys(held).await;
                }
            }
            _ = winch.recv() => c.window_changed()?,
            Some(state) = c.state.next() => c.hear(state)?,
            Ok(()) = said.lines.changed() => c.noted(said.lines.borrow_and_update().clone())?,
            Some(sessions) = listing.next() => c.listed(&sessions)?,
            _ = sleep_until(c.gives_up), if c.gives_up.is_some() => {
                let log = crate::home::dir()?.join(crate::home::LOG);
                farewell = Some(format!("[lost the daemon: no daemon is listening; see {}]", log.display()));
            }
        }
    }
}

/// Detach `c` as the daemon counts it, put the person's terminal back as
/// they had it, and say `farewell`.
async fn leave(c: Window, mut input: Input, said: ToWindow, farewell: String, dials: &yori_client::Dials) {
    let Window { client, attachment, detaching, mut term, .. } = c;
    // Detached as the daemon counts it: its `Closed` read, or 2 s gone.
    if detaching {
        attachment.close().await;
    } else {
        drop(attachment);
    }
    // Another machine told at once that this one has gone.
    client.close().await;
    input.finish(&mut term.look.own).await;
    // The person's look back, off the alternate screen, their title back;
    // what the dials say goes to stderr again.
    drop(term);
    drop(said);
    println!("{farewell}");
    // The stdin thread is still blocked in read; it ends with the process.
    crate::machines::close_all(dials).await;
}

/// The keys typed in this terminal, read on a thread of their own.
fn typed() -> mpsc::Receiver<Vec<u8>> {
    let (keys_tx, keys) = mpsc::channel::<Vec<u8>>(64);
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let mut stdin = std::io::stdin().lock();
        while let Ok(n @ 1..) = stdin.read(&mut buf) {
            if keys_tx.blocking_send(buf[..n].to_vec()).is_err() {
                break;
            }
        }
    });
    keys
}

/// Wait until `at`, if there is one (never otherwise).
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Raw mode on the alternate screen, with the window title saved, and the
/// person's terminal asked for its look (`look::queries`). All restored on
/// drop, and the look put back to how the person had it.
struct RawTerminal {
    look: Look,
}

impl RawTerminal {
    fn enter() -> Result<Self> {
        crossterm::terminal::enable_raw_mode()?;
        let mut out = std::io::stdout();
        out.write_all(b"\x1b[22;0t\x1b[?1049h")?;
        // Whether the window has the focus.
        out.write_all(FOCUS_REPORTS_ON)?;
        out.write_all(&look::queries())?;
        out.flush()?;
        Ok(RawTerminal { look: Look::default() })
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[0m");
        let _ = out.write_all(&self.look.undo());
        let _ = out.write_all(b"\x1b[?1004l\x1b[?1049l\x1b[23;0t");
        let _ = out.flush();
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

#[cfg(test)]
mod tests;
