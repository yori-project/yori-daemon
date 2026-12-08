//! An attachment whose connection ended attaching again on the next one.

use super::*;

/// What the app asked while its terminal was being attached again is told
/// to the new channel at once: where its person looks, and the latest size
/// when it isn't what the attach asked for.
#[tokio::test]
async fn a_size_and_a_look_asked_while_attaching_again_are_told_to_the_new_channel() {
    let all: Vec<String> = proto::CAPABILITIES.iter().map(|c| c.to_string()).collect();
    let (core, mut d) = connected_saying(all.clone()).await;
    let opened = attached(&core, &mut d).await;
    drop(d);
    let (established, mut d) = dial(&core, Some(all)).await;
    established.unwrap();
    let (0, ClientMsg::Attach { id, .. }) = d.next().await else { panic!("not attached again") };
    opened.commands.send(Command::Look(true)).await.unwrap();
    opened.commands.send(Command::Resize(Size::new(100, 30))).await.unwrap();
    let attached = ServerMsg::Attached {
        id,
        terminal: "api/1".into(),
        cols: 80,
        rows: 24,
        screen: Bytes::from_static(b"$ "),
        terminal_id: None,
    };
    d.send(TERMINAL, &attached).await;
    let told = terminal_messages(&mut d, |got| got.len() == 2);
    let sent = tokio::time::timeout(Duration::from_secs(10), told).await.expect("nothing told the new channel");
    assert!(
        matches!(&sent[..], [ClientMsg::Looking { looking: true }, ClientMsg::Resize { cols: 100, rows: 30, .. }]),
        "{sent:?}"
    );
}
