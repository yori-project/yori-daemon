//! Hanging up on a connection: a cut-off is never taken back (#231).

use super::*;

#[test]
fn a_connection_cut_off_stays_cut_off_whatever_hangs_up_on_it_after() {
    let cut = || Hangup::CutOff("this machine no longer trusts your key".into());
    let mut now = None;
    assert!(hang_up_as(&mut now, Hangup::Unflushed));
    assert!(hang_up_as(&mut now, cut()), "an unflushed connection then cut off is cut off");
    assert!(!hang_up_as(&mut now, Hangup::Unflushed), "a cut-off taken back");
    assert!(!hang_up_as(&mut now, cut()), "cut off twice");
    assert!(matches!(now, Some(Hangup::CutOff(_))), "{now:?}");
}
