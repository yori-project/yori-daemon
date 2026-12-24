use super::*;
use crate::link::{InputTaken, Speaks};
use yori_proto::agent_handover::{Fingerprint, ReviewedBrief};
use yori_proto::holder::checked::HandoverOrigin;

const TERMINAL: u64 = 5;
const CALLER: u64 = 9;

#[test]
fn pending_ordinary_input_refuses_checked_paste_without_enqueuing_it() {
    let (link, mut outbox) = Link::to_outbox(Speaks::One);
    assert_eq!(link.input(TERMINAL, CALLER, b"ordinary"), InputTaken::Sent);
    assert!(matches!(outbox.try_recv().unwrap(), ToHolder::Input { .. }));
    assert!(matches!(link.checked_paste(paste(1)), Err(Refusal::InputUnavailable)));
    assert!(outbox.try_recv().is_err());
    assert_eq!(link.input_waiting(TERMINAL), 8);
    link.wrote(TERMINAL, 8);
    assert!(link.checked_paste(paste(2)).is_ok());
    assert!(matches!(outbox.try_recv().unwrap(), ToHolder::CheckedPaste(request) if request.request == 2));
}

#[test]
fn incomplete_or_open_ordinary_paste_blocks_checked_input_after_acknowledgement() {
    for bytes in [&b"\x1b[20"[..], &b"\x1b[201"[..], &b"\x1b[200~"[..], &b"\x1b[200~text\x1b[201"[..]] {
        let (link, mut outbox) = Link::to_outbox(Speaks::One);
        assert_eq!(link.input(TERMINAL, CALLER, bytes), InputTaken::Sent);
        assert!(matches!(outbox.try_recv().unwrap(), ToHolder::Input { .. }));
        link.wrote(TERMINAL, bytes.len() as u64);
        assert_eq!(link.input_waiting(TERMINAL), 0);
        assert!(matches!(link.checked_paste(paste(1)), Err(Refusal::InputUnavailable)));
        assert!(outbox.try_recv().is_err());
    }
    let (link, mut outbox) = Link::to_outbox(Speaks::One);
    let bytes = b"\x1b[200~ordinary\x1b[201~";
    assert_eq!(link.input(TERMINAL, CALLER, bytes), InputTaken::Sent);
    assert!(matches!(outbox.try_recv().unwrap(), ToHolder::Input { .. }));
    link.wrote(TERMINAL, bytes.len() as u64);
    assert!(link.checked_paste(paste(1)).is_ok());
}

#[test]
fn checked_reservation_refuses_racing_keys_explicitly_without_paying_ordinary_credit() {
    let (link, mut outbox) = Link::to_outbox(Speaks::One);
    let other_terminal = TERMINAL + 1;
    assert_eq!(link.input(other_terminal, CALLER, b"unrelated keys"), InputTaken::Sent);
    assert!(matches!(outbox.try_recv().unwrap(), ToHolder::Input { .. }));
    let ordinary_waiting = link.input_waiting(other_terminal);
    let mut answer = link.checked_paste(paste(1)).unwrap();
    assert!(matches!(outbox.try_recv().unwrap(), ToHolder::CheckedPaste(_)));
    assert_eq!(link.input(TERMINAL, CALLER, b"racing keys"), InputTaken::RefusedOnce);
    assert_eq!(link.input(TERMINAL, CALLER, b"more keys"), InputTaken::RefusedOnce);
    assert!(matches!(link.checked_paste(paste(2)), Err(Refusal::InputUnavailable)));
    assert!(outbox.try_recv().is_err());
    link.checked_pasted(1, PasteResult::Complete { bytes_written: 4 });
    assert_eq!(answer.try_recv().unwrap(), PasteResult::Complete { bytes_written: 4 });
    assert_eq!(link.input_waiting(other_terminal), ordinary_waiting);
    assert_eq!(link.input_waiting(TERMINAL), 0);
    assert_eq!(link.input(TERMINAL, CALLER, b"deliberate keys"), InputTaken::Sent);
    assert!(matches!(outbox.try_recv().unwrap(), ToHolder::Input { bytes, .. } if bytes == b"deliberate keys"));
}

#[test]
fn cancellation_keeps_the_reservation_until_a_matching_receipt() {
    let (link, mut outbox) = Link::to_outbox(Speaks::One);
    let mut answer = link.checked_paste(paste(1)).unwrap();
    assert!(matches!(outbox.try_recv().unwrap(), ToHolder::CheckedPaste(_)));
    link.cancel_checked_paste(1, CALLER);
    assert_eq!(outbox.try_recv().unwrap(), ToHolder::CancelCheckedPaste { request: 1, caller: CALLER });
    assert_eq!(link.input(TERMINAL, CALLER, b"still reserved"), InputTaken::RefusedOnce);
    link.checked_pasted(2, PasteResult::Complete { bytes_written: 4 });
    assert_eq!(answer.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    assert_eq!(link.input(TERMINAL, CALLER, b"wrong receipt"), InputTaken::RefusedOnce);
    let result = PasteResult::Incomplete { bytes_written: Some(2) };
    link.checked_pasted(1, result.clone());
    assert_eq!(answer.try_recv().unwrap(), result);
    link.cancel_checked_paste(1, CALLER);
    assert!(outbox.try_recv().is_err());
    assert_eq!(link.input(TERMINAL, CALLER, b"after receipt"), InputTaken::Sent);
}

#[test]
fn holder_loss_drops_the_answer_and_never_preserves_checked_text_for_reconnection() {
    let (link, mut outbox) = Link::to_outbox(Speaks::One);
    let mut answer = link.checked_paste(paste(1)).unwrap();
    assert!(matches!(outbox.try_recv().unwrap(), ToHolder::CheckedPaste(_)));
    assert!(link.gone().is_empty());
    assert_eq!(answer.try_recv(), Err(oneshot::error::TryRecvError::Closed));
    assert!(link.take_held(TERMINAL).is_none());
    assert!(matches!(link.checked_paste(paste(2)), Err(Refusal::TargetUnavailable)));
    link.cancel_checked_paste(1, CALLER);
    assert!(outbox.try_recv().is_err());
}

#[test]
fn failed_queue_admission_leaves_no_checked_reservation() {
    let (link, outbox) = Link::to_outbox(Speaks::One);
    drop(outbox);
    assert!(matches!(link.checked_paste(paste(1)), Err(Refusal::TargetUnavailable)));
    assert!(link.inner.lock().unwrap().checked_pastes.is_empty());
}

fn paste(request: u64) -> CheckedPaste {
    CheckedPaste {
        request,
        terminal: TERMINAL,
        origin: HandoverOrigin { caller: CALLER, source: Fingerprint::read(&[1; 32]).unwrap() },
        launch: Fingerprint::read(&[2; 32]).unwrap(),
        observed_output: 0,
        brief: ReviewedBrief::new("task".into()).unwrap(),
    }
}
