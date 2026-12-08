//! The status records' tests: reports, turns, writers and the bounds on
//! records and their words, and records surviving being saved.

use super::*;

fn report(state: ReportState, id: &str) -> Report {
    Report {
        state,
        kind: None,
        id: id.into(),
        app: "cargo".into(),
        title: String::new(),
        msg: String::new(),
        progress: None,
    }
}

/// Reports with nothing known of the foreground, at second 100.
fn apply(r: &mut Records, report: &Report) -> bool {
    r.report(report, 100, Foreground::Unknown, |_| true)
}

/// Every process still runs.
fn all_run(_: Writer) -> bool {
    true
}

#[test]
fn after_a_crash_its_turns_count_on_from_those_written_and_never_go_back() {
    let mut r = Records::default();
    r.count_on_from(3);
    assert_eq!(r.status(false).turn, 3);
    apply(&mut r, &report(ReportState::Working, ""));
    apply(&mut r, &report(ReportState::Done, ""));
    assert_eq!(r.status(false).turn, 4, "the next turn after those counted");
    r.count_on_from(2);
    assert_eq!(r.status(false).turn, 4, "never fewer");
}

#[test]
fn a_turn_ends_each_time_the_own_state_leaves_working() {
    let mut r = Records::default();
    assert!(apply(&mut r, &report(ReportState::Idle, "")));
    assert!(apply(&mut r, &report(ReportState::Working, "")));
    assert_eq!(r.status(true).turn, 0);
    assert!(apply(&mut r, &report(ReportState::Done, "")));
    assert_eq!(r.status(true).turn, 1);
    apply(&mut r, &report(ReportState::Working, ""));
    apply(&mut r, &report(ReportState::Blocked, ""));
    assert_eq!(r.status(true).turn, 2);
    // A sub-task's work is no turn of the program's.
    apply(&mut r, &report(ReportState::Working, "build"));
    apply(&mut r, &report(ReportState::Done, "build"));
    assert_eq!(r.status(true).turn, 2);
}

#[test]
fn the_same_report_again_changes_nothing() {
    let mut r = Records::default();
    assert!(apply(&mut r, &report(ReportState::Working, "")));
    assert!(!apply(&mut r, &report(ReportState::Working, "")));
    // Nor does a sub-task's, for the program's own status.
    assert!(!apply(&mut r, &report(ReportState::Blocked, "test")));
    // Nor its words: they change only what the listing says.
    let worded = Report { title: "Tests".into(), progress: Some(3), ..report(ReportState::Working, "") };
    assert!(!apply(&mut r, &worded));
    assert_eq!(r.info().and_then(|i| i.title), Some("Tests".into()));
}

#[test]
fn a_blocked_program_says_what_it_needs_and_others_dont() {
    let mut r = Records::default();
    let blocked = Report { kind: Some(BlockedKind::Permission), ..report(ReportState::Blocked, "") };
    apply(&mut r, &blocked);
    let s = r.status(true);
    assert_eq!(
        (s.state, s.needs, s.app.as_deref()),
        (Some(AgentState::Blocked), Some(AgentNeeds::Permission), Some("cargo"))
    );
    apply(&mut r, &Report { kind: Some(BlockedKind::Permission), ..report(ReportState::Done, "") });
    assert_eq!(r.status(true).needs, None);
}

#[test]
fn clear_removes_a_record_and_those_beneath_it() {
    let mut r = Records::default();
    for id in ["", "build", "build/test", "builder", "deploy"] {
        apply(&mut r, &report(ReportState::Working, id));
    }
    assert!(!apply(&mut r, &report(ReportState::Clear, "build")));
    let ids: Vec<_> = r.saved().records.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, ["", "builder", "deploy"]);
    // An empty id clears them all, the program's own too: a turn ends.
    assert!(apply(&mut r, &report(ReportState::Clear, "")));
    assert!(r.saved().records.is_empty());
    assert_eq!(r.status(false), AgentStatus { state: None, needs: None, app: None, turn: 1, live: false });
    assert_eq!(r.info(), None);
}

#[test]
fn past_the_limit_the_record_updated_longest_ago_goes() {
    let mut r = Records::default();
    apply(&mut r, &report(ReportState::Working, ""));
    for n in 1..MAX_RECORDS {
        apply(&mut r, &report(ReportState::Working, &format!("t{n}")));
    }
    // The program's own is updated again, so `t1` is now the oldest.
    apply(&mut r, &report(ReportState::Blocked, ""));
    apply(&mut r, &report(ReportState::Working, "one more"));
    let ids: Vec<_> = r.saved().records.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), MAX_RECORDS);
    assert!(!ids.contains(&"t1".to_string()) && ids.contains(&String::new()));
}

