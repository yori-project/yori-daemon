use super::*;
use std::sync::atomic::Ordering;

async fn replace(prompt: &Prompt) {
    let original = ProcessSnapshot::capture(prompt.held.pid).unwrap();
    assert_eq!(prompt.held.ordinary_input(b"replace".to_vec()), OrdinaryInput::Accepted);
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if let Ok(current) = ProcessSnapshot::capture(prompt.held.pid)
            && current.image != original.image
        {
            break;
        }
        assert!(prompt.held.out.lock().unwrap().reaped.is_none(), "stand-in exited instead of replacing its image");
        assert!(Instant::now() < deadline, "stand-in did not finish replacing its image");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let ready = b"REPLACEMENT_READY";
    assert_eq!(prompt.held.ordinary_input(ready.to_vec()), OrdinaryInput::Accepted);
    loop {
        let output = prompt.held.out.lock().unwrap().ring.read_from(0, 4096).1;
        if output.windows(ready.len()).any(|bytes| bytes == ready) {
            break;
        }
        assert!(Instant::now() < deadline, "replacement did not acknowledge its input");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let current = ProcessSnapshot::capture(prompt.held.pid).unwrap();
    assert!(original.recheck().is_err());
    assert_eq!(current.group, original.group);
    assert!(current.image != original.image);
}

#[tokio::test]
async fn replacement_before_binding_never_becomes_the_intended_origin() {
    let (prompt, intended) = Prompt::unbound("replace").await;
    replace(&prompt).await;
    assert!(prompt.held.bind_handover(7, prompt.origin.clone(), &intended).is_err());
    assert!(matches!(
        prompt.held.checked_input(7, prompt.paste("not for replacement"), mpsc::channel(1).0),
        Err(Refusal::TargetUnavailable)
    ));
    prompt.stop().await;
}

#[tokio::test]
async fn same_pid_replacement_after_binding_refuses_before_write() {
    let prompt = Prompt::start("replace").await;
    replace(&prompt).await;
    let (sender, mut replies) = mpsc::channel(1);
    prompt.held.checked_input(7, prompt.paste("not for replacement"), sender).unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(2), replies.recv()).await.unwrap();
    assert!(matches!(
        reply,
        Some(FromHolder::CheckedPasted { result: PasteResult::Refused(Refusal::TargetUnavailable), .. })
    ));
    assert!(!prompt.held.admission.lock().unwrap().attempted());
    prompt.stop().await;
}

#[tokio::test]
async fn claimant_revocation_stops_partial_writer_and_forbids_rebinding_by_request() {
    let prompt = Prompt::start("blocked").await;
    let (sender, mut replies) = mpsc::channel(1);
    prompt.held.checked_input(7, prompt.paste(&"x".repeat(65536)), sender).unwrap();
    prompt.wait_attempted().await;
    prompt.held.admission.lock().unwrap().revoke();
    let reply = tokio::time::timeout(Duration::from_millis(500), replies.recv()).await.unwrap();
    assert!(matches!(reply, Some(FromHolder::CheckedPasted { result: PasteResult::Incomplete { .. }, .. })));
    assert!(matches!(
        prompt.held.checked_input(8, prompt.paste("new claimant"), mpsc::channel(1).0),
        Err(Refusal::TargetUnavailable)
    ));
    prompt.stop().await;
}

#[tokio::test]
async fn client_eof_cancellation_reaches_partial_writer_without_holder_disconnect() {
    use crate::link::{Link, Speaks};
    use crate::request::agent_handover::cancellation::ConnectionPaste;
    use yori_proto::holder::ToHolder;

    let prompt = Prompt::start("blocked").await;
    let (link, mut outbox) = Link::to_outbox(Speaks::One);
    let connection = Arc::new(ConnectionPaste::default());
    let (_flight, _answer) = connection.dispatch(&link, prompt.paste(&"x".repeat(65536))).unwrap();
    let Some(ToHolder::CheckedPaste(paste)) = outbox.recv().await else { panic!("missing checked request") };
    let (sender, mut replies) = mpsc::channel(1);
    prompt.held.checked_input(7, paste, sender).unwrap();
    prompt.wait_attempted().await;
    connection.close();
    let Some(ToHolder::CancelCheckedPaste { request, caller }) = outbox.recv().await else {
        panic!("missing cancellation")
    };
    prompt.held.admission.lock().unwrap().cancel(request, caller);
    let reply = tokio::time::timeout(Duration::from_millis(500), replies.recv()).await.unwrap();
    assert!(matches!(reply, Some(FromHolder::CheckedPasted { result: PasteResult::Incomplete { .. }, .. })));
    assert!(!link.is_cut());
    assert!(matches!(connection.dispatch(&link, prompt.paste("queued after EOF")), Err(Refusal::InputUnavailable)));
    prompt.stop().await;
}

