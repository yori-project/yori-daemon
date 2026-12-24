use super::*;
use yori_proto::agent_handover::ReviewedBrief;
use yori_proto::holder::checked::CheckedPaste;

fn fixture() -> (Admission, CheckedPaste) {
    let origin = HandoverOrigin { caller: 9, source: Fingerprint::read(&[1; 32]).unwrap() };
    let launch = Fingerprint::read(&[2; 32]).unwrap();
    let admission = Admission::handover(7, origin.clone(), launch);
    let paste = CheckedPaste {
        request: 3,
        terminal: 5,
        origin,
        launch,
        observed_output: 0,
        brief: ReviewedBrief::new("reviewed text".into()).unwrap(),
    };
    (admission, paste)
}

#[test]
fn queued_and_in_progress_ordinary_input_refuses_checked_admission() {
    let (mut admission, paste) = fixture();
    assert_eq!(admission.ordinary(b"ordinary".to_vec(), |_| true), OrdinaryInput::Accepted);
    assert!(matches!(admission.admit(7, &paste), Err(Refusal::InputUnavailable)));
    admission.ordinary_finished();
    let attempt = admission.admit(7, &paste).unwrap();
    assert_eq!(
        admission.ordinary(b"racing keys".to_vec(), |_| panic!("must not enqueue")),
        OrdinaryInput::BlockedByChecked
    );
    admission.finished(&attempt);
    assert_eq!(admission.ordinary(b"keys".to_vec(), |_| true), OrdinaryInput::Accepted);
    admission.ordinary_finished();
}

#[test]
fn cancellation_before_write_does_not_consume_but_partial_attempt_does() {
    let (mut admission, paste) = fixture();
    let first = admission.admit(7, &paste).unwrap();
    admission.cancel(3, 9);
    assert!(first.cancelled());
    assert_eq!(admission.consume(&first), Err(Refusal::InputUnavailable));
    admission.finished(&first);
    let second = admission.admit(7, &paste).unwrap();
    admission.consume(&second).unwrap();
    admission.cancel(3, 9);
    assert!(second.cancelled());
    admission.finished(&second);
    assert!(matches!(admission.admit(7, &paste), Err(Refusal::AlreadyAttempted)));
}

#[test]
fn ordinary_framing_blocks_checked_input_even_with_zero_pending_writes() {
    for bytes in [&b"\x1b[20"[..], &b"\x1b[201"[..], &b"\x1b[200~"[..]] {
        let (mut admission, paste) = fixture();
        assert_eq!(admission.ordinary(bytes.to_vec(), |_| true), OrdinaryInput::Accepted);
        admission.ordinary_finished();
        assert!(matches!(admission.admit(7, &paste), Err(Refusal::InputUnavailable)));
    }
    let (mut admission, paste) = fixture();
    assert_eq!(admission.ordinary(b"\x1b[200~".to_vec(), |_| false), OrdinaryInput::Closed);
    assert!(admission.admit(7, &paste).is_ok());
}

#[test]
fn wrong_claimant_launch_or_caller_cannot_admit_or_cancel() {
    let (mut admission, mut paste) = fixture();
    assert!(matches!(admission.admit(8, &paste), Err(Refusal::TargetUnavailable)));
    paste.launch = Fingerprint::read(&[3; 32]).unwrap();
    assert!(matches!(admission.admit(7, &paste), Err(Refusal::TargetUnavailable)));
    paste.launch = Fingerprint::read(&[2; 32]).unwrap();
    let attempt = admission.admit(7, &paste).unwrap();
    admission.cancel(3, 10);
    admission.cancel(4, 9);
    assert!(!attempt.cancelled());
    admission.revoke();
    assert!(attempt.cancelled());
    admission.finished(&attempt);
    assert!(matches!(admission.admit(7, &paste), Err(Refusal::TargetUnavailable)));
}

#[test]
fn ordinary_partial_write_poisons_even_accepted_complete_framing() {
    let (mut admission, paste) = fixture();
    assert_eq!(admission.ordinary(b"\x1b[200~ordinary\x1b[201~".to_vec(), |_| true), OrdinaryInput::Accepted);
    admission.ordinary_failed();
    assert!(matches!(admission.admit(7, &paste), Err(Refusal::InputUnavailable)));
    assert_eq!(admission.ordinary(b"later ordinary input".to_vec(), |_| true), OrdinaryInput::Accepted);
    admission.ordinary_finished();
    assert!(matches!(admission.admit(7, &paste), Err(Refusal::InputUnavailable)));
}
