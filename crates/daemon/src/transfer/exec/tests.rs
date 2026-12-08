//! The exec's tests: a request is checked before it runs.

use super::*;

#[test]
fn an_exec_is_checked_before_it_runs() {
    let argv = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert!(check_exec(&argv(&["ls"]), &[], None, None).is_ok());
    assert!(check_exec(&[], &[], None, None).unwrap_err().to_string().contains("empty"));
    assert!(check_exec(&argv(&[""]), &[], None, None).is_err());
    assert!(check_exec(&argv(&["a\0b"]), &[], None, None).is_err());
    assert!(check_exec(&argv(&["ls"]), &[("A=B".into(), "c".into())], None, None).is_err());
    assert!(check_exec(&argv(&["ls"]), &[("".into(), "c".into())], None, None).is_err());
    assert!(check_exec(&argv(&["ls"]), &[], None, Some(0)).unwrap_err().to_string().contains("at least"));
    assert!(check_exec(&argv(&["ls"]), &[], None, Some(MAX_EXEC_TIMEOUT + 1)).is_err());
    assert!(check_exec(&argv(&["ls"]), &[], None, Some(MAX_EXEC_TIMEOUT)).is_ok());
    let big = Bytes::from(vec![0u8; MAX_EXEC_INPUT + 1]);
    assert!(check_exec(&argv(&["cat"]), &[], Some(&big), None).unwrap_err().to_string().contains("input"));
    let long = vec!["x".repeat(MAX_EXEC_ARGS)];
    assert!(check_exec(&long, &[], None, None).unwrap_err().to_string().contains("longer than"));
}
