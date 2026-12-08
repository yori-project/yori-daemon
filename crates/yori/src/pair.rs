//! `yori pair`: pairing this machine with
//! another by matching a six-digit code.
//!
//! - `yori pair`: open a pairing window here (5 minutes, or one pairing)
//!   and wait for a machine to dial in; each one is shown with its code, to
//!   confirm. With `--anywhere`, for a machine outside this one's
//!   networks: it shows the `y1:` address to pair with, which goes
//!   through this machine's relay.
//! - `yori pair <address> [--key K] [--both] [--name N]`: pair with the
//!   machine at that address, which must have a window open; a `y1:`
//!   address goes through its relay, and only a daemon that knows relays
//!   is asked to dial one.
//! - `yori pair --nearby`: list the machines announcing on the LAN, and pair
//!   with the one picked (by number or name).
//!
//! Each says what will happen before it asks; only `y` is a yes, and
//! anything else (or nothing, in 2 minutes) is a no. The daemon does the
//! pairing itself (it dials, runs the exchange, records what both people
//! agreed to): this only shows it and passes on the person's answers.

use crate::Conn;
use crate::machines::Target;
use anyhow::{Result, bail};
use tokio::io::AsyncBufReadExt as _;
use tokio::sync::mpsc;
use yori_net::PublicKey;
use yori_proto::relay::RelayAsk;
use yori_proto::{ClientMsg, NearbyMachine, PairCode, PairEnd, ServerMsg};

/// What `yori pair` was asked to do.
pub struct Pair {
    pub address: Option<String>,
    pub key: Option<String>,
    pub both: bool,
    pub name: Option<String>,
    pub nearby: bool,
    /// The window is for a machine outside this one's networks.
    pub anywhere: bool,
}

impl Pair {
    /// Whether it goes by relays: a window for a machine anywhere, or a
    /// dial of a `y1:` address. Nothing about relays is asked of a daemon
    /// from before them.
    fn goes_by_relays(&self) -> bool {
        let dials_a_y1_address =
            self.address.as_deref().is_some_and(|at| yori_net::relay::KeyAddress::read(at).is_some());
        self.anywhere || dials_a_y1_address
    }
}

/// Lines typed on stdin, each with when it was read, in a task of their
/// own so that waiting for one can be given up when the other side answers
/// first. Shared with `yori connect`'s questions.
pub(crate) fn typed() -> Typed {
    let (tx, rx) = mpsc::channel(4);
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx.send((std::time::Instant::now(), line)).await.is_err() {
                return;
            }
        }
    });
    Typed { rx, asked: std::time::Instant::now() }
}

/// What the person types, answering only what was asked: a line typed
/// before the question was shown (typed ahead, or pasted) never counts.
pub(crate) struct Typed {
    rx: mpsc::Receiver<(std::time::Instant, String)>,
    /// When the question now being answered was shown.
    asked: std::time::Instant,
}

impl Typed {
    /// Ask `question`: what was typed before it is thrown away, whatever
    /// the terminal still holds of it too.
    pub(crate) fn ask(&mut self, question: &str) {
        self.ask_with(|| print_flush(question));
    }

    /// Ask by calling `show`, which puts the question on the screen. What
    /// was typed is thrown away first, and only then is the question shown:
    /// a person who answers the moment they see it is never thrown away
    /// with what was typed ahead (S-031's flake: a `y` lost, then asked
    /// again once the other side said yes).
    fn ask_with(&mut self, show: impl FnOnce()) {
        discard_typed_ahead();
        self.asked = std::time::Instant::now();
        while self.rx.try_recv().is_ok() {}
        show();
    }

    /// The next line typed after the question; `None` once stdin ends.
    pub(crate) async fn answer(&mut self) -> Option<String> {
        loop {
            let (at, line) = self.rx.recv().await?;
            if at >= self.asked {
                return Some(line);
            }
        }
    }
}

/// Throw away what the person's terminal holds that was typed but not read
/// yet (`tcflush`): never an answer to a question not yet asked.
fn discard_typed_ahead() {
    use std::io::IsTerminal as _;
    if std::io::stdin().is_terminal() {
        // SAFETY: tcflush on this process's own stdin; nothing is borrowed.
        unsafe {
            libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH);
        }
    }
}

/// Pairing asks a person: with no terminal on stdin (a script, a pipe),
/// nobody can compare the codes, so nothing is ever confirmed.
pub(crate) fn at_a_terminal() -> bool {
    use std::io::IsTerminal as _;
    std::io::stdin().is_terminal()
}

/// Only `y` is a yes (unknown input never falls back).
pub(crate) fn yes(line: &str) -> bool {
    line.trim() == "y"
}

