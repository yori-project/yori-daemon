//! An exec's channel: its output bounded, and closed however it ends.

use super::*;

/// Run `exec` in a task of its own; and its id and channel, once the
/// daemon has started it.
async fn exec_started(
    core: &Arc<Core>,
    d: &mut Daemon,
) -> (tokio::task::JoinHandle<Result<crate::ExecOutput, Error>>, u64) {
    let exec = Exec { argv: vec!["true".into()], cwd: None, env: Vec::new(), stdin: None, timeout: None };
    let running = tokio::spawn({
        let core = core.clone();
        async move { core.exec(exec).await }
    });
    let (0, ClientMsg::Exec { id, .. }) = d.next().await else { panic!("no exec") };
    d.send(7, &ServerMsg::ExecStarted { id }).await;
    (running, id)
}

#[tokio::test]
async fn an_execs_output_is_kept_to_its_bound_whatever_the_daemon_sends_and_says_it_was_cut() {
    let (core, mut d) = connected().await;
    let (running, _) = exec_started(&core, &mut d).await;
    let piece = Bytes::from(vec![b'o'; 256 << 10]);
    for _ in 0..5 {
        d.send(7, &ServerMsg::ExecOutput { stream: Stream::Stdout, bytes: piece.clone() }).await;
    }
    d.send(7, &ServerMsg::ExecOutput { stream: Stream::Stderr, bytes: Bytes::from_static(b"warn\n") }).await;
    let end = ExecEnd { code: Some(0), signal: None, timed_out: false, stdout_cut: false, stderr_cut: false };
    d.send(7, &ServerMsg::ExecEnded(end)).await;
    let out = tokio::time::timeout(Duration::from_secs(10), running).await.unwrap().unwrap().unwrap();
    assert_eq!((out.stdout.len(), out.stdout_cut), (proto::MAX_EXEC_OUTPUT, true));
    assert_eq!((&out.stderr[..], out.stderr_cut), (&b"warn\n"[..], false));
}

#[tokio::test]
async fn an_exec_closed_before_it_ended_is_done_with_nothing_more_sent_or_kept() {
    let (core, mut d) = connected().await;
    let (running, id) = exec_started(&core, &mut d).await;
    d.send(7, &ServerMsg::Closed).await;
    let ended = tokio::time::timeout(Duration::from_secs(10), running).await.unwrap().unwrap();
    assert!(matches!(ended, Err(Error::NotAnswered(_))), "{ended:?}");
    let link = core.current().unwrap();
    assert!(!link.closing.lock().unwrap().contains_key(&format!("exec {id}")), "not left closing");
    // The next thing the client sends is the next exec, not a `Close`.
    let (_next, _) = exec_started(&core, &mut d).await;
}

#[tokio::test]
async fn an_exec_given_up_on_is_closed_even_when_too_much_waits_to_be_sent() {
    let (core, mut d) = connected().await;
    let (running, _) = exec_started(&core, &mut d).await;
    // The daemon stops reading: the client's queue fills up.
    let link = core.current().unwrap();
    let filler = Bytes::from(proto::encode_on(0, &ClientMsg::Credit { bytes: 0 }).unwrap());
    let fill = || {
        let mut queued = 0;
        while link.out_now(filler.clone()).is_ok() {
            queued += 1;
            assert!(queued <= crate::v17::connect::OUT);
        }
    };
    fill();
    // Its writer takes what it can, then waits on the daemon: once its
    // write finds the connection full, the queue fills for good.
    tokio::time::timeout(Duration::from_secs(10), async {
        while !d.client_stalled.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the client's writer never waited on the daemon");
    fill();
    assert!(matches!(link.out_now(filler.clone()), Err(Error::Busy)));
    running.abort();
    let _ = running.await;
    // Reading again, the daemon gets its `Close` after what was queued.
    let closed = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let (7, ClientMsg::Close) = d.next().await {
                break;
            }
        }
    })
    .await;
    assert!(closed.is_ok(), "the exec's channel was never closed");
}