#[test]
fn records_turns_words_when_it_began_and_its_writer_survive_being_saved() {
    let mut r = Records::default();
    let writer = Writer { pid: 4242, started: Some(7) };
    r.report(&report(ReportState::Working, ""), 50, Foreground::Other(writer), all_run);
    r.report(&Report { title: "Tests".into(), ..report(ReportState::Done, "") }, 60, Foreground::Unknown, all_run);
    r.report(&report(ReportState::Working, "sub"), 70, Foreground::Unknown, all_run);
    let back = Records::restored(r.saved());
    assert_eq!(back.status(false), r.status(false));
    assert_eq!(back.info(), r.info());
    assert_eq!(back.info().map(|i| (i.since, i.title)), Some((60, Some("Tests".into()))));
    assert_eq!(back.writer(), Some(writer));
    assert_eq!(back.saved(), r.saved());
    // And the turn it was last asked at.
    r.asked();
    let back = Records::restored(r.saved());
    assert_eq!(back.info().and_then(|i| i.asked_at), Some(1));
}

/// Being asked notes the turns so far; the turn owed is
/// the next to end, and the listing says when it was asked only while
/// the program reports.
#[test]
fn being_asked_notes_the_turn_so_far() {
    let mut r = Records::default();
    assert!(!r.asked(), "nothing listed for a program that doesn't report");
    apply(&mut r, &report(ReportState::Idle, ""));
    assert_eq!(r.info().and_then(|i| i.asked_at), Some(0));
    apply(&mut r, &report(ReportState::Working, ""));
    apply(&mut r, &report(ReportState::Done, ""));
    assert_eq!(r.info().map(|i| (i.turn, i.asked_at)), Some((1, Some(0))), "the turn owed has ended");
    assert!(r.asked());
    assert!(!r.asked(), "asked again before another turn: no change");
    assert_eq!(r.info().and_then(|i| i.asked_at), Some(1));
    // Blocked when asked: only a move since is news.
    apply(&mut r, &report(ReportState::Blocked, ""));
    assert!(r.asked());
    assert_eq!(r.info().map(|i| i.moved_since_asked), Some(false));
    apply(&mut r, &report(ReportState::Blocked, ""));
    assert_eq!(r.info().map(|i| i.moved_since_asked), Some(false), "the same state again isn't a move");
    apply(&mut r, &report(ReportState::Working, ""));
    assert_eq!(r.info().map(|i| i.moved_since_asked), Some(true));
}

#[test]
fn the_program_ending_clears_its_records() {
    let mut r = Records::default();
    apply(&mut r, &report(ReportState::Working, ""));
    assert!(r.reports());
    assert!(r.clear(100));
    assert!(!r.reports());
    assert!(!r.clear(100));
}

/// How long the own state has held is counted from when
/// that state began, not from the last report of it.
#[test]
fn its_state_holds_from_when_it_began_whatever_else_the_reports_change() {
    let mut r = Records::default();
    r.report(&report(ReportState::Working, ""), 10, Foreground::Unknown, all_run);
    r.report(&Report { progress: Some(30), ..report(ReportState::Working, "") }, 15, Foreground::Unknown, all_run);
    r.report(&report(ReportState::Working, "sub"), 18, Foreground::Unknown, all_run);
    assert_eq!(r.info().map(|i| (i.since, i.progress)), Some((10, Some(30))));
    r.report(&report(ReportState::Blocked, ""), 20, Foreground::Unknown, all_run);
    assert_eq!(r.info().map(|i| i.since), Some(20));
    assert_eq!(held(20, 95), 75);
    assert_eq!(held(20, 5), 0, "a clock that went back says nothing has held");
}