#[tokio::test]
async fn kill_and_forget_revoke_at_dispatch_before_scheduled_signal_or_removal() {
    use yori_proto::holder::ToHolder;
    for request in [ToHolder::Kill { id: 1 }, ToHolder::Forget { id: 1 }] {
        let prompt = Prompt::start("blocked").await;
        let holder = Holder::new("test", "test");
        holder.terminals.lock().unwrap().insert(1, prompt.held.clone());
        let already_ending = crate::TaskGuard::spawn(std::future::pending::<()>());
        *prompt.held.ending.lock().unwrap() = Some(already_ending);
        let (sender, mut replies) = mpsc::channel(4);
        prompt.held.checked_input(7, prompt.paste(&"x".repeat(65536)), sender.clone()).unwrap();
        prompt.wait_attempted().await;
        holder.handle(request, 7, &sender, &mut Default::default(), &Default::default()).await.unwrap();
        let reply = tokio::time::timeout(Duration::from_millis(500), replies.recv()).await.unwrap();
        assert!(matches!(reply, Some(FromHolder::CheckedPasted { result: PasteResult::Incomplete { .. }, .. })));
        assert!(matches!(
            prompt.held.checked_input(7, prompt.paste("after end dispatch"), sender),
            Err(Refusal::TargetUnavailable)
        ));
        prompt.stop().await;
    }
}

#[tokio::test]
async fn observed_offset_does_not_claim_to_cover_mode_bytes_buffered_before_ring() {
    let prompt = Prompt::start("mode-change").await;
    {
        let mut output = prompt.held.out.lock().unwrap();
        output.ring.push(&vec![b'x'; crate::holder::ring::RING_BYTES]);
        output.sent = Some((1, output.ring.start()));
    }
    assert_eq!(prompt.held.ordinary_input(b"mode".to_vec()), OrdinaryInput::Accepted);
    let deadline = Instant::now() + Duration::from_secs(2);
    while prompt.held.held_back.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < deadline, "PTY reader did not pause before ring insertion");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let observed = prompt.held.out.lock().unwrap().ring.end();
    let (sender, mut replies) = mpsc::channel(1);
    prompt.held.checked_input(7, prompt.paste("brief"), sender).unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(2), replies.recv()).await.unwrap();
    assert!(matches!(
        reply,
        Some(FromHolder::CheckedPasted { result: PasteResult::Complete { bytes_written: 5 }, .. })
    ));
    assert_eq!(prompt.held.out.lock().unwrap().ring.end(), observed);
    prompt.release_output();
    assert_eq!(prompt.received(21).await, b"mode\x1b[200~brief\x1b[201~");
    prompt.stop().await;
}

#[tokio::test]
async fn ordinary_input_on_exited_or_busy_terminal_does_not_fail_holder_connection() {
    use yori_proto::holder::ToHolder;
    let prompt = Prompt::start("blocked").await;
    let holder = Holder::new("test", "test");
    holder.terminals.lock().unwrap().insert(1, prompt.held.clone());
    let (sender, mut replies) = mpsc::channel(4);
    prompt.held.checked_input(7, prompt.paste(&"x".repeat(65536)), sender.clone()).unwrap();
    prompt.wait_attempted().await;
    // Ordinary input while a checked paste is active is dropped without erroring the holder connection.
    holder
        .handle(
            ToHolder::Input { id: 1, bytes: b"racing".to_vec() },
            7,
            &sender,
            &mut Default::default(),
            &Default::default(),
        )
        .await
        .unwrap();
    prompt.held.admission.lock().unwrap().cancel(11, 2);
    let _ = tokio::time::timeout(Duration::from_millis(500), replies.recv()).await.unwrap();
    // Shut down the writer thread to simulate an exited terminal, then send ordinary input.
    let _ = prompt.held.input.send(None);
    let deadline = Instant::now() + Duration::from_secs(1);
    while prompt.held.ordinary_input(Vec::new()) != OrdinaryInput::Closed {
        assert!(Instant::now() < deadline, "writer thread did not exit");
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    holder
        .handle(
            ToHolder::Input { id: 1, bytes: b"after-exit".to_vec() },
            7,
            &sender,
            &mut Default::default(),
            &Default::default(),
        )
        .await
        .unwrap();
    prompt.stop().await;
}
