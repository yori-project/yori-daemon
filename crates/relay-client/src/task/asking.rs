//! What the reader does of the relay's answering: it sends the `Ping`s
//! [`super::super::answering`] asks for, and tells the holder when the relay
//! isn't answering.

use super::super::Event;
use super::super::Shared;
use super::super::answering::Due;
use tokio::sync::mpsc;
use tokio::time::Instant;
use yori_relay_protocol::frame::ToRelay;

/// Send the relay a `Ping` now, noting when it went.
pub(super) fn ping_now(shared: &Shared) {
    shared.sender().control(ToRelay::Ping);
    shared.answering.lock().unwrap().pinged(Instant::now());
}

/// Once something is due of the relay's answering; never, while nothing
/// is. Looked at again each time the reader goes round. A word due while
/// a take-over is under way waits for it to end, however it ends, and is
/// looked at again then.
pub(super) async fn answering_due(shared: &Shared) {
    let due = shared.answering.lock().unwrap().due();
    let Some((at, due)) = due else { return std::future::pending().await };
    tokio::time::sleep_until(at).await;
    if due == Due::Unanswered && shared.taking_over() {
        drop(shared.taking_over.lock().await);
    }
}

/// Do what is due of the relay's answering: ask it with a `Ping`, or
/// tell the holder it isn't answering. `false`: the holder is gone.
pub(super) async fn answers(shared: &Shared, events: &mpsc::Sender<Event>) -> bool {
    let due = shared.answering.lock().unwrap().act(Instant::now(), shared.taking_over());
    match due {
        Some(Due::Ask) => ping_now(shared),
        Some(Due::Unanswered) => return events.send(Event::Unanswered).await.is_ok(),
        None => {}
    }
    true
}
