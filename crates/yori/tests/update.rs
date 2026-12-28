//! `yori update [<version>]` against a stand-in
//! release: a `file://` folder laid out as the releases repository's
//! downloads, signed with a key made here (`YORI_RELEASE_KEY`, which only a
//! debug build takes). The build it holds is a shell script answering as a
//! newer yori would (`--version`, `restart --check`, `restart`), so nothing
//! here touches a daemon. Installed or refused, nothing outside the scratch
//! folder changes; refused, the old binary stays exactly as it was.

mod app;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// What the stand-in build answers. `restart --check` fails when
/// `refuse-check` is in the scratch folder (`ROOT`): the daemon won't hand
/// over.
const NEW_BUILD: &str = r#"#!/bin/sh
case "$1" in
  --version) echo "yori 9.9.9 (abcdef1)" ;;
  restart)
    if [ "$2" = --check ]; then
      if [ -f "ROOT/refuse-check" ]; then echo "the running daemon is newer" >&2; exit 1; fi
      exit 0
    fi
    echo "restarted onto 9.9.9+abcdef1 (build 000000000000) in place; 2 terminals kept" ;;
esac
"#;

struct Stand {
    root: PathBuf,
    bin: PathBuf,
    key: String,
}

impl Drop for Stand {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// This system's build's name in a release.
fn build_name() -> String {
    let os = if cfg!(target_os = "macos") { "macos" } else { "linux" };
    format!("yori-{os}-{}", std::env::consts::ARCH)
}

/// A scratch folder with this test's yori in `bin/` and release 9.9.9
/// (also the latest), its list's signature saying `comment`; the list
/// gives the build `listed` as its SHA-256 if set. The release holds every
/// file of a joint release, each but this system's build a stand-in.
fn stand(name: &str, comment: &str, listed: Option<&str>) -> Stand {
    stand_with(name, comment, listed, NEW_BUILD, &[])
}

/// As [`stand`], the release lacking the files `lacking`.
fn stand_lacking(name: &str, lacking: &[&str]) -> Stand {
    stand_with(name, "yori 9.9.9 abcdef1", None, NEW_BUILD, lacking)
}

/// As [`stand`], the release's build being `build`, and lacking the files
/// `lacking`.
fn stand_with(name: &str, comment: &str, listed: Option<&str>, build: &str, lacking: &[&str]) -> Stand {
    let root = std::env::temp_dir().join(format!("yori-up-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("bin")).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    let bin = root.join("bin/yori");
    std::fs::copy(env!("CARGO_BIN_EXE_yori"), &bin).unwrap();

    let file = build_name();
    let files = yori_release::JOINT.into_iter().filter(|name| !lacking.contains(name)).map(|name| {
        let bytes = match name == file {
            true => build.replace("ROOT", &root.display().to_string()).into_bytes(),
            false => format!("{name} of 9.9.9").into_bytes(),
        };
        let listed = listed.filter(|_| name == file).map_or_else(|| sha(&bytes), str::to_string);
        (name, bytes, listed)
    });
    let key = publish(&root, comment, files);
    Stand { root, bin, key }
}

/// Lay release 9.9.9 (also the latest) out in `root`: each file's name,
/// bytes and the SHA-256 its list gives it, the list's signature saying
/// `comment`. The key it is signed with.
fn publish<'a>(root: &Path, comment: &str, files: impl Iterator<Item = (&'a str, Vec<u8>, String)>) -> String {
    let release = root.join("releases/download/v9.9.9");
    std::fs::create_dir_all(&release).unwrap();
    std::fs::create_dir_all(root.join("releases/latest")).unwrap();
    std::os::unix::fs::symlink(&release, root.join("releases/latest/download")).unwrap();
    let mut sums = String::new();
    for (name, bytes, listed) in files {
        std::fs::write(release.join(name), &bytes).unwrap();
        sums += &format!("{listed}  {name}\n");
    }
    std::fs::write(release.join("SHA256SUMS"), &sums).unwrap();
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let sig = minisign::sign(None, &kp.sk, sums.as_bytes(), Some(comment), None).unwrap().into_string();
    std::fs::write(release.join("SHA256SUMS.minisig"), sig).unwrap();
    kp.pk.to_box().unwrap().into_string().lines().nth(1).unwrap().to_string()
}

impl Stand {
    /// `yori update` of this scratch `yori`, a trial install: its home is
    /// its `HOME`, as the tests' homes are.
    fn update(&self, args: &[&str]) -> Output {
        self.update_as(args, &[("YORI_HOME", self.root.join("home"))])
    }

