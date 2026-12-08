//! Tests of the command lines programs run with.

use super::*;

#[test]
fn programs_run_with_a_clean_scratch_environment() {
    let argv = Program::Shell.argv(Path::new("/tmp/yori-abc/studio")).unwrap();
    assert_eq!(&argv[..2], ["/bin/sh", "-c"]);
    assert!(argv[2].starts_with("exec /usr/bin/env -i ") && argv[2].contains("YORI_TERMINAL_TOKEN="), "{argv:?}");
    assert!(argv.contains(&"YORI_HOME=/tmp/yori-abc/studio".to_string()), "{argv:?}");
    assert!(argv.contains(&"HOME=/tmp/yori-abc/studio".to_string()), "{argv:?}");
    assert_eq!(argv.last().map(String::as_str), Some("/bin/sh"));
}
