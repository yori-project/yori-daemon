//! The short timers, for tests, and why each is safe.

use super::table::{Table, ms, secs};

impl Table {
    /// The short timers, for tests. Each is far above what a loaded
    /// machine takes for the work it bounds (said beside it), so only a
    /// test that waits for it to fire sees it fire.
    pub const SHORT: Table = Table {
        // A keepalive every second: two must be lost, and a round trip
        // more, before the silence counts. The longest silence an idle
        // link had under a loaded `just check` was 1.3 s
        // (`an_idle_link_is_always_heard_and_never_heard_again` prints it).
        not_answering: secs(3),
        // Half a keepalive, as the real one.
        hearing_every: ms(500),
        // The least `network.keepalive` takes.
        keepalive: secs(1),
        // Past three times not answering (as the real one), and past the
        // scenarios' headroom on a promise of 2 s (five times it), so a
        // close promised that soon is never mistaken for a connection
        // timing out.
        idle_timeout: secs(12),
        // A loopback handshake takes milliseconds; under load, under 0.5 s.
        handshake_time: secs(4),
        // Each message is answered as soon as its side has worked it out
        // (milliseconds; the slowest, a key code's proof, under 0.5 s).
        pair_message_time: secs(3),
        // The people are tests and harness persons, who answer within a
        // step or two; an app person on a loaded machine within seconds.
        pair_answer_time: secs(20),
        pair_spacing: secs(2),
        // A connection says hello as soon as its handshake is done.
        pair_hello_wait: ms(1500),
        stall_wait: secs(2),
        address_wait: secs(2),
        turned_away_every: secs(2),
        // The other end closes as soon as it has read the last message.
        served_close_wait: secs(1),
        // A client says hello as soon as its handshake is done.
        hello_wait: secs(3),
        // A holder that is there answers at once (milliseconds).
        holder_hello_wait: secs(1),
        holder_retry_most: secs(1),
        holder_stable: secs(6),
        // A daemon that is there watches within milliseconds.
        adopt_hold: secs(6),
        // A shell or `cat` ends on hangup within milliseconds.
        kill_grace: ms(250),
        // A client that reads takes what it is sent within milliseconds.
        flush_wait: secs(1),
        // `yori restart` closes its connection as soon as it is answered.
        in_place_wait: secs(1),
        // Asks are answered within a step or two; an app person sees one
        // and clicks within seconds on a loaded machine (the smoke check
        // and S-063, of an ask ending unanswered, used 6 s and 5 s before
        // the table).
        ask_wait: secs(8),
        // A refused ask is tried again within a step or two of the "Not
        // now" (S-063: an app person told, then asking again).
        not_now_wait: secs(4),
        // A burst of reports a test sends goes in milliseconds.
        looking_period: ms(500),
        // Five quiet seconds' worth of typing at least a key a second.
        quiet_most: secs(5),
        retry_bind: ms(500),
        // It ends as soon as the closes have gone; a test that needs them
        // seen lengthens it (the daemon's `let_go_wait`).
        let_go_wait: ms(500),
        // A login shell that answers takes milliseconds.
        login_shell_wait: secs(3),
        // A daemon answers a greeting and a subscription in milliseconds;
        // a big snapshot comes steadily, never a second apart.
        answer_wait: secs(4),
        // The close follows the end in milliseconds, loaded.
        close_reason_wait: secs(1),
        redial_most: secs(3),
        // A loopback dial and hello: milliseconds, under 0.5 s loaded.
        dial_wait: secs(2),
        check_wait: secs(2),
        // A daemon that serves takes a connection within milliseconds and
        // exits on SIGINT within tens of them (22 ms measured); loaded,
        // well under a second.
        stop_wait: secs(3),
        // The automation sends a double click's presses in one batch.
        double_click: ms(200),
        blink_for: ms(2500),
        // A check is two files of a few hundred bytes from a stand-in
        // host on this machine: well under a second, loaded.
        release_check: secs(1),
        // A search of a scratch home takes milliseconds; a test asks
        // again until what the next search finds shows.
        worktree_search_age: secs(1),
        // A relay on this machine is reached and listened at in
        // milliseconds; a test waits a few tries out.
        relay_retry_first: ms(100),
        relay_retry_most: ms(800),
        // Long past the first waits, so a relay that takes a listener
        // and drops it at once is never taken for one that works.
        relay_stable: secs(3),
        // A relay on this machine hangs up on a `Leaving` in
        // milliseconds; only a test of one that never answers waits it out.
        relay_leave_wait: ms(500),
        // A relay on this machine answers a `Ping` in milliseconds; a
        // loaded machine holds one up for well under a second, and a word
        // that comes anyway costs only a take-over.
        relay_ask_after: ms(500),
        relay_answer_wait: secs(1),
        // Past the first wait, short of the longest between tries of a relay.
        take_over_retry_most: ms(400),
        // A take-over over loopback is proved in milliseconds.
        take_over_least: ms(200),
        // A loopback ping is answered in milliseconds; the rounds of a
        // try are spread only so that one lost doesn't lose them all.
        direct_probe_every: ms(100),
        direct_keepalive: ms(500),
        // Four keepalives: a loaded machine never goes that long without
        // answering a ping (the longest an idle link went unheard under a
        // loaded `just check` was 1.3 s).
        direct_quiet: secs(2),
        // Past a try and its quiet, so a test waits one retry out.
        direct_retry: secs(4),
        // A test that changes addresses twice in a row waits it out once.
        direct_try_least: secs(1),
        // A test that changes a machine's addresses sees it in a step.
        direct_addresses_every: ms(500),
        // A test's machine moves in a step; a change's parts come together.
        network_quiet: ms(50),
        network_settle: ms(200),
        // Looks on loopback read in a moment.
        network_look_least: ms(50),
        // The real quarter second: a story waits for a port within a
        // second, and counts the looks an idle machine makes over several.
        ports_look_after: ms(250),
        // A pacing, bounding no work: each try is a loopback request of
        // milliseconds, and the machine is asked again only once it said so.
        chat_again_first: ms(200),
        chat_again_most: secs(2),
        // Holds no work back: a device is let in again once it is over,
        // so a test sees a re-add within seconds.
        chat_hold_first: secs(2),
        chat_hold_most: secs(16),
        // Holds no work back: an answer never waits for it.
        setup_again_first: secs(1),
        setup_again_most: secs(4),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_short_table_keeps_every_order_the_real_one_has() {
        for t in [Table::REAL, Table::SHORT] {
            // A keepalive is heard well before the silence counts, and that
            // is said before the idle timeout ends the connection.
            assert!(t.keepalive * 2 <= t.not_answering, "{t:?}");
            assert!(t.not_answering * 3 <= t.idle_timeout, "{t:?}");
            assert_eq!(t.hearing_every * 2, t.keepalive, "{t:?}");
            // A dialer's patience covers a handshake; `yori connect` and
            // `yori machines` give up on a dial first.
            assert!(t.dial_wait <= t.handshake_time && t.check_wait <= t.handshake_time, "{t:?}");
            // A connection with nothing to say is closed only after hello.
            assert!(t.pair_hello_wait <= t.hello_wait, "{t:?}");
            // A holder's hold outlasts the daemon's patience with it.
            assert!(t.holder_hello_wait < t.adopt_hold, "{t:?}");
            assert!(t.holder_retry_most < t.holder_stable, "{t:?}");
            // "Not now" is told in whole seconds.
            assert_eq!(t.not_now_wait.subsec_nanos(), 0, "{t:?}");
            // `yori stop`'s wait is told in whole seconds.
            assert_eq!(t.stop_wait.subsec_nanos(), 0, "{t:?}");
            assert!(t.not_now_wait < t.ask_wait, "{t:?}");
            // A relay's waits grow, and one that works lasts past the first.
            assert!(t.relay_retry_first < t.relay_retry_most, "{t:?}");
            assert!(t.relay_retry_first * 2 < t.relay_stable, "{t:?}");
            // Take-overs back off within the reconnect's waits, and a relay
            // is asked before its silence counts.
            assert!(t.relay_retry_first < t.take_over_retry_most, "{t:?}");
            assert!(t.take_over_retry_most < t.relay_retry_most, "{t:?}");
            assert!(t.relay_ask_after < t.relay_answer_wait, "{t:?}");
            // A try's rounds all go before it stops listening; a direct
            // path is pinged a few times before its silence counts; and a
            // try is over before the next.
            assert!(t.direct_probe_every * 3 < t.direct_quiet, "{t:?}");
            assert!(t.direct_keepalive * 2 < t.direct_quiet, "{t:?}");
            assert!(t.direct_quiet < t.direct_retry, "{t:?}");
            assert!(t.direct_try_least < t.direct_retry, "{t:?}");
            // A change that settles is taken before its longest wait.
            assert!(t.network_quiet < t.network_settle, "{t:?}");
            assert!(t.network_look_least < t.direct_addresses_every, "{t:?}");
            // A chat runner's wait grows from its first to its most.
            assert!(t.chat_again_first < t.chat_again_most, "{t:?}");
            assert!(t.chat_hold_first < t.chat_hold_most, "{t:?}");
            // And so does the wait before a login shell is asked again.
            assert!(t.setup_again_first < t.setup_again_most, "{t:?}");
        }
        // Every short timer is at most its real one.
        for ((name, real), (_, short)) in Table::REAL.named().into_iter().zip(Table::SHORT.named()) {
            assert!(short <= real, "{name}: {short:?} is longer than {real:?}");
        }
    }
}