    /// `yori update` with `env` besides the stand-in release and `HOME`.
    fn update_as(&self, args: &[&str], env: &[(&str, PathBuf)]) -> Output {
        Command::new(&self.bin)
            .arg("update")
            .args(args)
            .env("YORI_RELEASES", format!("file://{}", self.root.join("releases").display()))
            .env("YORI_RELEASE_KEY", &self.key)
            .env_remove("YORI_HOME")
            .env("HOME", self.root.join("home"))
            .env_remove("YORI_APPS_DIR")
            .envs(env.iter().map(|(k, v)| (k, v)))
            .output()
            .unwrap()
    }

    /// The release's build, as published.
    fn released(&self) -> Vec<u8> {
        std::fs::read(self.root.join("releases/download/v9.9.9").join(build_name())).unwrap()
    }

    fn installed(&self) -> Vec<u8> {
        std::fs::read(&self.bin).unwrap()
    }

    fn untouched(&self) -> bool {
        self.installed() == std::fs::read(env!("CARGO_BIN_EXE_yori")).unwrap() && self.leftovers().is_empty()
    }

    /// Anything the update left beside the binary.
    fn leftovers(&self) -> Vec<String> {
        std::fs::read_dir(self.root.join("bin"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n != "yori")
            .collect()
    }
}

fn said(out: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr))
}

#[test]
fn the_latest_release_is_checked_installed_and_restarted_onto() {
    let s = stand("latest", "yori 9.9.9 abcdef1", None);
    let out = s.update(&[]);
    let said = said(&out);
    assert!(out.status.success(), "{said}");
    assert!(said.contains(&format!("checked {} of release 9.9.9 (commit abcdef1)", build_name())), "{said}");
    assert!(said.contains("installed yori 9.9.9 (abcdef1) to "), "{said}");
    assert!(said.contains("restarted onto 9.9.9+abcdef1"), "{said}");
    assert_eq!(s.installed(), s.released());
    assert!(s.leftovers().is_empty(), "{:?}", s.leftovers());
}

#[test]
fn a_named_version_is_installed() {
    let s = stand("named", "yori 9.9.9 abcdef1", None);
    let out = s.update(&["v9.9.9"]);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(s.installed(), s.released());
}

#[test]
fn a_version_not_released_is_refused() {
    let s = stand("missing", "yori 9.9.9 abcdef1", None);
    let out = s.update(&["9.9.8"]);
    let said = said(&out);
    assert!(!out.status.success());
    assert!(said.contains("couldn't fetch release 9.9.8 from"), "{said}");
    assert!(s.untouched());
}

#[test]
fn a_list_signed_by_another_key_is_refused() {
    let s = stand("key", "yori 9.9.9 abcdef1", None);
    let other = stand("key-other", "yori 9.9.9 abcdef1", None);
    let out = Command::new(&s.bin)
        .args(["update"])
        .env("YORI_RELEASES", format!("file://{}", s.root.join("releases").display()))
        .env("YORI_RELEASE_KEY", &other.key)
        .env("YORI_HOME", s.root.join("home"))
        .env("HOME", s.root.join("home"))
        .output()
        .unwrap();
    let said = said(&out);
    assert!(!out.status.success());
    assert!(said.contains("isn't signed by Yori's release key"), "{said}");
    assert!(s.untouched());
}

#[test]
fn a_build_that_differs_from_its_signed_checksum_is_refused() {
    let s = stand("sha", "yori 9.9.9 abcdef1", Some(&"0".repeat(64)));
    let out = s.update(&[]);
    let said = said(&out);
    assert!(!out.status.success());
    assert!(said.contains(&format!("not the signed {}", "0".repeat(64))), "{said}");
    assert!(s.untouched());
}

#[test]
fn a_list_signed_as_another_version_is_refused() {
    let s = stand("replay", "yori 9.9.7 abcdef1", None);
    let out = s.update(&["9.9.9"]);
    let said = said(&out);
    assert!(!out.status.success());
    assert!(said.contains("signed as 9.9.7"), "{said}");
    assert!(s.untouched());
}

#[test]
fn a_build_the_daemon_wont_hand_over_to_is_not_installed() {
    let s = stand("check", "yori 9.9.9 abcdef1", None);
    std::fs::write(s.root.join("refuse-check"), "").unwrap();
    let out = s.update(&[]);
    let said = said(&out);
    assert!(!out.status.success());
    assert!(said.contains("won't hand over") && said.contains("the running daemon is newer"), "{said}");
    assert!(s.untouched());
}

