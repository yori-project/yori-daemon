//! The table itself: every product timer a test could wait out, by name.
//! Its two sets of values are [`Table::REAL`] and [`Table::SHORT`].

use std::time::Duration;

pub(super) const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

pub(super) const fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The table, from its rows: each a timer's name, with its doc before it.
/// The struct and [`Table::named`] are both made from the one list, so a
/// timer can't be in one and not the other.
macro_rules! table {
    ($($(#[$doc:meta])* $timer:ident,)*) => {
        /// Every product timer a test waits out. Each field's doc names
        /// the timer it was (the constant's name before the table) and
        /// what it bounds.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub struct Table {
            $($(#[$doc])* pub $timer: Duration,)*
        }

        /// How many timers the table has.
        const TIMERS: usize = [$(stringify!($timer)),*].len();

        impl Table {
            /// Every timer, by its field's name, in the table's order.
            pub fn named(&self) -> [(&'static str, Duration); TIMERS] {
                [$((stringify!($timer), self.$timer),)*]
            }
        }
    };
}

table! {
    // The transport (`yori_net::quic`).
    /// `NOT_ANSWERING`: how long a connection may hear nothing at all from
    /// the other end before its machine counts as not answering.
    not_answering,
    /// `HEARING_EVERY`: how often, at most, a client asks whether it
    /// hears the other end: half a keepalive.
    hearing_every,
    /// `KEEPALIVE`: the default keepalive (`network.keepalive`).
    keepalive,
    /// `IDLE_TIMEOUT`: the default idle timeout (`network.idle_timeout`).
    idle_timeout,
    /// `HANDSHAKE_TIME`: how long a handshake may take, and a dialer's
    /// patience.
    handshake_time,

    // Pairing and joining (`yori_net::pair`, the daemon's `pairing` and
    // `invites`).
    /// `MESSAGE_TIME`: how long each side of a pairing waits for the
    /// other's next message.
    pair_message_time,
    /// `PEOPLE_TIME`: how long the people have to compare a pairing's
    /// codes and answer: the daemon's `pair_answer_time`.
    pair_answer_time,
    /// `PAIR_SPACING`: the least time between two pairing attempts from
    /// one address: the daemon's `pair_spacing`.
    pair_spacing,
    /// The invites' `HELLO_WAIT`: how long a `yori-pair` connection read
    /// while an invite is live has to say `Hello` (the daemon's
    /// `pair_hello_wait`).
    pair_hello_wait,
    /// `STALL_WAIT`: how long an address whose `yori-pair` connection
    /// stalled waits before one from it is read again.
    stall_wait,
    /// `ADDRESS_WAIT`: how long an address waits after a wrong key code.
    address_wait,
    /// `TURNED_AWAY_EVERY`: how often, at most, connections turned away
    /// are logged and told.
    turned_away_every,
    /// The `CLOSE_WAIT` of the daemon's served, paired and joined
    /// connections: how long one that has been answered has to close by
    /// itself before it is closed.
    served_close_wait,

    // The daemon.
    /// The daemon's `HELLO_WAIT`: how long a network connection has to
    /// say hello once its transport let it in.
    hello_wait,
    /// The link's `HELLO_WAIT`: how long a holder has to answer a daemon's
    /// hello (the daemon's `holder_hello_wait`).
    holder_hello_wait,
    /// `MOST_RETRY`: the longest wait between tries to reach a holder
    /// (from 100 ms, doubling).
    holder_retry_most,
    /// `STABLE`: a holder connection that lasted this long was working,
    /// so if it breaks the holder is tried again at once.
    holder_stable,
    /// `ADOPT_HOLD`: the longest a holder holds back a terminal for a
    /// daemon that connected and neither watches nor releases it.
    adopt_hold,
    /// `KILL_GRACE`: ending a program, how long after hangup, and again
    /// after terminate, before the next signal (sessions.md).
    kill_grace,
    /// `FLUSH_WAIT`: how long a connection the daemon closes, or takes a
    /// session from, has to take what it is sent first.
    flush_wait,
    /// `IN_PLACE_WAIT`: how long a daemon restarting in place waits for
    /// the connection that asked to close before it execs anyway.
    in_place_wait,
    /// `ASK_WAIT`: how long an ask to drive waits for an answer.
    ask_wait,
    /// `NOT_NOW_WAIT`: how long after a "Not now" the next ask is
    /// refused. Whole seconds: it is told in seconds.
    not_now_wait,
    /// The second `LOOKING_PER_SECOND` counts in: one connection's
    /// `Looking` reports past the limit wait for it.
    looking_period,
    /// `QUIET_MOST`: how long `Send` or `Keys` waits for nobody to have
    /// typed before it is refused, busy.
    quiet_most,
    /// `RETRY_BIND`: how long after a failed bind (the port in use) it is
    /// tried again.
    retry_bind,
    /// `LET_GO_WAIT`: the longest a daemon letting go of the network waits
    /// for its connections' closes to go out (the daemon's
    /// `let_go_wait`). It ends as soon as they have gone.
    let_go_wait,

    // Clients: the client crate, `yori` and the app.
    /// `SHELL_WAIT`: how long looking for `yori` in the login shell may
    /// take.
    login_shell_wait,
    /// The client's `ANSWER_WAIT`: how long a connection to another
    /// machine may say nothing while it is answered (its greeting, its
    /// snapshot) before it is given up on.
    answer_wait,
    /// How long a client waits, once another machine's connection ended,
    /// for its close to say why (#231): a key no longer trusted stops the
    /// client for good, any other end is dialed again. The daemon closes
    /// so right after the end of what it sends, in the same task.
    close_reason_wait,
    /// `REDIAL_MOST`: the longest wait between dials of a machine that
    /// isn't reached (from 250 ms, doubling): the client's and the app's.
    redial_most,
    /// `yori connect`'s `DIAL_WAIT`: how long it tries to reach the
    /// machine it set up.
    dial_wait,
    /// `yori machines`' `CHECK_WAIT`: how long it tries each machine.
    check_wait,
    /// `yori stop`'s `STOP_WAIT`: how long it waits for a daemon holding
    /// the home's lock to take a connection, and for the daemon it
    /// signalled to exit and free the lock. Whole seconds: it is told in
    /// seconds.
    stop_wait,
    /// The app's `DOUBLE_CLICK`: the most time between the clicks of a
    /// double click.
    double_click,
    /// The app's `BLINK_FOR`: how long the cursor blinks after the last
    /// key before it stays on.
    blink_for,
    /// How long a daemon waits after one check for a new release before
    /// the next.
    release_check,
    /// The daemon's worktree search: how old its last
    /// search of the home may be before an ask for the worktrees starts
    /// another.
    worktree_search_age,

    // A listener's place at its relay (`yori_net::relay`).
    /// How long after its relay is lost, or can't be listened at, a
    /// listener tries it again the first time; twice as long each time
    /// after.
    relay_retry_first,
    /// The longest a listener waits between two tries of its relay.
    relay_retry_most,
    /// A connection to a relay that lasted this long was working: after
    /// it is lost the waits start again from the first.
    relay_stable,
    /// The most a machine giving its place at a relay up waits, once it
    /// said `Leaving`, for the relay to have read it (the relay hangs up)
    /// before it closes the connection itself
    /// (`yori_relay_client`).
    relay_leave_wait,
    /// How long a machine's connection to its relay may have sent and heard
    /// nothing since before it asks with a `Ping` at once.
    relay_ask_after,
    /// The least time a `Ping` with nothing heard after it waits before the
    /// relay counts as not answering: three probe timeouts of the measured
    /// round trip when that is longer.
    relay_answer_wait,
    /// The longest wait between two take-overs of a connection to a relay,
    /// or two resumes of a session: what the unanswered backoff, the resume
    /// backoff and the reconnect backoff while a session waits grow to.
    take_over_retry_most,
    /// The least time left before a relay gives a place up in which a
    /// take-over or resume attempt is started.
    take_over_least,

    // A connection through a relay going direct (`yori_net::relay::direct`).
    /// How far apart the rounds of pings of one try go.
    direct_probe_every,
    /// How often a direct path is pinged while it is the connection's.
    direct_keepalive,
    /// How long a direct path may bring no pong back before the
    /// connection goes through the relay again; and how long a try
    /// listens for its pongs.
    direct_quiet,
    /// How long after a try that found nothing the next one starts,
    /// while nothing changed.
    direct_retry,
    /// The least time between the starts of two tries, whatever asks for
    /// the second: the other end can't keep this one pinging.
    direct_try_least,
    /// How often an end looks at its own addresses, to tell the other end
    /// and try again when they changed.
    direct_addresses_every,
    /// How long an interface whose network changed keeps one
    /// fingerprint, with a gateway, before it is settled; and how long an
    /// address may be missing before it has left.
    network_quiet,
    /// The longest an interface whose network changed stays unsettled,
    /// from the first change, however its parts keep coming (the link,
    /// then its addresses, then its gateways); and the least gap after it
    /// settles before it settles again, which grows up to four times this
    /// for a network that never settles.
    network_settle,
    /// The least time between the starts of two looks at the process's
    /// networks, however often the system speaks.
    network_look_least,

    // A terminal's ports (the daemon's).
    /// How long after a terminal's program writes output its machine's
    /// daemon looks up the ports its programs listen on (a server says it
    /// is ready as it starts listening), and the least time between two
    /// looks at one terminal.
    ports_look_after,

    // A session's chat (the client crate's chat runner, the daemon's chat
    // relay).
    /// A chat runner's first wait, after the session's machine says what
    /// it refused as passing may be asked again (`ChatAgain`), before it
    /// asks a kind of request again.
    chat_again_first,
    /// The longest a chat runner's wait grows, doubling while each try of
    /// one kind is refused again.
    chat_again_most,
    /// A device's first re-add hold, once it said it can't follow a chat: no
    /// add lets it in again before.
    chat_hold_first,
    /// The longest a device's re-add hold grows, doubling with each report.
    chat_hold_most,

    // Setting up the machine (the daemon's).
    /// The first wait before a login shell that didn't say its environment is
    /// asked again.
    setup_again_first,
    /// The longest that wait grows, doubling while the shell keeps failing.
    setup_again_most,
}

impl Table {
    /// This is the short table.
    pub fn is_short(&self) -> bool {
        *self == Table::SHORT
    }
}
