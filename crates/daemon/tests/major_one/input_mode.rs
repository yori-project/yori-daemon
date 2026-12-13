//! A terminal's PTY line-discipline input mode (`termios` `ICANON` and `ECHO`),
//! reported by the holder through the daemon to clients that list `input-mode`,
//! and withheld from clients that do not.

use super::{Grant, LetIn, One, Scratch, daemon_in};
use bytes::Bytes;
use yori_proto::{ClientMsg, InputMode, ServerMsg, capability};

async fn attach(client: &mut One, terminal: &str) -> u16 {
    client.send(0, &ClientMsg::Attach { id: 0, terminal: terminal.into(), cols: 80, rows: 24 }).await;
    loop {
        if let (channel, ServerMsg::Attached { .. }) = client.told().await {
            return channel;
        }
    }
}

async fn wait_for_mode(client: &mut One, channel: u16, expected: InputMode) {
    client.until_on(channel, |msg| matches!(msg, ServerMsg::InputMode(m) if *m == expected)).await;
}

#[tokio::test]
async fn pty_input_mode_tracks_line_echo_no_echo_and_raw_transitions() {
    let home = Scratch::new();
    let daemon = daemon_in(&home).await;
    let mut with_cap = One::let_in_listing(
        &daemon,
        LetIn::Granted(Grant::Machine),
        1 << 20,
        &[capability::SESSIONS, capability::INPUT_MODE],
    )
    .await;
    let mut without_cap = One::owner(&daemon).await;

    let ServerMsg::Created { terminal, .. } = with_cap
        .ask(|id| ClientMsg::Create {
            id,
            name: Some("mode".into()),
            command: Some(vec!["/bin/sh".into()]),
            cwd: None,
            cols: 80,
            rows: 24,
            keep: None,
            conversation: None,
        })
        .await
    else {
        panic!("not created");
    };

    let ch = attach(&mut with_cap, &terminal).await;
    let ch_old = attach(&mut without_cap, &terminal).await;

    // `/bin/sh` starts in canonical mode with echo on.
    wait_for_mode(&mut with_cap, ch, InputMode::LineEcho).await;

    // `stty -echo` enters canonical no-echo mode (e.g. password prompt).
    with_cap.send(ch, &ClientMsg::Input(Bytes::from_static(b"stty -echo; echo READY_NOECHO\n"))).await;
    wait_for_mode(&mut with_cap, ch, InputMode::NoEcho).await;

    // `stty -icanon -echo` enters raw mode (modern shells, editors, TUIs).
    with_cap.send(ch, &ClientMsg::Input(Bytes::from_static(b"stty -icanon -echo; echo READY_RAW\n"))).await;
    wait_for_mode(&mut with_cap, ch, InputMode::Raw).await;

    // `stty sane` returns to canonical line echo.
    with_cap.send(ch, &ClientMsg::Input(Bytes::from_static(b"stty sane; echo READY_SANE\n"))).await;
    wait_for_mode(&mut with_cap, ch, InputMode::LineEcho).await;

    // The client that did not list `input-mode` receives outputs, never `InputMode`.
    let mut saw_sane = false;
    while !saw_sane {
        let (on, msg) = without_cap.told().await;
        if on == ch_old {
            assert!(!matches!(msg, ServerMsg::InputMode(_)), "client without capability received InputMode");
            if let ServerMsg::Output(b) = msg
                && b.windows(b"READY_SANE".len()).any(|w| w == b"READY_SANE")
            {
                saw_sane = true;
            }
        }
    }
}
