use super::*;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;

/// An empty home of a test's own, removed with it.
struct Home(PathBuf);

impl Home {
    fn new(what: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("yori-usage-id-{what}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join(USAGE_ID_FILE)
    }

    /// The files in it, by name.
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            self.0.read_dir().unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort_unstable();
        names
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A log, and what it was told.
fn log() -> (Log, Arc<Mutex<Vec<String>>>) {
    let said = Arc::new(Mutex::new(Vec::new()));
    let into = said.clone();
    (Log::to(move |line| into.lock().unwrap().push(line.to_string())), said)
}

/// What a daemon just started in `home` tells.
fn asked_afresh(home: &Home, log: &Log) -> Option<UsageId> {
    Kept::default().get_or_make(Some(&home.0), log)
}

#[test]
fn an_id_is_made_once_kept_private_and_read_back() {
    let home = Home::new("kept");
    let (log, said) = log();
    let made = asked_afresh(&home, &log).expect("made");
    assert_eq!(std::fs::metadata(home.file()).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(asked_afresh(&home, &log), Some(made));
    assert_ne!(asked_afresh(&Home::new("another"), &log), Some(made), "another home's is the same");
    assert!(said.lock().unwrap().is_empty());
}

#[test]
fn a_file_of_another_length_is_set_aside_and_a_new_id_is_made() {
    for length in [0, 15, 17, 4096] {
        let home = Home::new("damaged");
        std::fs::write(home.file(), vec![7; length]).unwrap();
        let (log, said) = log();
        let made = asked_afresh(&home, &log).expect("made");
        assert_eq!(asked_afresh(&home, &log), Some(made), "{length} bytes: not kept");
        let names = home.names();
        assert!(names.len() == 2 && names[1].starts_with("usage.id.corrupt-"), "{length} bytes: {names:?}");
        let said = said.lock().unwrap();
        assert!(said.len() == 1 && said[0].contains("damaged"), "{length} bytes: {said:?}");
    }
}

#[test]
fn a_file_that_cant_be_read_is_left_as_it_is_and_said_once() {
    let home = Home::new("link");
    std::os::unix::fs::symlink("elsewhere", home.file()).unwrap();
    let (log, said) = log();
    let kept = Kept::default();
    assert_eq!(kept.get_or_make(Some(&home.0), &log), None);
    assert_eq!(kept.get_or_make(Some(&home.0), &log), None);
    assert_eq!(home.names(), [USAGE_ID_FILE]);
    assert_eq!(said.lock().unwrap().len(), 1);

    // Mended, the next ask makes one.
    std::fs::remove_file(home.file()).unwrap();
    assert!(kept.get_or_make(Some(&home.0), &log).is_some());
}

#[test]
fn an_id_that_cant_be_kept_is_never_told() {
    let (log, said) = log();
    let gone = std::env::temp_dir().join(format!("yori-usage-id-no-such-home-{}", std::process::id()));
    assert_eq!(Kept::default().get_or_make(Some(&gone), &log), None);
    assert_eq!(said.lock().unwrap().len(), 1);
    assert_eq!(Kept::default().get_or_make(None, &log), None, "a daemon with no home");
}
