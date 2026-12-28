use super::*;

struct Scratch(PathBuf);

impl Scratch {
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> (Scratch, PathBuf) {
    let dir = std::env::temp_dir().join(format!("yori-programs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let home = Scratch(dir);
    let installed = home.path().join("installed-yori");
    std::fs::write(&installed, "").unwrap();
    let installed = installed.canonicalize().unwrap();
    (home, installed)
}

fn link_of(home: &Path) -> PathBuf {
    std::fs::read_link(home.join("bin/yori")).unwrap()
}

fn env_of(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect()
}

#[test]
fn the_link_is_made_then_corrected_when_yori_is_installed_elsewhere() {
    let (home, first) = scratch("corrected");
    assert_eq!(environment(Some(home.path())), None, "nothing to name before the link");
    link_yori(home.path(), &first).unwrap();
    link_yori(home.path(), &first).unwrap();
    assert_eq!(link_of(home.path()), first);

    let moved = first.with_file_name("moved-yori");
    std::fs::rename(&first, &moved).unwrap();
    link_yori(home.path(), &moved).unwrap();
    assert_eq!(link_of(home.path()), moved, "a link that leads nowhere is replaced");
    let folder = home.path().join("bin").to_str().unwrap().to_string();
    assert_eq!(environment(Some(home.path())), Some((FOLDER_VAR.into(), folder)));
}

#[test]
fn a_daemon_started_through_the_link_doesnt_point_it_at_itself() {
    let (home, installed) = scratch("itself");
    link_yori(home.path(), &installed).unwrap();
    link_yori(home.path(), &home.path().join("bin/yori")).unwrap();
    assert_eq!(link_of(home.path()), installed);
}

#[test]
fn a_file_or_folder_of_the_persons_is_left_alone() {
    let (home, installed) = scratch("theirs");
    std::fs::create_dir(home.path().join("bin")).unwrap();
    let theirs = home.path().join("bin/yori");
    std::fs::write(&theirs, "mine").unwrap();
    assert!(link_yori(home.path(), &installed).unwrap_err().to_string().contains("left as it is"));
    assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "mine");
}

#[test]
fn the_folder_is_first_on_the_path_once() {
    for (path, want) in [
        ("/usr/bin:/bin", "/h/bin:/usr/bin:/bin"),
        ("/usr/bin:/h/bin:/bin", "/h/bin:/usr/bin:/bin"),
        ("/h/bin:/usr/bin", "/h/bin:/usr/bin"),
        ("", "/h/bin"),
    ] {
        let mut env = env_of(&[("PATH", path), (FOLDER_VAR, "/h/bin")]);
        put_first(&mut env);
        assert_eq!(last(&env, "PATH").unwrap(), want, "from {path:?}");
        assert_eq!(last(&env, FOLDER_VAR).unwrap(), "/h/bin");
    }
    let mut none = env_of(&[("PATH", "/usr/bin")]);
    put_first(&mut none);
    assert_eq!(none, env_of(&[("PATH", "/usr/bin")]), "with no folder named, nothing changes");
}

#[test]
fn with_integration_off_the_path_starts_with_it_and_is_never_touched_again() {
    let mut env = env_of(&[("PATH", "/usr/bin"), (FOLDER_VAR, "/h/bin"), ("YORI_SHELL_INTEGRATION", "0")]);
    put_first(&mut env);
    assert_eq!(last(&env, "PATH").unwrap(), "/h/bin:/usr/bin");
    assert_eq!(last(&env, FOLDER_VAR), None);
}
