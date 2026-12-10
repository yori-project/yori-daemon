//! Major 1 carries every message a client or a daemon of this release
//! says, and every change an event tells: the only ones it leaves out are
//! said in legacy alone, to and by 0.1.1, and named here with why.

use crate::m1::areas;
use crate::{Change, ClientMsg, ServerMsg};
use yori_golden::{samples, variant_names};

/// The requests said only in legacy: the hand-over in 0.1.1's words,
/// which every daemon of the versioning flow refuses, and which client a
/// connection is, which no client of 0.1.1 sends. Each stays in Yori's own
/// messages so that legacy's numbers after it don't move.
const LEGACY_ONLY_REQUESTS: [&str; 3] = ["LegacyHandover", "LegacyHandoverInPlace", "Instance"];

/// The messages to a client said only in legacy, never sent by a daemon of
/// 0.1.1 or later: an invite's end in the daemon's words (`InviteOver`
/// says it as a value), and a terminal taken private told on its channel
/// (the change `TakenPrivate` tells it). Kept for legacy's numbers too.
const LEGACY_ONLY_TO_CLIENTS: [&str; 2] = ["InviteEnded", "TakenPrivate"];

/// A session's history, its requests and answers and its news, which the
/// history area carries: listed until it is registered, and the test
/// below fails once it is, so this goes then.
const HISTORY_REQUESTS: [&str; 2] = ["SessionHistory", "SessionsEnded"];
const HISTORY_TO_CLIENTS: [&str; 3] = ["SessionHistory", "SessionsEnded", "HistoryAdded"];

#[test]
fn every_request_and_every_message_to_a_client_is_carried_but_legacys_own() {
    let (requests, to_clients) = areas::carried();
    let left_out = |all: &'static [&'static str], carried: &[&str]| -> Vec<&'static str> {
        let mut left: Vec<&str> = all.iter().copied().filter(|name| !carried.contains(name)).collect();
        left.sort_unstable();
        left
    };
    let mut legacy_requests = [&LEGACY_ONLY_REQUESTS[..], &HISTORY_REQUESTS].concat();
    legacy_requests.sort_unstable();
    let mut legacy_to_clients = [&LEGACY_ONLY_TO_CLIENTS[..], &HISTORY_TO_CLIENTS].concat();
    legacy_to_clients.sort_unstable();
    assert_eq!(left_out(variant_names::<ClientMsg>(), &requests), legacy_requests);
    assert_eq!(left_out(variant_names::<ServerMsg>(), &to_clients), legacy_to_clients);
}

#[test]
fn every_change_an_event_tells_is_carried() {
    for change in samples::<Change>() {
        assert!(areas::wire_change(&change).is_some(), "{change:?}");
    }
}
