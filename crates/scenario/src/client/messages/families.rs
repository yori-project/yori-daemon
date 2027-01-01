//! Which family each message the daemon sends is of: one list for each
//! family, and every message in one of them, so a new message is placed in
//! a family before the scenario client builds. Each list is a pattern, so
//! the match that sorts messages by them is checked whole by the compiler.

use yori_proto::{self as proto, ServerMsg};

/// The families of messages the daemon sends, each applied by its own
/// handler.
pub(super) enum Told {
    /// A terminal attached, its output, history, redraws and who is here.
    Screen,
    /// What happened to an attached terminal: asks, its end, its agent.
    TerminalState,
    /// Answers kept whole, refusals and notices.
    Answer,
    /// Replies kept as what they made or said.
    Replied,
    /// A command's or a file's transfer opened, fed or ended.
    Transfer,
    /// A channel the daemon closed.
    Closed,
    /// An invite's channel.
    Invite,
    /// The machines nearby, and the latest release.
    Nearby,
    /// What this client doesn't show (the subscription keeps its own).
    Unshown,
}

/// What this client doesn't show. How control moved isn't checked by these
/// people; a notice or a refusal reads as the daemon's words before, so a
/// story reads either. Snapshots, events and missed events are kept in the
/// subscription. People pair at the command line (S-031, S-032) and chat
/// through the client crate, never through this client: a pairing's
/// channel says nothing it shows, and it asks nothing of a chat. The paths
/// and the files not read are shown by the app alone (the files not read
/// are told only to a client whose hello lists them, which this one's
/// doesn't, `speech::reads`). People forward at the command line (`yori
/// forward`), never through this client, whose hello lists no forwards
/// either.
macro_rules! unshown {
    () => {
        ServerMsg::ControlMoved(_)
            | ServerMsg::Notice(proto::Notice::KeysGoNowhere { .. })
            | ServerMsg::AccessChanged
            | ServerMsg::HistoryAdded { .. }
            | ServerMsg::Snapshot { id: None, .. }
            | ServerMsg::Event { .. }
            | ServerMsg::Missed
            | ServerMsg::PairCode(_)
            | ServerMsg::PairConfirmed
            | ServerMsg::PairEnded(_)
            | ServerMsg::PairClosed { .. }
            | ServerMsg::PairNotice { .. }
            | ServerMsg::HomeRelay { .. }
            | ServerMsg::ChatWatching { .. }
            | ServerMsg::ChatItem(_)
            | ServerMsg::ChatNews(_)
            | ServerMsg::ChatEnded(_)
            | ServerMsg::ChatAgain(_)
            | ServerMsg::ChatPosted { .. }
            | ServerMsg::ChatKeyPackage { .. }
            | ServerMsg::ChatRefused { .. }
            | ServerMsg::LetInNoMore { .. }
            | ServerMsg::DirectPaths { .. }
            | ServerMsg::FilesNotRead(_)
            | ServerMsg::Forwarding(_)
    };
}

/// [`Told::Screen`]'s messages.
macro_rules! of_a_screen {
    () => {
        ServerMsg::Attached { .. }
            | ServerMsg::Output(_)
            | ServerMsg::History { .. }
            | ServerMsg::Screen(_)
            | ServerMsg::Presence(_)
    };
}

/// [`Told::TerminalState`]'s messages.
macro_rules! of_a_terminal {
    () => {
        ServerMsg::ControlRequested { .. }
            | ServerMsg::AskEnded { .. }
            | ServerMsg::AskWithdrawn { .. }
            | ServerMsg::Exited { .. }
            | ServerMsg::Lost
            | ServerMsg::ScreenApproximate
            | ServerMsg::AgentStatus(_)
            | ServerMsg::InputMode(_)
            | ServerMsg::TakenPrivate { .. }
            | ServerMsg::MicStopped { .. }
            | ServerMsg::MicRecording { .. }
    };
}