/// Pair this machine, or with `on` another this home dials (reached with
/// `dials`), as `ask` says.
pub async fn run(on: Option<&str>, dials: &yori_client::Dials, ask: Pair) -> Result<()> {
    let target = Target::of(on).await?;
    let mut conn = target.connect(dials).await?;
    let mut lines = typed();
    let let_in_here = if ask.nearby {
        let picked = nearby::pick(&mut conn, &mut lines).await?;
        let address = picked.addresses.first().cloned().unwrap_or_default();
        dial(conn, &mut lines, address, None, ask.both, ask.name, Some(picked)).await?
    } else {
        if ask.goes_by_relays() {
            crate::machines::relay::knows_relays(&conn)?;
        }
        let Some(address) = ask.address else { return accept(conn, &mut lines, ask.anywhere, &target).await };
        let key = ask.key.as_deref().map(PublicKey::parse).transpose()?.map(|k| *k.as_bytes());
        dial(conn, &mut lines, address, key, ask.both, ask.name, None).await?
    };
    if let Some(device) = let_in_here {
        remember_let_in(&target, device).await;
    }
    Ok(())
}

/// The machine with the device key `device` is an owner of `target` now,
/// so in every session there: remembered in this home's chat folder, so
/// this home's client lets it into each session's chat it waits in, as
/// the app's pairing does. Said when it
/// can't be.
async fn remember_let_in(target: &Target, device: [u8; 32]) {
    if let Err(why) = crate::chat_folder::remember_paired(target, device).await {
        println!(
            "(this home couldn't remember it for chat, so it waits in each session's chat until an owner's device \
             adds it: {why})"
        );
    }
}

fn print_flush(text: &str) {
    use std::io::Write as _;
    print!("{text}");
    let _ = std::io::stdout().flush();
}

/// What pairing with `c` lets in, and the question: on the dialing side,
/// `dialing` is true.
fn ask_about(c: &PairCode, dialing: bool, me: &str) -> String {
    use yori_net::name::peer_text;
    let name = peer_text(&c.peer.name);
    let who = format!("{name} ({})", c.peer.fingerprint.short());
    let user = if c.peer.user.is_empty() { "its user".to_string() } else { peer_text(&c.peer.user) };
    let mut said = if dialing {
        format!("{who} will let this machine in as its owner: it can run anything there as {user}.")
    } else {
        // A machine that came through this one's relay has no address.
        let at = match c.peer.address.as_str() {
            "" => "through this machine's relay".to_string(),
            address => format!("at {}", peer_text(address)),
        };
        format!(
            "{who} {at} wants to pair: it will be let in as an owner of this machine, and can run anything here as \
             {me}."
        )
    };
    if c.both {
        said.push_str(&if dialing {
            format!(" This machine will let it in as its owner too: it can run anything here as {me}.")
        } else {
            format!(" This machine will be an owner of {name} too: it can run anything there as {user}.")
        });
    }
    format!("{said}\nDoes the other screen show {}? [y/N] ", c.code.shown())
}

/// One attempt, from its code to its end: the person asked, their answer
/// passed on, the other side's answer said: how it ended.
async fn attempt(
    conn: &mut Conn,
    channel: u16,
    lines: &mut Typed,
    code: PairCode,
    dialing: bool,
) -> Result<Option<PairEnd>> {
    let me = crate::user_name();
    let attempt = code.attempt;
    lines.ask(&ask_about(&code, dialing, &me));
    let mut answered = false;
    if !at_a_terminal() {
        // Nobody here to compare the codes: never a yes.
        println!("no: stdin isn't a terminal, so nobody here can compare the codes");
        conn.send(channel, ClientMsg::PairConfirm { attempt, yes: false }).await?;
        answered = true;
    }
    loop {
        tokio::select! {
            line = lines.answer(), if !answered => {
                answered = true;
                let yes = line.as_deref().is_some_and(yes);
                if !yes {
                    println!("no: nothing will be paired");
                }
                conn.send(channel, ClientMsg::PairConfirm { attempt, yes }).await?;
                if yes {
                    println!("waiting for the other side…");
                }
            }
            got = conn.recv() => match got? {
                (ch, ServerMsg::PairConfirmed) if ch == channel => {
                    println!("\nthe other side said its screen shows the same code");
                    if answered {
                        continue;
                    }
                    print_flush(&format!("Does the other screen show {}? [y/N] ", code.code.shown()));
                }
                (ch, ServerMsg::PairEnded(end)) if ch == channel => return Ok(Some(end)),
                (ch, ServerMsg::PairClosed { why }) if ch == channel => bail!(yori_net::name::peer_text(&why)),
                (ch, ServerMsg::PairNotice { why }) if ch == channel => {
                    println!("\n{}", yori_net::name::peer_text(&why));
                }
                _ => {}
            },
        }
    }
}

/// What asks the daemon for a pairing window, as request `id`: for a
/// machine anywhere, or one on this machine's networks.
fn open_a_window(id: u64, anywhere: bool) -> ClientMsg {
    match anywhere {
        true => ClientMsg::Relay(RelayAsk::PairOpen { id }),
        false => ClientMsg::PairOpen { id },
    }
}

