use super::*;

#[test]
fn a_wait_ends_once_stopped_and_every_wait_after() {
    let mut events = NetworkEvents::open().unwrap();
    // The machine's networks may change as this runs: either is right.
    assert!(matches!(events.wait(Some(Duration::ZERO)).unwrap(), Waited::Quiet | Waited::Said(_)));
    let stopper = events.stopper();
    stopper.stop();
    assert_eq!(events.wait(None).unwrap(), Waited::Stopped);
    assert_eq!(events.wait(None).unwrap(), Waited::Stopped, "stopped for good");
}

/// What a socket gives, in turn, then that it would block.
fn giving(mut given: Vec<io::Result<Option<usize>>>) -> impl FnMut(&mut [u8]) -> io::Result<Option<usize>> {
    given.reverse();
    move |_| given.pop().unwrap_or_else(|| Err(io::ErrorKind::WouldBlock.into()))
}

#[test]
fn words_the_system_dropped_only_wake_a_look_and_another_process_s_never_do() {
    let mut read = [0u8; 16];
    let dropped = || Err(io::Error::from_raw_os_error(libc::ENOBUFS));
    let mut said = |given| matches!(drain(giving(given), &mut read).unwrap(), Waited::Said(_));
    assert!(said(vec![dropped()]), "dropped words wake a look");
    assert!(said(vec![Ok(Some(8)), dropped(), Ok(None)]));
    assert!(!said(vec![Ok(None), Ok(None)]), "only another process's");
    assert!(!said(Vec::new()));
    let failed = drain(giving(vec![Err(io::Error::from_raw_os_error(libc::EBADF))]), &mut read);
    assert!(failed.is_err());
}
