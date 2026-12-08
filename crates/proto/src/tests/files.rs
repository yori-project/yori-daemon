use super::*;

#[test]
fn a_stamp_reads_back_as_written_and_nothing_else_reads_as_one() {
    let s = stamp();
    assert_eq!(s.to_string(), "120@1730800000.000000123@4242@1730800000.000000456");
    assert_eq!(s.to_string().parse::<Stamp>().unwrap(), s);
    let early = Modified { secs: -5, nanos: 999_999_999 };
    let before_1970 = Stamp { size: 0, modified: early, inode: 0, changed: early };
    assert_eq!(before_1970.to_string().parse::<Stamp>().unwrap(), before_1970);
    for bad in [
        "",
        "120",
        "120@1.2",
        "120@1.2@3",
        "120@1.2@3@",
        "1@1.1000000000@2@3.4",
        "1@1.2@x@3.4",
        "1@1.2@3@4.5@6",
        "-1@1.2@3@4.5",
    ] {
        assert!(bad.parse::<Stamp>().is_err(), "{bad:?}");
    }
    assert_eq!(file().stamp(), s);
}
