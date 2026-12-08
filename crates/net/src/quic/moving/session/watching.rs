//! What watches over a session: its end as the underlying connection
//! that carries it ends or its stream breaks, and the connections it
//! moved away from, let go of once closed.

use super::Session;
use std::sync::Weak;
use tokio::sync::watch;

/// End the session as the underlying connection that carries it ends:
/// whichever carries it now, followed as it changes, so one it moved to
/// that ends (a stateless reset from a listener that started again) ends
/// it at once, though the one it moved from is still open. A path that
/// dies leaves the connection its idle timeout before it ends, time
/// enough for the end that dialed, which leaves a path that went quiet
/// after `direct_quiet`, to move it to another.
pub(super) async fn watch_over(session: Weak<Session>) {
    let Some(mut changes) = session.upgrade().map(|session| session.subscribe()) else { return };
    loop {
        let conn = changes.borrow_and_update().clone();
        tokio::select! {
            why = conn.closed() => {
                let Some(live) = session.upgrade() else { return };
                if live.conn().stable_id() == conn.stable_id() {
                    return live.end(why, 0, b"");
                }
            }
            changed = changes.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

/// Let go of `left`, an underlying connection `session` moved away from,
/// once it is closed.
pub(super) async fn let_go_once_closed(session: Weak<Session>, left: quinn::Connection) {
    left.closed().await;
    let Some(session) = session.upgrade() else { return };
    session.leaving.lock().unwrap().retain(|leaving| leaving.conn.stable_id() != left.stable_id());
}

/// End the session once its stream breaks, saying why to the other end.
pub(super) async fn end_when_broken(session: Weak<Session>, mut broken: watch::Receiver<Option<String>>) {
    let Ok(why) = broken.wait_for(Option::is_some).await.map(|why| why.clone().unwrap_or_default()) else { return };
    let Some(session) = session.upgrade() else { return };
    let reason = format!("its stream broke: {why}");
    let violation = quinn_proto::TransportError {
        code: quinn::TransportErrorCode::PROTOCOL_VIOLATION,
        frame: None,
        reason: reason.clone(),
    };
    session.end(quinn::ConnectionError::TransportError(violation), crate::quic::BROKEN, reason.as_bytes());
}