/// The program's own words are kept, bounded and without
/// control characters; a sub-task's never are.
#[test]
fn the_programs_own_words_are_kept_bounded_and_a_sub_tasks_never() {
    let mut r = Records::default();
    let long = "x".repeat(MAX_AGENT_MSG + 40);
    let own = Report {
        title: "Fix\u{7} the login\u{202e} bug".into(),
        msg: long,
        progress: Some(101),
        ..report(ReportState::Blocked, "")
    };
    r.report(&own, 1, Foreground::Unknown, all_run);
    let info = r.info().unwrap();
    assert_eq!(info.title.as_deref(), Some("Fix the login bug"));
    let msg = info.msg.unwrap();
    assert_eq!(msg.chars().count(), MAX_AGENT_MSG);
    assert!(msg.ends_with(yori_proto::AGENT_TEXT_CUT));
    assert_eq!(info.progress, None, "past 100 is no progress");
    let sub = Report { title: "Sub".into(), msg: "words".into(), progress: Some(5), ..report(ReportState::Done, "a") };
    r.report(&sub, 2, Foreground::Unknown, all_run);
    let saved = r.saved();
    let (_, kept) = saved.records.iter().find(|(id, _)| id == "a").unwrap();
    assert_eq!((&kept.title, &kept.msg, kept.progress), (&None, &None, None));
}

/// The program that last wrote the own record is its
/// writer: another program leading the foreground, or none for the
/// terminal's own; a foreground that can't be told leaves it, and a
/// sub-task's report is no writing of the own record.
#[test]
fn the_writer_is_the_foreground_program_that_last_wrote_the_own_record() {
    let mut r = Records::default();
    let tool = Writer { pid: 300, started: Some(1) };
    r.report(&report(ReportState::Working, ""), 1, Foreground::Own, all_run);
    assert_eq!(r.writer(), None, "the shell's own");
    r.report(&report(ReportState::Working, ""), 2, Foreground::Other(tool), all_run);
    assert_eq!(r.writer(), Some(tool));
    r.report(&report(ReportState::Done, ""), 3, Foreground::Unknown, all_run);
    r.report(&report(ReportState::Done, "sub"), 3, Foreground::Other(Writer { pid: 9, started: None }), all_run);
    assert_eq!(r.writer(), Some(tool), "a sub-task's report is no writer of the own record");
    // The shell writes it next (the tool stopped, still there): it is
    // the shell's, and stays when the tool ends.
    r.report(&report(ReportState::Idle, ""), 4, Foreground::Own, all_run);
    assert_eq!(r.writer(), None);
    assert!(!r.writer_gone(5, |_| false));
    assert!(r.reports());
    r.report(&report(ReportState::Working, ""), 6, Foreground::Other(tool), all_run);
    r.report(&report(ReportState::Clear, ""), 7, Foreground::Unknown, all_run);
    assert_eq!(r.writer(), None, "no records, no writer");
    r.report(&report(ReportState::Working, ""), 8, Foreground::Other(tool), all_run);
    r.clear(9);
    assert_eq!(r.writer(), None);
}

/// Once the writer has gone, every record goes with it;
/// a report read after it went, with no other program in the
/// foreground, was its last and goes too; a new program's report
/// starts afresh, the gone one's sub-tasks gone with it.
#[test]
fn records_go_with_their_writer_however_late_its_last_report_is_read() {
    let tool = Writer { pid: 300, started: Some(1) };
    let next = Writer { pid: 400, started: Some(2) };
    let gone = |w: Writer| w != tool;
    let mut r = Records::default();
    r.report(&report(ReportState::Working, ""), 1, Foreground::Other(tool), all_run);
    r.report(&report(ReportState::Working, "build"), 1, Foreground::Unknown, all_run);
    assert!(!r.writer_gone(2, all_run), "it still runs");
    assert!(r.writer_gone(2, gone));
    assert!(r.is_empty() && r.writer().is_none());
    // Its last report read after it went, the shell back in front.
    let mut r = Records::default();
    r.report(&report(ReportState::Working, ""), 1, Foreground::Other(tool), all_run);
    assert!(r.report(&report(ReportState::Done, ""), 2, Foreground::Own, gone));
    assert!(r.is_empty() && !r.reports());
    assert_eq!(r.status(true).turn, 1, "its turn still counted");
    // Another program reports once it went: its own, from scratch.
    let mut r = Records::default();
    r.report(&report(ReportState::Working, ""), 1, Foreground::Other(tool), all_run);
    r.report(&report(ReportState::Working, "build"), 1, Foreground::Unknown, all_run);
    r.report(&report(ReportState::Idle, ""), 2, Foreground::Other(next), gone);
    assert_eq!(r.writer(), Some(next));
    let ids: Vec<_> = r.saved().records.into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, [""], "the gone one's sub-task went with it");
}
