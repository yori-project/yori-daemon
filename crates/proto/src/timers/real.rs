//! The real timers: what every user's processes run on.

use super::table::{Table, ms, secs};

impl Table {
    /// The real timers: what every user's processes run on.
    pub const REAL: Table = Table {
        not_answering: secs(10),
        hearing_every: ms(2500),
        keepalive: secs(5),
        idle_timeout: secs(30),
        handshake_time: secs(10),
        pair_message_time: secs(10),
        pair_answer_time: secs(120),
        pair_spacing: secs(10),
        pair_hello_wait: secs(3),
        stall_wait: secs(10),
        address_wait: secs(10),
        turned_away_every: secs(10),
        served_close_wait: secs(2),
        hello_wait: secs(10),
        holder_hello_wait: secs(5),
        holder_retry_most: secs(5),
        holder_stable: secs(30),
        adopt_hold: secs(30),
        kill_grace: secs(1),
        flush_wait: secs(2),
        in_place_wait: secs(5),
        ask_wait: secs(120),
        not_now_wait: secs(10),
        looking_period: secs(1),
        quiet_most: secs(30),
        retry_bind: secs(2),
        let_go_wait: ms(500),
        login_shell_wait: secs(5),
        answer_wait: secs(10),
        close_reason_wait: secs(1),
        redial_most: secs(30),
        dial_wait: secs(3),
        check_wait: secs(3),
        stop_wait: secs(20),
        double_click: ms(400),
        blink_for: secs(30),
        release_check: secs(300),
        worktree_search_age: secs(300),
        relay_retry_first: secs(1),
        relay_retry_most: secs(60),
        relay_stable: secs(30),
        relay_leave_wait: secs(2),
        relay_ask_after: secs(2),
        relay_answer_wait: secs(3),
        take_over_retry_most: secs(8),
        take_over_least: secs(2),
        direct_probe_every: ms(250),
        direct_keepalive: secs(1),
        direct_quiet: secs(3),
        direct_retry: secs(300),
        direct_try_least: secs(30),
        direct_addresses_every: secs(5),
        network_quiet: ms(500),
        network_settle: secs(2),
        network_look_least: ms(250),
        ports_look_after: ms(250),
        chat_again_first: secs(1),
        chat_again_most: secs(60),
        chat_hold_first: secs(60),
        chat_hold_most: secs(60 * 60),
        setup_again_first: secs(10),
        setup_again_most: secs(60 * 60),
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_real_table_is_every_timer_as_it_was_before_the_table() {
        // The constants as they were in the code before the table
        // (sessions.md): without the switch nothing a user sees changes.
        let before = Table {
            not_answering: Duration::from_secs(10),
            hearing_every: Duration::from_millis(2500),
            keepalive: Duration::from_secs(5),
            idle_timeout: Duration::from_secs(30),
            handshake_time: Duration::from_secs(10),
            pair_message_time: Duration::from_secs(10),
            pair_answer_time: Duration::from_secs(120),
            pair_spacing: Duration::from_secs(10),
            pair_hello_wait: Duration::from_secs(3),
            stall_wait: Duration::from_secs(10),
            address_wait: Duration::from_secs(10),
            turned_away_every: Duration::from_secs(10),
            served_close_wait: Duration::from_secs(2),
            hello_wait: Duration::from_secs(10),
            holder_hello_wait: Duration::from_secs(5),
            holder_retry_most: Duration::from_secs(5),
            holder_stable: Duration::from_secs(30),
            adopt_hold: Duration::from_secs(30),
            kill_grace: Duration::from_secs(1),
            flush_wait: Duration::from_secs(2),
            in_place_wait: Duration::from_secs(5),
            ask_wait: Duration::from_secs(120),
            not_now_wait: Duration::from_secs(10),
            looking_period: Duration::from_secs(1),
            quiet_most: Duration::from_secs(30),
            retry_bind: Duration::from_secs(2),
            let_go_wait: Duration::from_millis(500),
            login_shell_wait: Duration::from_secs(5),
            answer_wait: Duration::from_secs(10),
            // #231: the client's fixed second, before it was in the table.
            close_reason_wait: Duration::from_secs(1),
            redial_most: Duration::from_secs(30),
            dial_wait: Duration::from_secs(3),
            check_wait: Duration::from_secs(3),
            // New with `yori stop`.
            stop_wait: Duration::from_secs(20),
            double_click: Duration::from_millis(400),
            blink_for: Duration::from_secs(30),
            // New with the table, every 5 minutes.
            release_check: Duration::from_secs(300),
            worktree_search_age: Duration::from_secs(300),
            // New with the relay path.
            relay_retry_first: Duration::from_secs(1),
            relay_retry_most: Duration::from_secs(60),
            relay_stable: Duration::from_secs(30),
            // New with a machine's `Leaving`.
            relay_leave_wait: Duration::from_secs(2),
            // New with noticing a relay that stopped answering.
            relay_ask_after: Duration::from_secs(2),
            relay_answer_wait: Duration::from_secs(3),
            take_over_retry_most: Duration::from_secs(8),
            // New with the take-over's time budget.
            take_over_least: Duration::from_secs(2),
            // New with going direct.
            direct_probe_every: Duration::from_millis(250),
            direct_keepalive: Duration::from_secs(1),
            direct_quiet: Duration::from_secs(3),
            direct_retry: Duration::from_secs(300),
            direct_try_least: Duration::from_secs(30),
            direct_addresses_every: Duration::from_secs(5),
            // New with hearing the system.
            network_quiet: Duration::from_millis(500),
            network_settle: Duration::from_secs(2),
            // New with spacing the looks at the networks.
            network_look_least: Duration::from_millis(250),
            // New with a terminal's ports.
            ports_look_after: Duration::from_millis(250),
            // New with chat's retries, a second doubling to a
            // minute.
            chat_again_first: Duration::from_secs(1),
            chat_again_most: Duration::from_secs(60),
            // A re-add held back a minute, doubling to an hour.
            chat_hold_first: Duration::from_secs(60),
            chat_hold_most: Duration::from_secs(60 * 60),
            // A login shell asked again, ten seconds doubling to an hour.
            setup_again_first: Duration::from_secs(10),
            setup_again_most: Duration::from_secs(60 * 60),
        };
        assert_eq!(Table::REAL, before);
    }
}
