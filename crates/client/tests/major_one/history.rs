//! Histories through the client in major 1: a session's, read in pages
//! and heard entry by entry as a legacy client reads and hears it, and a
//! session removed listed with its history kept; and a terminal's, from
//! before a pane attached, scrolled back to.

use super::{SIZE, in_major_one, start};
use crate::support::{Machine, Pane, Seen, find, until_listed, within};
use yori_client::{Event, Happened, HistoryNews, Started, TerminalState};

#[tokio::test]
async fn a_sessions_history_in_major_one_is_the_one_a_legacy_client_reads_and_hears() {
    let m = Machine::new();
    let legacy = m.connect_as_0_1_1("alice").await;
    let one = in_major_one(&m, "alice").await;
    let mut news = one.history_news();
    let started = start(&one, &["/bin/cat"]).await;
    let page = within("the history", one.session_history(&started.session, None, 500)).await.unwrap();
    assert!(!page.more);
    assert!(matches!(page.entries[0].what, Happened::TerminalStarted { .. }), "{page:?}");
    let in_legacy = within("in legacy", legacy.session_history(&started.session, None, 500)).await.unwrap();
    assert_eq!(page, in_legacy);
    // Told as they were recorded, for this session.
    for want in &page.entries {
        let Some(HistoryNews::Entry { session, entry }) = within("news", news.next()).await else {
            panic!("no news of {want:?}")
        };
        assert_eq!((&session, &*entry), (&started.session, want));
    }
    let older = within("older", one.session_history(&started.session, Some(2), 500)).await.unwrap();
    assert_eq!(older.entries, page.entries[..1]);

    // Removed, its history is kept: listed as ended, read by its id.
    within("ending", one.end(&started.terminal)).await.expect("ended");
    let mut list = one.sessions().await.unwrap();
    let exited = |s: &[yori_client::Session]| {
        find(s, &started.terminal).is_some_and(|t| matches!(t.state, TerminalState::Exited { .. }))
    };
    until_listed(&mut list, "the terminal to be listed exited", exited).await;
    within("removing", one.remove(&started.terminal)).await.expect("removed");
    until_news(&mut news, |what| *what == Happened::SessionEnded).await;
    let sessions = within("the sessions ended", one.ended_sessions()).await.unwrap();
    let [gone] = sessions.as_slice() else { panic!("{sessions:?}") };
    let kept = within("its history", one.session_history(&gone.id, None, 500)).await.unwrap();
    assert_eq!(kept.entries.len() as u64, gone.entries);
    assert_eq!(kept.entries.last().map(|e| &e.what), Some(&Happened::SessionEnded));
    assert_eq!(within("ended in legacy", legacy.ended_sessions()).await.unwrap(), sessions);
}

/// Until `news` tells an entry `wanted` holds of.
async fn until_news(news: &mut yori_client::HistoryNewsList, wanted: impl Fn(&Happened) -> bool) {
    let told = async {
        loop {
            match news.next().await.expect("the client is up") {
                HistoryNews::Entry { entry, .. } if wanted(&entry.what) => return,
                _ => {}
            }
        }
    };
    within("news of it", told).await;
}

#[tokio::test]
async fn a_pane_attached_with_history_in_major_one_scrolls_back_to_what_was_printed_before() {
    let m = Machine::new();
    let one = in_major_one(&m, "alice").await;
    let script = "i=1; while [ $i -le 200 ]; do echo line-$i; i=$((i+1)); done; echo printed; exec cat";
    let started: Started = start(&one, &["/bin/sh", "-c", script]).await;
    let mut first = Pane::new(within("attaching", one.attach(&started.terminal, SIZE)).await.unwrap(), SIZE);
    first.until_shows("printed").await;

    let desk = in_major_one(&m, "desk").await;
    let attachment = within("attaching", desk.attach_with_history(&started.terminal, SIZE)).await.unwrap();
    let mut pane = Pane::new(attachment, SIZE);
    pane.until("the redraw after the history", |e| matches!(e, Event::Redraw(_))).await;
    // The size, then the history, then the redraw onto the same screen.
    assert_eq!(pane.seen.first(), Some(&Seen::Other(Event::Size { cols: 80, rows: 24 })), "{}", pane.state());
    let last = pane.seen.iter().rposition(|s| *s == Seen::History).expect("history came");
    assert_eq!(pane.seen.get(last + 1), Some(&Seen::Redraw), "{}", pane.state());
    assert!(pane.seen[1..=last].iter().all(|s| *s == Seen::History), "{}", pane.state());
    let scrollback = pane.screen.scrollback();
    assert!(scrollback.iter().any(|r| r == "line-1"), "{scrollback:?}");
    assert!(pane.screen.text().contains("printed"), "{}", pane.state());
}
