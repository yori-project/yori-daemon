use super::agents::held;
use super::*;

#[test]
fn how_long_reads_as_the_view_shows_it() {
    assert_eq!(held(Duration::from_secs(45)), "45s");
    assert_eq!(held(Duration::from_secs(130)), "2m");
    assert_eq!(held(Duration::from_secs(3 * 3600 + 5)), "3h");
    assert_eq!(held(Duration::from_secs(2 * 86_400)), "2d");
}

#[test]
fn a_refusal_is_exit_1_with_its_value_and_words_bad_usage_exit_2_without_json() {
    let r = refusal(&Refusal::Busy, "api/2", None);
    assert_eq!(r.code, 1);
    assert_eq!(r.json["outcome"], "refused");
    assert_eq!(r.json["why"], "busy");
    assert_eq!(r.json["message"], "someone is typing in api/2: nothing was sent");
    assert_eq!(r.json["address"], "api/2");
    let u = usage("bad");
    assert_eq!((u.code, u.json.is_null()), (2, true));
    let gone = failed(&Error::NoDaemon("x".into()), "api/2");
    assert_eq!((gone.code, gone.json["why"].as_str()), (1, Some("no_daemon")));
}