/// Its own folder checked first, as every install's is: a `yori` outside
/// `~/.local/bin` with no `YORI_HOME` would restart the real daemon onto a
/// scratch build. Refused before anything is fetched or written, unless
/// `--real` says its folders are the person's real ones.
#[test]
fn an_update_outside_the_real_folder_must_name_its_home_or_say_it_is_real() {
    let s = stand("guard", "yori 9.9.9 abcdef1", None);
    let real = [("YORI_TEST_REAL_HOME", s.root.join("home"))];
    let out = s.update_as(&[], &real);
    let root = s.root.canonicalize().unwrap();
    let wanted = format!(
        "yori: nothing installed: the install folder is {}/bin, not ~/.local/bin, so this is a trial install, and \
         it would still touch your real setup; set YORI_HOME too, to an absolute folder of the same trial other than \
         {}/.yori, or install with the defaults",
        root.display(),
        s.root.join("home").display()
    );
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim_end(), wanted);
    assert!(out.stdout.is_empty(), "nothing fetched: {}", said(&out));
    assert!(s.untouched());

    let out = s.update_as(&["--real"], &real);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(s.installed(), s.released());
}

/// A release lacking any of a joint release's four files is a half
/// release: neither installed nor offered, and what it lacks is named.
#[test]
fn a_release_lacking_any_of_its_files_is_neither_installed_nor_offered() {
    let s = stand_lacking("half", &["yori-macos-aarch64", "Yori-macos-aarch64.zip"]);
    let lacks = "yori: release 9.9.9 lacks Yori-macos-aarch64.zip and yori-macos-aarch64";
    let out = s.update(&[]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim_end(), format!("{lacks}: nothing was installed"));
    assert!(s.untouched());

    let out = s.update(&["--check"]);
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert!(out.stdout.is_empty(), "{}", said(&out));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim_end(), format!("{lacks}, so it isn't offered"));

    let s = stand_lacking("third", &["yori-linux-aarch64", "yori-macos-aarch64", "Yori-macos-aarch64.zip"]);
    let out = s.update(&[]);
    let wanted = "yori: release 9.9.9 lacks Yori-macos-aarch64.zip, yori-linux-aarch64 and yori-macos-aarch64: \
                  nothing was installed";
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim_end(), wanted);
    assert!(s.untouched());
}

/// `yori update --check`: the latest release's version
/// alone, only once its signature is checked; nothing is installed.
#[test]
fn check_prints_only_the_latest_signed_version_and_installs_nothing() {
    let s = stand("check", "yori 9.9.9 abcdef1", None);
    let out = s.update(&["--check"]);
    assert!(out.status.success(), "{}", said(&out));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "9.9.9\n");
    assert!(s.untouched());

    // Checked with another key than signed it: no version, and why.
    let other = stand("check-other", "yori 9.9.9 abcdef1", None);
    let out = Command::new(&s.bin)
        .args(["update", "--check"])
        .env("YORI_RELEASES", format!("file://{}", s.root.join("releases").display()))
        .env("YORI_RELEASE_KEY", &other.key)
        .env("YORI_HOME", s.root.join("home/.yori"))
        .env("HOME", s.root.join("home"))
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty(), "{}", said(&out));
    assert!(said(&out).contains("isn't signed by Yori's release key"), "{}", said(&out));

    // It is the latest or nothing: not with a version to install.
    let out = s.update(&["--check", "9.9.9"]);
    assert!(!out.status.success(), "{}", said(&out));
    assert!(s.untouched());
}

/// `yori --version`: with no daemon running it says the version, as
/// every release reads it (`Version::shown`), then this binary's build id,
/// as `yori holders` says a daemon's, and nothing of a release; it neither
/// starts a daemon nor makes a home to ask one; `-V` is the same.
#[test]
fn version_and_build_are_all_that_is_said_with_no_daemon_and_no_home_is_made() {
    let s = stand("version", "yori 9.9.9 abcdef1", None);
    let home = s.root.join("home/.yori");
    let version = format!("yori {}", yori_version::Version::parse(yori_version::stamped!()).shown());
    let build = format!("build {}", yori_daemon::version::build_of(&s.bin).unwrap().build);
    for flag in ["--version", "-V"] {
        let out = Command::new(&s.bin).arg(flag).env("YORI_HOME", &home).env("HOME", s.root.join("home")).output();
        let out = out.unwrap();
        assert!(out.status.success(), "{}", said(&out));
        let printed = String::from_utf8_lossy(&out.stdout).into_owned();
        assert_eq!(printed.lines().collect::<Vec<_>>(), [version.as_str(), build.as_str()], "{flag}");
        assert!(out.stderr.is_empty(), "{}", said(&out));
    }
    assert!(!home.exists(), "a home was made for `yori --version`");
}
