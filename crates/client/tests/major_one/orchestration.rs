//! What an agent asks through the client in major 1: which terminal it
//! runs in (none, outside every terminal), a helper refused from there,
//! and text typed into a terminal and its screen read back.

use super::{in_major_one, start};
use crate::support::{Machine, within};
use yori_client::orchestrate::{Refusal, Run};

#[tokio::test]
async fn a_client_in_major_one_outside_every_terminal_is_told_so_and_starts_no_helper() {
    let m = Machine::new();
    let one = in_major_one(&m, "alice").await;
    assert_eq!(within("which terminal", one.caller()).await.expect("answered"), None);
    let run = Run { name: None, command: vec!["/bin/cat".into()], folder: None, outlive: false };
    let ran = within("starting a helper", one.run(run)).await.expect("answered");
    assert!(matches!(ran, Err(Refusal::NotInTerminal)), "{ran:?}");
}

#[tokio::test]
async fn a_client_in_major_one_types_into_a_terminal_and_reads_its_screen() {
    let m = Machine::new();
    let one = in_major_one(&m, "alice").await;
    let started = start(&one, &["/bin/cat"]).await;
    let terminal = started.terminal.as_str();
    let sent = within("typing", one.send(terminal, "typed in major 1".into(), true)).await.expect("answered");
    assert_eq!(sent, Ok(()));
    let shows = async {
        loop {
            let screen = one.read(terminal, 0).await.expect("answered").expect("read");
            if screen.lines.iter().any(|line| line.contains("typed in major 1")) {
                return screen;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    let screen = within("the screen to show it", shows).await;
    assert_eq!((screen.cols, screen.rows), (80, 24));
    let nowhere = within("reading nowhere", one.read("nowhere/1", 0)).await.expect("answered");
    assert!(matches!(nowhere, Err(Refusal::NotFound)), "{nowhere:?}");
}