/// [`Told::Answer`]'s messages: orchestration's answers and refusals, and
/// the machine's, kept whole.
macro_rules! answers {
    () => {
        ServerMsg::Notice(_)
            | ServerMsg::AgentHandover { .. }
            | ServerMsg::ForkCreated { .. }
            | ServerMsg::ForkUncertain { .. }
            | ServerMsg::Refused { .. }
            | ServerMsg::Error { .. }
            | ServerMsg::Ran { .. }
            | ServerMsg::Text { .. }
            | ServerMsg::Caller { .. }
            | ServerMsg::MovedPrivate { .. }
            | ServerMsg::WorktreeList { .. }
            | ServerMsg::WorktreeRemoved { .. }
            | ServerMsg::PortList { .. }
            | ServerMsg::OpenedInApp { .. }
            | ServerMsg::OpenAsked(_)
            | ServerMsg::MicStarted { .. }
            | ServerMsg::UsageId { .. }
            | ServerMsg::Key { .. }
            | ServerMsg::Net { .. }
            | ServerMsg::Trust { .. }
            | ServerMsg::Untrusted { .. }
            | ServerMsg::Trusted { .. }
            | ServerMsg::Machines { .. }
            | ServerMsg::MachineAdded { .. }
            | ServerMsg::Nearby { .. }
            | ServerMsg::WatchingNearby { .. }
            | ServerMsg::Pairing { .. }
            | ServerMsg::Invites { .. }
            | ServerMsg::LastUpdate { .. }
            | ServerMsg::SessionHistory { .. }
            | ServerMsg::SessionsEnded { .. }
    };
}

/// [`Told::Replied`]'s messages.
macro_rules! replies {
    () => {
        ServerMsg::Edited { .. }
            | ServerMsg::Listing { .. }
            | ServerMsg::Created { .. }
            | ServerMsg::Joined { .. }
            | ServerMsg::Snapshot { id: Some(_), .. }
            | ServerMsg::Resumed { .. }
            | ServerMsg::Done { .. }
            | ServerMsg::Status { .. }
            | ServerMsg::HandoverOk { .. }
            | ServerMsg::HandingOverInPlace { .. }
    };
}

/// [`Told::Transfer`]'s messages.
macro_rules! of_a_transfer {
    () => {
        ServerMsg::ExecStarted { .. }
            | ServerMsg::Ready { .. }
            | ServerMsg::Reading { .. }
            | ServerMsg::ExecOutput { .. }
            | ServerMsg::Data(_)
            | ServerMsg::Credit { .. }
            | ServerMsg::ExecEnded(_)
            | ServerMsg::ReadEnded { .. }
            | ServerMsg::Written { .. }
            | ServerMsg::Failed { .. }
    };
}

/// [`Told::Closed`]'s message.
macro_rules! closed {
    () => {
        ServerMsg::Closed
    };
}

/// [`Told::Invite`]'s messages.
macro_rules! of_an_invite {
    () => {
        ServerMsg::Inviting { .. }
            | ServerMsg::JoinAsked { .. }
            | ServerMsg::JoinEnded { .. }
            | ServerMsg::InviteEnded { .. }
            | ServerMsg::InviteOver { .. }
    };
}

/// [`Told::Nearby`]'s messages.
macro_rules! of_the_machines_nearby {
    () => {
        ServerMsg::NearbyFound(_)
            | ServerMsg::NearbyGone { .. }
            | ServerMsg::NearbyEnded { .. }
            | ServerMsg::Release { .. }
    };
}

/// The family `msg` is of: every message the daemon sends is in one
/// family's list above, so a new one is placed in a family before this
/// builds. The unshown are sorted first: they take a few cases of messages
/// whose others another family takes (a notice, a snapshot).
pub(super) fn told(msg: &ServerMsg) -> Told {
    match msg {
        unshown!() => Told::Unshown,
        of_a_screen!() => Told::Screen,
        of_a_terminal!() => Told::TerminalState,
        answers!() => Told::Answer,
        replies!() => Told::Replied,
        of_a_transfer!() => Told::Transfer,
        closed!() => Told::Closed,
        of_an_invite!() => Told::Invite,
        of_the_machines_nearby!() => Told::Nearby,
        ServerMsg::Browser(_)
        | ServerMsg::AppBridge(_)
        | ServerMsg::FileOp(_)
        | ServerMsg::Setup { .. }
        | ServerMsg::Sandbox { .. } => Told::Replied,
    }
}
