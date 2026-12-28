//! The features a daemon may offer, each named, so the app checks for one
//! rather than comparing versions.

/// What a daemon offers, so the app adapts without comparing versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Feature {
    /// Live, opt-in file and Changes requests.
    AgentTools,
    /// Sessions of several terminals: [`StartTerminal::session`](crate::StartTerminal::session) is honoured.
    Sessions,
    /// Terminals can be kept ([`StartTerminal::keep`](crate::StartTerminal::keep), [`crate::Client::keep`]).
    Keep,
    /// Pairing and the machines nearby ([`crate::Client::open_pairing`],
    /// [`crate::Client::pair`], [`crate::Client::nearby`]).
    Pairing,
    /// The structure documents: each session's tabs and splits kept by its
    /// machine ([`Session::structure`](crate::Session::structure), [`crate::Client::arrange`]) and the
    /// machine's pins ([`crate::Client::pins`]).
    Structure,
    /// Each terminal's foreground program ([`Terminal::program`](crate::Terminal::program)).
    Program,
    /// Leaving a session for good, giving up access there
    /// ([`crate::Client::leave_for_good`]).
    LeaveForGood,
    /// A terminal's history from before attaching it
    /// ([`crate::Client::attach_with_history`]).
    History,
    /// Running a command on the machine without a terminal
    /// ([`crate::Client::exec`], [`crate::Client::git`]; the
    /// pane bar's git reads).
    Exec,
    /// Updating the machine through its daemon ([`crate::Client::update`],
    /// [`crate::Client::last_update`]).
    Update,
    /// Asks to drive that end in ways both sides are told
    /// ([`crate::Attachment::ask_to_drive`], [`crate::Attachment::cancel_ask`],
    /// [`crate::Attachment::not_now`], [`Event::Asking`](crate::Event::Asking),
    /// [`Event::AskEnded`](crate::Event::AskEnded), [`Event::AskWithdrawn`](crate::Event::AskWithdrawn)).
    Asks,
    /// Changing a member's role in a session ([`crate::Client::set_role`]).
    Roles,
    /// Control news: [`Event::ControlMoved`](crate::Event::ControlMoved),
    /// [`Event::KeysGoNowhere`](crate::Event::KeysGoNowhere), and handing back decided by the daemon
    /// ([`crate::Attachment::hand_back`]).
    ControlNews,
    /// The news that who has access to the machine changed
    /// ([`crate::Client::access_changes`]).
    AccessNews,
    /// Each session's history, kept by its machine
    /// ([`crate::Client::session_history`], [`crate::Client::ended_sessions`],
    /// [`crate::Client::history_news`]).
    SessionHistory,
    /// Each terminal's agent status and who started it, in the listing
    /// ([`Terminal::agent`](crate::Terminal::agent), [`Terminal::started_by`](crate::Terminal::started_by)).
    AgentList,
    /// Each person's seen turn of a terminal's agent, kept by the machine
    /// ([`Agent::seen`](crate::Agent::seen), [`crate::Attachment::seen`]).
    Seen,
    /// Orchestration: helpers and their parents, typing and reading as an
    /// agent, and the turn each terminal was last asked at
    /// ([`crate::Client::run`], [`crate::Client::send`],
    /// [`crate::Client::keys`], [`crate::Client::read`],
    /// [`crate::Client::wait`]).
    Orchestrate,
    /// Whether each session is shared ([`Session::shared`](crate::Session::shared)), and a
    /// structure kept only for a shared one.
    Shared,
    /// A session's owner taking a terminal of a shared session into a
    /// private session of their own ([`crate::Client::move_to_private`]).
    PrivateMove,
    /// When each machine this home dials was last reached, kept by this
    /// home's daemon across restarts ([`Machine::last_seen`](crate::Machine::last_seen)).
    MachineSeen,
    /// The machines nearby told as its daemon finds them, with nothing
    /// asked again ([`crate::Client::watch_nearby`]). Without it,
    /// [`crate::Client::nearby`] asks each time.
    NearbyPushed,
    /// The newest signed release its daemon knows of, told to an Owner of
    /// the machine as it learns it ([`crate::Client::latest_release`]). Without
    /// it nothing is told of a release.
    Release,
    /// The machine's git worktrees, found and read by its daemon, and
    /// removing one ([`crate::Client::worktrees`],
    /// [`crate::Client::remove_worktree`]).
    Worktrees,
    /// An agent's conversation kept with its terminal: started with one
    /// ([`StartTerminal::conversation`](crate::StartTerminal::conversation)), told in the listing
    /// ([`Terminal::conversation`](crate::Terminal::conversation)) and recorded on its history's start.
    /// Without it, no conversation is started.
    Conversation,
    /// Start a native fork of a live agent's conversation in a new private
    /// session ([`crate::Client::fork_conversation`]).
    ForkConversation,
    /// Checked private owner agent handover and one-shot bracketed paste
    /// ([`crate::Client::observe_handover_source`],
    /// [`crate::Client::start_handover`], [`crate::Client::paste_handover`]).
    AgentHandover,
    /// Machines' relays: joining at a `y1:` address, recording a machine
    /// reached through its relay, and turning a machine's relay on or off
    /// ([`crate::Client::set_relay`]; protocol 38).
    /// Without it nothing about relays is asked.
    Relays,
    /// Chat in each session, relayed by its machine
    /// ([`crate::Client::watch_chat`] and the other chat calls).
    Chat,
    /// An end its daemon checks: only if nobody else is on the terminal
    /// but those named ([`crate::Client::end_checked`]), and who ended or
    /// removed each terminal. Without it a checked end is never sent.
    CheckedEnd,
    /// The machine's usage ID and system, for the app's anonymous usage
    /// counts ([`crate::Client::usage_facts`]). Without it none is asked for.
    UsageId,
    /// Microphone pass-through into Linux terminals
    /// ([`crate::Attachment::mic_start`], [`crate::Attachment::mic_stop`]).
    Mic,
    /// Filesystem creation, rename, delete, no-clobber writes, and unbounded
    /// reads (`file-ops`).
    FileOps,
}
