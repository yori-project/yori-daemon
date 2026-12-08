//! What an attachment hears, in order, and how an ask to drive ended.

use super::{ControlMove, Member, Person};
use bytes::Bytes;
use yori_proto::AgentStatus;

/// What an [`crate::Attachment`] hears, in order. When one
/// change brings a new driver and a new size, `Driver` comes first. Who
/// drives, who watches and the size are told only when they change; if
/// they change several times while the app hasn't read them, it hears
/// the latest.
///
/// Bytes are the terminal's own, passed through unparsed: the pane
/// feeds them to its own screen. A `Redraw` replaces what the screen
/// showed, so the pane prepares its screen first; `Output` follows on from
/// whatever came before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Bytes that recreate the terminal's screen. Sent on attaching, after
    /// falling behind, and after reconnecting.
    Redraw(Bytes),
    /// A piece of the terminal's history from before this attachment
    /// ([`crate::Client::attach_with_history`]): its
    /// newest lines of scrollback, as text with colours. Only between the
    /// first `Size` and the first `Redraw`, in order, possibly empty. Feed
    /// each to a screen made fresh at that size, then call
    /// `yori_vt::Screen::end_history` and apply the `Redraw` that follows
    /// to that same screen (not a fresh one), so its scrollback holds the
    /// history. Fed like output: it counts as fed bytes.
    History(Bytes),
    /// The program's output, in order.
    Output(Bytes),
    /// The terminal's real size (its driver's), before any output at it.
    Size {
        /// Columns, across.
        cols: u16,
        /// Rows, down.
        rows: u16,
    },
    /// Who drives now (`None`: nobody). Driving is between people (D26):
    /// while this client's person drives (another window of this machine's
    /// owners, or of the same member, perhaps leading), it is this
    /// connection, `is_you`; otherwise the connection the terminal's size
    /// follows.
    Driver(Option<Member>),
    /// Whether this connection is the terminal's **lead** (D26): its
    /// person drives, and it is the window the terminal's size follows
    /// (the one that last typed, or was resized while looked at). A pane
    /// whose person drives from another window fits the terminal's size as
    /// a watcher does, until it leads. Told when it changes, after
    /// `Driver` and before `Size`.
    Lead(bool),
    /// Who watches the terminal now (has it attached), its driver among
    /// them: its presence.
    Watchers(Vec<Member>),
    /// Who looks at the terminal now: those watching it
    /// whose client says its person looks at it (their focused pane, in a
    /// window that isn't minimised, or a `yori attach` window), each
    /// connection on its own, in the order they joined its session; this
    /// client's own among them once it says so ([`crate::Attachment::look`]).
    /// Told only to the terminal's watchers, and only when it changes. A
    /// report that decides nothing.
    Looking(Vec<Member>),
    /// Someone asks to drive (only the driver hears it): hand it over with
    /// [`crate::Attachment::give`], turn it down with
    /// [`crate::Attachment::not_now`], or leave it to end by itself.
    ControlRequested(Member),
    /// Who asks the driver for control now: every watcher
    /// hears it, and only when it changes ([`Feature::Asks`](crate::Feature::Asks)). From
    /// protocol 20, the window each asker asked from, in
    /// the order the daemon keeps the asks, the first first (the driver's
    /// card is the first's); this client's person is in it while it asks
    /// from any of its windows (`is_you`). From an older daemon, every
    /// window of each person who asks (D26), in the order they joined the
    /// session, the order of the asks not known.
    Asking(Vec<Member>),
    /// Control moved, and how, as the daemon tells every watcher
    /// ([`Feature::ControlNews`](crate::Feature::ControlNews)): who took it, handed it over or back, whose
    /// first key took it, who stopped driving or left, who was lowered and by
    /// whom. The app words it. Comes after the `Driver` that shows it. A daemon
    /// before protocol 20 says nothing of it.
    ControlMoved(ControlMove),
    /// This connection's keys went nowhere: `driver` drives (`None`: nobody,
    /// and this connection may not start driving now). Told once a
    /// streak, again only after control moves or its keys reach the
    /// program ([`Feature::ControlNews`](crate::Feature::ControlNews)): a first key that
    /// lost a race to take the terminal is told so.
    KeysGoNowhere {
        /// Who drives.
        driver: Option<Person>,
    },
    /// This connection's ask was refused: `by` said "Not now" lately, and
    /// it may ask again in `seconds` (as a value from
    /// protocol 20). An older daemon's refusal comes as
    /// [`Event::Error`], in its words.
    NotNow {
        /// The driver who said it.
        by: Person,
        /// When it may ask again.
        seconds: u32,
    },
    /// This connection's ask to drive ended, or moved to a new driver, and
    /// how ([`Feature::Asks`](crate::Feature::Asks)).
    AskEnded(AskEnd),
    /// Someone's ask of this client, the driver, ended, and how: its card
    /// goes ([`Feature::Asks`](crate::Feature::Asks)).
    AskWithdrawn {
        /// Who asked.
        by: Member,
        /// How it ended.
        how: AskEnd,
    },
    /// The screen was rebuilt after a daemon crash or a gap in the output:
    /// older lines may be missing or drawn at another size.
    Approximate,
    /// Its holder isn't answering: keys and ending it do nothing until
    /// `Reachable`.
    Unreachable,
    /// Its holder answers again; it carries on where it was.
    Reachable,
    /// The daemon had been refusing this connection's keys (too much was
    /// waiting for the program to read: an [`Event::Error`] said so), and
    /// takes them again, in its words. News, not a refusal: nothing typed
    /// since was lost.
    InputTakenAgain(String),
    /// One input of this connection's wasn't delivered, in the daemon's
    /// words, and nothing stays refused: later keys that fit are delivered,
    /// and no [`Event::InputTakenAgain`] follows. A refusal (a paste going
    /// out lost a piece), to show only until keys go again.
    InputRefused(String),
    /// Its program's own status: how it is when attached
    /// (`live: false`, only if it reports one), then each change as it
    /// happens (`live: true`). From a daemon of protocol 21 or later.
    Agent(AgentStatus),
    /// The program ended, with its exit code (or `None`). Nothing follows.
    /// The terminal stays listed, exited, until it is removed
    /// ([`crate::Client::remove`]); the session list already says so when
    /// this comes.
    Exited(Option<u32>),
    /// Its holder died. Nothing follows.
    Lost,
    /// The attachment was closed without the app detaching it: this
    /// client left the terminal's session ([`crate::Client::leave`]), or
    /// the daemon took the session from what this connection may see (its
    /// key's role there was removed), saying why: the reason,
    /// if it gave one. The terminal keeps running. Nothing follows.
    Detached(Option<String>),
    /// `by`, an owner of its session, took this terminal into a private
    /// session of their own ([`Feature::PrivateMove`](crate::Feature::PrivateMove)): the
    /// daemon closed this attachment, and a [`Event::Detached`] saying so
    /// follows. The terminal keeps running there; this client may no
    /// longer see it. Only from a daemon of the move's first build: since
    /// then a daemon closes the attachment without saying why or who, and only
    /// [`Event::Detached`] comes.
    TakenPrivate {
        /// Who took it.
        by: Person,
    },
    /// The connection to the daemon ended (it is restarting): the client
    /// is reconnecting by itself. A `Redraw` follows once it has.
    Reconnecting,
    /// Something the daemon refused or couldn't do, in its words.
    Error(String),
}

/// How an ask to drive ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskEnd {
    /// They drive now.
    Handed,
    /// The driver said not now: the asker's next ask of that terminal is
    /// refused for a while, saying when. `by`: who said it, from protocol
    /// 20; `None` from an older daemon.
    TurnedDown {
        /// Who said "Not now".
        by: Option<Person>,
    },
    /// The asker took it back.
    Cancelled,
    /// Someone else drives now, `to`: the ask is put to them, and stays.
    /// Not an end.
    Moved(Member),
    /// Nobody answered within the daemon's wait (2 minutes).
    Unanswered,
    /// The program ended, the asker detached or may no longer drive, or
    /// nobody drives any more.
    Ended,
}
