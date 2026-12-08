//! How much a machine's chat relay holds, and the test setting that makes it
//! hold little ([`CHAT_BOUNDS_VAR`]).

use super::held::Window;

/// How much a chat may hold, and for how long.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Bounds {
    /// The most bytes one chat holds.
    pub chat_bytes: usize,
    /// The most items one chat holds.
    pub chat_items: usize,
    /// The most bytes one chat holds of what one device posted: nobody
    /// fills a chat alone, and so puts the devices that are away behind.
    pub poster_bytes: usize,
    /// What each chat holds that doesn't count against `machine_bytes`:
    /// a post that leaves its chat within it always fits.
    pub chat_floor: usize,
    /// The most bytes every chat of the machine holds together past its
    /// floor.
    pub machine_bytes: usize,
    /// How long an item is held for a device that hasn't taken it, in
    /// milliseconds.
    pub held_for: u64,
    /// How much one watch is sent beyond what its device has taken: more
    /// comes as the device says what it took.
    pub window: Window,
    /// The most devices that wait to be let in at once, each with its key
    /// packages kept.
    pub waiting: usize,
}

impl Bounds {
    /// What a daemon holds: 8 MiB or
    /// 10,000 items a chat, of which 2 MiB one device's posts, 64 MiB the
    /// machine past each chat's first 256 KiB, each item for 30 days; 64
    /// devices waiting a chat.
    pub(crate) const REAL: Bounds = Bounds {
        chat_bytes: 8 << 20,
        chat_items: 10_000,
        poster_bytes: 2 << 20,
        chat_floor: 256 << 10,
        machine_bytes: 64 << 20,
        held_for: 30 * 24 * 60 * 60 * 1000,
        window: Window { items: 64, bytes: 1 << 20 },
        waiting: 64,
    };

    /// Tests only ([`ChatBounds::Small`]): 16 items a chat, so a device
    /// away while a few more are said falls behind, and a watch sent 4
    /// past what its device took, so one can fall behind with items held
    /// for it it was never sent, as with the real bounds; 2 devices
    /// waiting, so a third is refused; a machine that counts 32 KiB past
    /// each chat's first 16, so one session's away device fills it with a
    /// dozen long messages. Each byte bound as much smaller; the 30 days
    /// as they are (no test waits them out).
    const SMALL: Bounds = Bounds {
        chat_bytes: 256 << 10,
        chat_items: 16,
        poster_bytes: 64 << 10,
        chat_floor: 16 << 10,
        machine_bytes: 32 << 10,
        held_for: Bounds::REAL.held_for,
        window: Window { items: 4, bytes: 64 << 10 },
        waiting: 2,
    };

    pub(super) fn of(bounds: ChatBounds) -> Bounds {
        match bounds {
            ChatBounds::Real => Bounds::REAL,
            ChatBounds::Small => Bounds::SMALL,
        }
    }
}

/// The variable that makes a daemon's chat relay hold little: `small`
/// ([`ChatBounds::from_env`]). Set only by tests, and `yori daemon` takes
/// it only when a test started it; never in `config.toml`.
pub const CHAT_BOUNDS_VAR: &str = "YORI_TEST_CHAT_BOUNDS";

/// How much a daemon's chat relay holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatBounds {
    /// What every user's daemon holds.
    Real,
    /// Tests only: a chat holds 16 items, so a test puts a device away
    /// behind with a few messages, not thousands.
    Small,
}

impl ChatBounds {
    /// [`ChatBounds::Small`] when this process's [`CHAT_BOUNDS_VAR`] says
    /// `small`; else, as for every user, [`ChatBounds::Real`].
    pub fn from_env() -> ChatBounds {
        match std::env::var(CHAT_BOUNDS_VAR) {
            Ok(bounds) if bounds == "small" => ChatBounds::Small,
            _ => ChatBounds::Real,
        }
    }
}

/// What the log says of a daemon whose chat relay holds little.
pub(crate) const SMALL_CHAT_BOUNDS_NOTE: &str =
    "YORI_TEST_CHAT_BOUNDS=small is set: this daemon's chat relay holds 16 items a chat (for tests only)";
