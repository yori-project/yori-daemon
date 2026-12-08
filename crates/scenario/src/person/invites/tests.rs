//! Tests of reading a key code and the digits to compare off a screen.

use super::*;

#[test]
fn a_code_and_the_digits_to_compare_are_read_off_the_screen() {
    let printed = "key code for pair, as an editor, for 10 minutes, one join:\n\n    otter-lamp-49-river\n\nThey run: yori join otter-lamp-49-river --at studio";
    assert_eq!(code_in(printed).as_deref(), Some("otter-lamp-49-river"));
    let asked = "kai (4f2c…a91e) wants to join pair as an editor: does their screen show 482 · 913? [y/N] ";
    assert_eq!(digits_after(asked, "does their screen show ").as_deref(), Some("482913"));
    assert_eq!(digits_after("does their screen show 48? ", "does their screen show "), None);
    let wrapped = "does their screen show 276 · 10\n6? [y/N]";
    assert_eq!(digits_after(wrapped, "does their screen show ").as_deref(), Some("276106"));
}