/// What the other machine's owner runs to pair with this one: with its
/// `y1:` address, when the window is for a machine anywhere.
fn how_to_pair(anywhere: Option<&str>) -> String {
    match anywhere {
        Some(address) => format!("On the other machine, wherever it is, run `yori pair {address}`."),
        None => "On the other machine, run `yori pair <this machine's address>`, or `yori pair --nearby` on the same \
                 network."
            .to_string(),
    }
}

/// `yori pair` with no address: a window on `target`, until it closes. A
/// machine it pairs with is remembered as let in before it is said.
async fn accept(mut conn: Conn, lines: &mut Typed, anywhere: bool, target: &Target) -> Result<()> {
    let (channel, info) = match conn.ask(|id| open_a_window(id, anywhere)).await? {
        (ch, ServerMsg::Pairing { pairing, .. }) => (ch, pairing),
        (_, other) => bail!("unexpected reply {other:?}"),
    };
    let minutes = info.window_secs.unwrap_or(300) / 60;
    println!(
        "{} ({}) is waiting to be paired with, for {minutes} minutes or one pairing.",
        info.name, info.fingerprint
    );
    println!("{}", how_to_pair(info.anywhere.as_deref()));
    let mut paired = false;
    loop {
        match conn.recv().await? {
            (ch, ServerMsg::PairCode(code)) if ch == channel => {
                let peer = code.peer.key;
                match attempt(&mut conn, channel, lines, code, false).await? {
                    Some(PairEnd::Paired { name, fingerprint, .. }) => {
                        remember_let_in(target, peer).await;
                        println!("paired with {name} ({fingerprint}): it is an owner of this machine now");
                        paired = true;
                    }
                    Some(PairEnd::Refused(why)) => println!("{}", yori_net::name::peer_text(&why)),
                    None => {}
                }
            }
            (ch, ServerMsg::PairEnded(PairEnd::Refused(why))) if ch == channel => {
                println!("{}", yori_net::name::peer_text(&why))
            }
            (ch, ServerMsg::PairNotice { why }) if ch == channel => println!("{}", yori_net::name::peer_text(&why)),
            (ch, ServerMsg::PairClosed { why }) if ch == channel => {
                if paired {
                    return Ok(());
                }
                bail!(yori_net::name::peer_text(&why));
            }
            _ => {}
        }
    }
}

/// `yori pair <address>`: this machine's daemon dials it and pairs. The
/// device key of the machine it paired with when that is let in here too
/// (both ways).
async fn dial(
    mut conn: Conn,
    lines: &mut Typed,
    address: String,
    key: Option<[u8; 32]>,
    both: bool,
    name: Option<String>,
    announced: Option<NearbyMachine>,
) -> Result<Option<[u8; 32]>> {
    let also = if both { ", and this machine will let it in as an owner of this one" } else { "" };
    println!(
        "pairing with {address}: if both screens show the same code and both of you say yes, it will let this \
         machine in as its owner{also}."
    );
    // A machine picked nearby must answer with the fingerprint it announced:
    // its daemon refuses any other at the TLS step.
    let fingerprint = announced.as_ref().map(|m| m.fingerprint);
    let asked = (address.clone(), both, name);
    let channel = match conn
        .ask(|id| ClientMsg::PairDial { id, address: asked.0, key, fingerprint, both: asked.1, name: asked.2 })
        .await?
    {
        (ch, ServerMsg::Pairing { .. }) => ch,
        (_, other) => bail!("unexpected reply {other:?}"),
    };
    let mut let_in_here = None;
    loop {
        match conn.recv().await? {
            (ch, ServerMsg::PairCode(code)) if ch == channel => {
                let_in_here = code.both.then_some(code.peer.key);
                // A machine picked nearby is the one that announced itself, or no.
                if let Some(m) = &announced
                    && m.fingerprint != code.peer.fingerprint
                {
                    conn.send(channel, ClientMsg::PairConfirm { attempt: code.attempt, yes: false }).await?;
                    bail!(
                        "the machine at {address} answered as {}, not {} ({}), which announced itself there: nothing \
                         was paired",
                        code.peer.fingerprint.short(),
                        m.name,
                        m.fingerprint.short()
                    );
                }
                match attempt(&mut conn, channel, lines, code, true).await? {
                    Some(PairEnd::Paired { name, fingerprint, .. }) => {
                        println!(
                            "paired with {name} ({fingerprint}): this machine is an owner of it now (`yori ls --on {name}`)"
                        );
                        return Ok(let_in_here);
                    }
                    Some(PairEnd::Refused(why)) => bail!(yori_net::name::peer_text(&why)),
                    None => {}
                }
            }
            (ch, ServerMsg::PairEnded(PairEnd::Refused(why))) if ch == channel => {
                bail!(yori_net::name::peer_text(&why))
            }
            (ch, ServerMsg::PairEnded(PairEnd::Paired { name, .. })) if ch == channel => {
                println!("paired with {name}");
                return Ok(let_in_here);
            }
            (ch, ServerMsg::PairClosed { why }) if ch == channel => bail!(yori_net::name::peer_text(&why)),
            _ => {}
        }
    }
}

mod nearby;
#[cfg(test)]
mod tests;
