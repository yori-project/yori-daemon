use super::*;

const AFTER: Duration = Duration::from_millis(250);

#[test]
fn output_is_looked_at_a_moment_later() {
    let now = Instant::now();
    assert_eq!(next_look(Why::Output, now, None, None, AFTER), now + AFTER);
}

#[test]
fn a_start_is_looked_at_a_moment_later_as_nothing_listens_yet() {
    let now = Instant::now();
    assert_eq!(next_look(Why::Started, now, None, None, AFTER), now + AFTER);
}

#[test]
fn an_end_or_a_takeover_is_looked_at_at_once() {
    let now = Instant::now();
    assert_eq!(next_look(Why::Ended, now, None, None, AFTER), now);
    assert_eq!(next_look(Why::Taken, now, None, None, AFTER), now);
}

#[test]
fn never_sooner_than_the_least_time_after_the_last_look() {
    let last = Instant::now();
    let now = last + Duration::from_millis(100);
    assert_eq!(next_look(Why::Ended, now, Some(last), None, AFTER), last + AFTER);
    let long_after = last + Duration::from_secs(5);
    assert_eq!(next_look(Why::Ended, long_after, Some(last), None, AFTER), long_after);
}

#[test]
fn more_output_never_puts_off_a_look_already_due() {
    let now = Instant::now();
    let due = next_look(Why::Output, now, None, None, AFTER);
    let later = now + Duration::from_millis(200);
    assert_eq!(next_look(Why::Output, later, None, Some(due), AFTER), due);
}

#[test]
fn an_end_brings_a_look_due_forward() {
    let now = Instant::now();
    let due = now + AFTER;
    assert_eq!(next_look(Why::Ended, now, None, Some(due), AFTER), now);
}
