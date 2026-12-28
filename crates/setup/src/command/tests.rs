use super::*;
use crate::{Answer, Standing, Wanted, reconcile};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use tempfile::TempDir;

fn env_with_path(dirs: &[&Path]) -> Environment {
    let joined = std::env::join_paths(dirs).unwrap();
    [("PATH".to_string(), joined)].into()
}

fn make_fake_yori(home: &Path) -> PathBuf {
    let bin = home.join(".yori/bin");
    std::fs::create_dir_all(&bin).unwrap();
    let yori = bin.join("yori");
    std::fs::write(&yori, b"#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&yori, std::fs::Permissions::from_mode(0o755)).unwrap();
    yori
}

#[test]
fn links_into_first_writable_home_folder_on_path_and_skips_yori_home_bin() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let yori = make_fake_yori(&home);
    let yori_bin = yori.parent().unwrap();
    let user_bin = home.join("bin");
    std::fs::create_dir_all(&user_bin).unwrap();

    let place = Place::stand_in(&home, &yori, env_with_path(&[Path::new("/usr/bin"), yori_bin, &user_bin])).unwrap();
    let step = Command::at(place);
    let items = step.items();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].parts.len(), 1, "already on PATH, so no AddToPath part");
    let link = &items[0].parts[0].key.file;
    assert_eq!(link, &user_bin.join("yori"));

    let mut wanted = Wanted::default();
    wanted.answer(Answer::SetUp, REVISION, Environment::new());
    let outcome = reconcile(&step, &items, &wanted, &|| false);
    assert!(outcome.failures.is_empty(), "{:?}", outcome.failures);
    assert_eq!(std::fs::read_link(link).unwrap(), yori);

    wanted.take_in(outcome, wanted.change);
    assert_eq!(wanted.standing(REVISION, false, false), Standing::SetUp { more: false });

    // Removal removes our symlink cleanly.
    wanted.answer(Answer::Remove, REVISION, Environment::new());
    let removed = reconcile(&step, &items, &wanted, &|| false);
    assert!(removed.failures.is_empty());
    assert!(!link.exists());
}

#[test]
fn existing_foreign_file_or_link_is_refused_and_never_removed() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let yori = make_fake_yori(&home);
    let user_bin = home.join("bin");
    std::fs::create_dir_all(&user_bin).unwrap();
    let existing = user_bin.join("yori");
    std::fs::write(&existing, b"not yori").unwrap();

    let place = Place::stand_in(&home, &yori, env_with_path(&[&user_bin])).unwrap();
    let step = Command::at(place);
    let items = step.items();
    let key = &items[0].parts[0].key;
    assert_eq!(step.adds(key), Err(Reason::Foreign));
    assert_eq!(step.write(key, REVISION), Err(Reason::Foreign));
    assert_eq!(std::fs::read(&existing).unwrap(), b"not yori");

    step.take_out(key).unwrap();
    assert!(existing.exists(), "foreign file must stay on take_out");

    // A symlink pointing elsewhere is also foreign.
    std::fs::remove_file(&existing).unwrap();
    let other = home.join("other-tool");
    std::fs::write(&other, b"other").unwrap();
    symlink(&other, &existing).unwrap();
    assert_eq!(step.adds(key), Err(Reason::Foreign));
    assert_eq!(step.write(key, REVISION), Err(Reason::Foreign));
    step.take_out(key).unwrap();
    assert_eq!(std::fs::read_link(&existing).unwrap(), other);
}

#[test]
fn falls_back_to_local_bin_and_reports_path_line_when_no_home_dir_on_path() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().canonicalize().unwrap();
    let yori = make_fake_yori(&home);
    let place = Place::stand_in(&home, &yori, env_with_path(&[Path::new("/usr/bin")])).unwrap();
    let step = Command::at(place);
    let items = step.items();
    assert_eq!(items[0].parts.len(), 2);
    let link = &items[0].parts[0].key.file;
    assert_eq!(link, &home.join(".local/bin/yori"));

    let mut wanted = Wanted::default();
    wanted.answer(Answer::SetUp, REVISION, Environment::new());
    let outcome = reconcile(&step, &items, &wanted, &|| false);
    assert_eq!(std::fs::read_link(link).unwrap(), yori);
    assert_eq!(outcome.failures.len(), 1);
    assert!(matches!(&outcome.failures[0].reason, Reason::AddToPath(line) if line.contains(".local/bin")));

    wanted.take_in(outcome, wanted.change);
    // AddToPath is informational, not a failure: the step stands as SetUp.
    assert_eq!(wanted.standing(REVISION, false, false), Standing::SetUp { more: false });

    // Remove cleans up the symlink and leaves standing as NotNow.
    wanted.answer(Answer::Remove, REVISION, Environment::new());
    let removed = reconcile(&step, &items, &wanted, &|| false);
    assert!(removed.failures.is_empty());
    assert!(!link.exists());
    wanted.take_in(removed, wanted.change);
    assert_eq!(wanted.standing(REVISION, false, false), Standing::NotNow);
}
