//! One terminal as the sidebar shows it: where it is in its life, its
//! agent status and its foreground program.

use super::{Member, Person, SessionId, Size, TerminalId, Watcher};
use std::path::PathBuf;
use yori_proto::{AgentNeeds, AgentState, Conversation, Port};

/// Where a terminal is in its life.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TerminalState {
    /// Its program runs.
    Running,
    /// Its program ended, with its exit code (`None`: no code, it was
    /// ended by a signal or how it ended is unknown).
    Exited {
        /// The exit code, if it had one.
        code: Option<u32>,
        /// Who ended it, when a person's end did: `None` when it ended by
        /// itself, or from a daemon before
        /// [`Feature::CheckedEnd`](crate::Feature::CheckedEnd).
        ended_by: Option<Person>,
    },
    /// Its holder still runs but isn't answering: listed with its last
    /// screen; nobody can drive or end it until the holder answers.
    Unreachable,
    /// Its holder died, so how its program ended is unknown.
    Lost,
    /// Its holder died while it was kept: it is still listed, read-only
    /// with its last screen, and comes back as a fresh shell when the
    /// daemon next starts, unless it is removed or no longer kept first.
    LostKept,
}

/// One terminal, as the sidebar shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    /// Which terminal; never changes.
    pub id: TerminalId,
    /// The session it belongs to; never changes.
    pub session: SessionId,
    /// Its name, set once when it starts.
    pub name: String,
    /// Its folder, when the daemon says.
    pub folder: Option<PathBuf>,
    /// The program it runs, as the daemon shows it.
    pub command: String,
    /// The title its program set, when the daemon says.
    pub title: Option<String>,
    /// Its real size: its driver's.
    pub size: Size,
    /// Where it is in its life.
    pub state: TerminalState,
    /// Who drives it (`None`: nobody).
    pub driver: Option<Member>,
    /// Who watches it (has it attached), its driver among them, in the
    /// order the listing gives its session's members.
    pub watchers: Vec<Member>,
    /// It is kept: if its program is gone without ending by itself (a
    /// reboot, or its holder died), it comes back as a fresh login shell
    /// in its last folder (product.md, Keep).
    pub keep: bool,
    /// What runs in its foreground now, when the daemon
    /// says ([`Feature::Program`](crate::Feature::Program)): `None` while that isn't known, and once
    /// its program has ended.
    pub program: Option<Program>,
    /// Who started it, as its machine names them, and whether that is this
    /// client's own person ([`Feature::AgentList`](crate::Feature::AgentList)): `None`
    /// when the machine doesn't say, or doesn't know.
    pub started_by: Option<Person>,
    /// Its program's own status, as its machine lists it to everyone who
    /// may see the terminal ([`Feature::AgentList`](crate::Feature::AgentList)):
    /// `None` while it has none.
    pub agent: Option<Agent>,
    /// The terminal it is a **helper** of ([`Feature::Orchestrate`](crate::Feature::Orchestrate)): the one
    /// whose program started it with `yori run`, in the same session. It ends
    /// with that one's program unless it was started to outlive it. `None` for
    /// every other.
    pub parent: Option<TerminalId>,
    /// The agent's conversation its program runs, as its machine keeps it
    /// ([`Feature::Conversation`](crate::Feature::Conversation)): `None` for any other
    /// terminal, and once its program has ended. Only one terminal of a
    /// machine runs a conversation at a time.
    pub conversation: Option<Conversation>,
    /// The TCP ports its programs listen on, by port then address, as its
    /// machine's daemon tells an Owner of the machine, kept current as they
    /// change: empty for anyone else, and once its program has ended
    /// (product.md, Port).
    pub ports: Vec<Port>,
}

/// A terminal's **agent status** in the listing (product.md, Agent): what its
/// program last reported about itself (`OSC 7501`), as its machine keeps it.
/// The same for the app and the command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// What it says it is doing.
    pub state: AgentState,
    /// What it needs, when blocked and it said.
    pub needs: Option<AgentNeeds>,
    /// The program's stable name (`cargo`), if it gave one.
    pub app: Option<String>,
    /// Its short label for people, if it gave one (at most 120
    /// characters, marked where the machine cut it).
    pub title: Option<String>,
    /// Its line for people, if it gave one (at most 300 characters).
    pub msg: Option<String>,
    /// How far along it says it is, 0 to 100, if it said.
    pub progress: Option<u8>,
    /// Its turns: how many times its state has left `working`.
    pub turn: u64,
    /// How long its state had held when this client heard it, as its
    /// machine counted by its own clock ([`Agent::held`]).
    pub held_when_heard: std::time::Duration,
    /// When this client heard it, by its own clock. Two machines' clocks
    /// are never compared.
    pub heard: std::time::Instant,
    /// The highest of its turns this client's person has **seen**, as its
    /// machine keeps it for them alone ([`Feature::Seen`](crate::Feature::Seen)): 0 before they have
    /// seen any. From a machine that keeps none, every turn (`turn`), so none
    /// shows Finished.
    pub seen: u64,
    /// Its turns when it was last asked something: a `yori send`, `yori
    /// keys` or a helper's task delivered to it ([`Feature::Orchestrate`](crate::Feature::Orchestrate)). A
    /// turn ending after it is the one owed.
    pub asked_at: Option<u64>,
    /// Its state has changed since it was last asked: a `blocked` or
    /// `error` from before then is what the asking answered, not news.
    pub moved_since_asked: bool,
}

impl Terminal {
    /// Everyone on it a checked end from this client counts, but this very
    /// connection: each watcher's [`Member::counted_as`], each once, in the
    /// listing's order: exactly whom its daemon's `Watched` would name.
    /// Empty from a daemon without [`Feature::CheckedEnd`](crate::Feature::CheckedEnd).
    pub fn others(&self) -> Vec<Watcher> {
        let mut others: Vec<Watcher> = Vec::new();
        for w in self.watchers.iter().filter(|w| !w.this_connection).filter_map(|w| w.counted_as.clone()) {
            if !others.iter().any(|o| o.id == w.id) {
                others.push(w);
            }
        }
        others
    }
}

impl Agent {
    /// How long its state has held now: what its machine said, and how
    /// long ago this client heard it.
    pub fn held(&self) -> std::time::Duration {
        self.held_when_heard + self.heard.elapsed()
    }

    /// A turn of it has ended that this client's person hasn't seen.
    pub fn unseen(&self) -> bool {
        self.turn > self.seen
    }

    /// The **agent state** a person is shown of it while its terminal runs
    /// ([`crate::agents::State`]).
    pub fn shown(&self) -> crate::agents::State {
        crate::agents::State::of(self)
    }
}

/// A terminal's **foreground program** (product.md): what runs in its
/// foreground, by name only, never its arguments. The app matches it to
/// the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Program {
    /// The file name it was started as (`vim`, `zsh`, `python3.12`).
    pub name: String,
    /// When it is an interpreter (`node`, `python3`, `bun`, `deno`,
    /// `ruby`), the file name of the script it runs, if it runs one.
    pub script: Option<String>,
}
