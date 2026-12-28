//! `yori update` of the `yori` inside `Yori.app`, as the disk image people
//! download holds it: the whole app is replaced. `hdiutil` and `ditto` are
//! stand-ins on `PATH` (the "disk image" is a tar), so this runs on every
//! system and says nothing of the real ones.

use super::{NEW_BUILD, Stand, publish, said, sha};
use crate::restart::Machine;
use std::path::{Path, PathBuf};
use std::process::Output;

const IMAGE: &str = "Yori-macos-aarch64.dmg";

/// `attach … -mountpoint <folder> <image>`, `detach -force <folder>`.
const HDIUTIL: &str = r#"#!/bin/sh
case "$1" in
  attach) tar -xf "$7" -C "$6" ;;
  detach) rm -r "$3"/* ;;
esac
"#;

const DITTO: &str =
    "#!/bin/sh\nif [ -f ROOT/refuse-copy ]; then echo 'disk full' >&2; exit 1; fi\nexec cp -R \"$1\" \"$2\"\n";

/// A scratch folder with this test's yori in `<apps>/Yori.app`, and release
/// 9.9.9, its disk image (unless `lacking_image`) holding a newer app.
fn stand(name: &str, apps: &str, lacking_image: bool) -> Stand {
    let root = std::env::temp_dir().join(format!("yori-up-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home/.yori")).unwrap();
    let root = root.canonicalize().unwrap();

    let bin = put_app(&root.join(apps), &std::fs::read(env!("CARGO_BIN_EXE_yori")).unwrap(), "app of now");
    let new_build = NEW_BUILD.replace("ROOT", &root.display().to_string());
    put_app(&root.join("image"), new_build.as_bytes(), "app of 9.9.9");
    put_program(&root.join("tools/hdiutil"), HDIUTIL.as_bytes());
    put_program(&root.join("tools/ditto"), DITTO.replace("ROOT", &root.display().to_string()).as_bytes());

    let tar = std::process::Command::new("tar").arg("-cC").arg(root.join("image")).arg("Yori.app").output().unwrap();
    assert!(tar.status.success(), "{}", said(&tar));
    let joint = yori_release::JOINT.into_iter().map(|name| (name, format!("{name} of 9.9.9").into_bytes()));
    let image = (!lacking_image).then_some((IMAGE, tar.stdout));
    let files = joint.chain(image).map(|(name, bytes)| {
        let listed = sha(&bytes);
        (name, bytes, listed)
    });
    let key = publish(&root, "yori 9.9.9 abcdef1", files);
    Stand { root, bin, key }
}

/// Make `apps/Yori.app` of these two programs: its `yori`'s path.
fn put_app(apps: &Path, yori: &[u8], app: &str) -> PathBuf {
    let programs = apps.join("Yori.app/Contents/MacOS");
    put_program(&programs.join("yori-app"), app.as_bytes());
    put_program(&programs.join("yori"), yori);
    programs.join("yori")
}

fn put_program(path: &Path, bytes: &[u8]) {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Stand {
    /// `yori update` as the daemon of the app's own person runs it: their
    /// real home, and `YORI_HOME` set to the default one.
    fn update_app(&self) -> Output {
        let home = self.root.join("home");
        let path = format!("{}:{}", self.root.join("tools").display(), std::env::var("PATH").unwrap());
        let env =
            [("YORI_TEST_REAL_HOME", home.clone()), ("YORI_HOME", home.join(".yori")), ("PATH", PathBuf::from(path))];
        self.update_as(&[], &env)
    }

    fn app(&self) -> String {
        std::fs::read_to_string(self.bin.with_file_name("yori-app")).unwrap()
    }

    /// The app is whole and as it was, with nothing left beside it.
    fn app_untouched(&self) -> bool {
        self.app() == "app of now"
            && self.installed() == std::fs::read(env!("CARGO_BIN_EXE_yori")).unwrap()
            && self.beside_the_app() == ["Yori.app"]
    }

    fn beside_the_app(&self) -> Vec<String> {
        let apps = self.bin.ancestors().nth(4).unwrap();
        let names = std::fs::read_dir(apps).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned());
        names.collect()
    }
}

#[test]
fn the_whole_app_is_replaced_and_its_daemon_restarted() {
    let s = stand("whole", "home/Applications", false);
    let out = s.update_app();
    let said = said(&out);
    assert!(out.status.success(), "{said}");
    assert!(said.contains(&format!("checked {IMAGE} of release 9.9.9 (commit abcdef1)")), "{said}");
    let app = s.root.join("home/Applications/Yori.app");
    assert!(said.contains(&format!("installed yori 9.9.9 (abcdef1) to {} ", app.display())), "{said}");
    assert!(said.contains("restarted onto 9.9.9+abcdef1"), "{said}");
    assert_eq!(s.app(), "app of 9.9.9");
    assert_eq!(s.installed(), std::fs::read(s.root.join("image/Yori.app/Contents/MacOS/yori")).unwrap());
    assert_eq!(s.beside_the_app(), ["Yori.app"]);
}

#[test]
fn an_app_outside_the_applications_folders_is_told_to_move() {
    let s = stand("elsewhere", "home/Downloads", false);
    let out = s.update_app();
    let wanted = format!(
        "yori: nothing installed: Yori.app is in {}/home/Downloads, not in an Applications folder; quit Yori, move \
         Yori.app to /Applications and open it from there",
        s.root.display()
    );
    assert_eq!(out.status.code(), Some(1), "{}", said(&out));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim_end(), wanted);
    assert!(out.stdout.is_empty(), "nothing fetched: {}", said(&out));
    assert!(s.app_untouched());
}

#[test]
fn a_release_with_no_disk_image_leaves_the_app_as_it_was() {
    let s = stand("no-image", "home/Applications", true);
    let out = s.update_app();
    assert!(!out.status.success());
    assert!(said(&out).contains(&format!("release 9.9.9 has no {IMAGE}")), "{}", said(&out));
    assert!(s.app_untouched());
}

#[test]
fn a_failed_copy_or_a_refused_hand_over_leaves_the_app_as_it_was() {
    for (refusal, why) in [
        ("refuse-copy", "ditto failed on the release's disk image: disk full: nothing was installed"),
        ("refuse-check", "the running daemon won't hand over to 9.9.9 (abcdef1): the running daemon is newer"),
    ] {
        let s = stand(refusal, "home/Applications", false);
        std::fs::write(s.root.join(refusal), "").unwrap();
        let out = s.update_app();
        assert!(!out.status.success());
        assert!(said(&out).contains(why), "{}", said(&out));
        assert!(s.app_untouched(), "{refusal}: {:?}", s.beside_the_app());
    }
}

/// An app replaced by hand is the new release while the daemon still runs
/// the one before: updating to that release moves the daemon onto it.
#[test]
fn a_daemon_left_on_the_build_before_is_restarted_onto_an_app_already_new() {
    let s = stand("by-hand", "home/Applications", false);
    let m = Machine::new();
    m.start_daemon(&m.build(1));
    std::fs::copy(m.build(2), &s.bin).unwrap();
    let update = || {
        let mut cmd = m.cmd(&s.bin);
        cmd.args(["update", "--real"])
            .env("YORI_RELEASES", format!("file://{}", s.root.join("releases").display()))
            .env("YORI_RELEASE_KEY", &s.key)
            .env("YORI_RELEASE_AS", "9.9.9");
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", said(&out));
        said(&out)
    };
    let first = update();
    assert!(first.contains("already: the daemon still runs another build"), "{first}");
    assert!(first.contains("restarted onto"), "{first}");
    let second = update();
    assert!(second.contains("already: nothing to do"), "{second}");
}
