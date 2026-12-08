use super::*;

fn signed(sk: &minisign::SecretKey, bytes: &[u8], comment: &str) -> String {
    minisign::sign(None, sk, bytes, Some(comment), None).unwrap().into_string()
}

fn pair() -> (minisign::SecretKey, PublicKey) {
    let kp = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let line = kp.pk.to_box().unwrap().into_string();
    let key = PublicKey::decode(&line).unwrap();
    (kp.sk, key)
}

const LIST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  yori-linux-x86_64\n\
                    bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb *Yori-macos-aarch64.zip\n";

#[test]
fn a_signed_list_is_read() {
    let (sk, key) = pair();
    let sig = signed(&sk, LIST.as_bytes(), "yori 0.2.0 a1b2c3d4");
    let sums = checked(&key, Program::Yori, &Which::Version("0.2.0".into()), LIST.as_bytes(), &sig).unwrap();
    assert_eq!((sums.version.as_str(), sums.commit.as_str()), ("0.2.0", "a1b2c3d4"));
    assert_eq!(sums.sha("yori-linux-x86_64"), Some(&*"a".repeat(64)));
    assert_eq!(sums.sha(APP_MACOS), Some(&*"b".repeat(64)));
    assert_eq!(checked(&key, Program::Yori, &Which::Latest, LIST.as_bytes(), &sig).unwrap(), sums);
}

#[test]
fn another_key_a_changed_list_or_another_version_is_refused() {
    let (sk, key) = pair();
    let (other, _) = pair();
    let why = |r: Result<Sums>| format!("{:#}", r.unwrap_err());
    let theirs = signed(&other, LIST.as_bytes(), "yori 0.2.0 a1b2c3d4");
    let v = Which::Version("0.2.0".into());
    assert!(
        why(checked(&key, Program::Yori, &v, LIST.as_bytes(), &theirs)).contains("isn't signed by Yori's release key")
    );
    let sig = signed(&sk, LIST.as_bytes(), "yori 0.2.0 a1b2c3d4");
    let changed = LIST.replace('a', "c");
    assert!(why(checked(&key, Program::Yori, &v, changed.as_bytes(), &sig)).contains("isn't signed"));
    let older = signed(&sk, LIST.as_bytes(), "yori 0.1.9 a1b2c3d4");
    assert!(why(checked(&key, Program::Yori, &v, LIST.as_bytes(), &older)).contains("signed as 0.1.9"));
    let unsaid = signed(&sk, LIST.as_bytes(), "timestamp:1 file:SHA256SUMS");
    assert!(why(checked(&key, Program::Yori, &v, LIST.as_bytes(), &unsaid)).contains("doesn't say which version"));
}

#[test]
fn the_built_in_key_is_there() {
    built_in_key().unwrap();
}

#[test]
fn versions_and_builds() {
    assert_eq!(Which::parse(Some("v0.2.0")).unwrap(), Which::Version("0.2.0".into()));
    assert_eq!(Which::parse(None).unwrap(), Which::Latest);
    assert!(Which::parse(Some("0.2")).is_err() && Which::parse(Some("a1b2c3d")).is_err());
    assert_eq!(build_name("Linux", "amd64").unwrap(), "yori-linux-x86_64");
    assert_eq!(build_name("macos", "aarch64").unwrap(), "yori-macos-aarch64");
    assert!(build_name("Darwin", "x86_64").is_err() && build_name("FreeBSD", "x86_64").is_err());
}

#[test]
fn a_list_signed_as_another_programs_is_refused() {
    let (sk, key) = pair();
    let v = Which::Version("0.2.0".into());
    let relays = signed(&sk, LIST.as_bytes(), "yori-relay 0.2.0 a1b2c3d4");
    let why = format!("{:#}", checked(&key, Program::Yori, &v, LIST.as_bytes(), &relays).unwrap_err());
    assert!(why.contains("signed as yori-relay's, not yori's"), "{why}");
    let sums = checked(&key, Program::YoriRelay, &v, LIST.as_bytes(), &relays).unwrap();
    assert_eq!(sums.version, "0.2.0");
    let yoris = signed(&sk, LIST.as_bytes(), "yori 0.2.0 a1b2c3d4");
    assert!(checked(&key, Program::YoriRelay, &v, LIST.as_bytes(), &yoris).is_err());
}

/// Releases laid out in `root` as the releases' host lays them out, each
/// `(version, list)` under `download/v<version>/`, signed with `sk`; and
/// the latest's address given `latest`'s list and `latest_signature`'s
/// signature, as a host caught between publishing two shows them.
fn published(root: &Path, sk: &minisign::SecretKey, releases: &[(&str, &str)], latest: (&str, &str)) {
    for (version, list) in releases {
        let dir = root.join(format!("download/v{version}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SUMS), list).unwrap();
        std::fs::write(dir.join(SIGNATURE), signed(sk, list.as_bytes(), &format!("yori {version} c0ffee"))).unwrap();
    }
    let (list_of, signature_of) = latest;
    let dir = root.join("latest/download");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root.join(format!("download/v{list_of}/{SUMS}")), dir.join(SUMS)).unwrap();
    std::fs::copy(root.join(format!("download/v{signature_of}/{SIGNATURE}")), dir.join(SIGNATURE)).unwrap();
}

/// A folder of this test's own, gone when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("yori-release-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn the_latest_pinned_is_one_version_throughout_even_mid_publish() {
    let (sk, key) = pair();
    let (host, into) = (Folder::new("host"), Folder::new("into"));
    let newer = LIST.replace('a', "c");
    // 0.2.1 is being published: its signature is at the latest address
    // already, its list not yet.
    published(&host.0, &sk, &[("0.2.0", LIST), ("0.2.1", &newer)], ("0.2.0", "0.2.1"));
    let releases = format!("file://{}", host.0.display());
    let mixed = fetch_sums(&releases, &key, Program::Yori, &Which::Latest, &into.0).await;
    assert!(mixed.is_err(), "the two latest addresses gave a list and a signature of two releases");
    let sums = fetch_sums_pinned(&releases, &key, Program::Yori, &into.0).await.unwrap();
    assert_eq!(sums.version, "0.2.1");
    assert_eq!(sums.sha("yori-linux-x86_64"), Some(&*"c".repeat(64)));
    assert!(!into.0.join(LATEST_SIGNATURE).exists(), "the latest's signature was kept");
    let relays = fetch_sums_pinned(&releases, &key, Program::YoriRelay, &into.0).await.unwrap_err();
    assert!(format!("{relays:#}").contains("doesn't say a version of yori-relay"), "{relays:#}");
}

#[test]
fn a_list_lacking_any_of_the_joint_releases_files_says_which_in_their_order() {
    let sums = |names: &[&str]| Sums {
        version: "0.1.0".into(),
        commit: "a1b2c3d4".into(),
        files: names.iter().map(|name| ("a".repeat(64), name.to_string())).collect(),
    };
    assert_eq!(JOINT, ["Yori-macos-aarch64.zip", "yori-linux-aarch64", "yori-linux-x86_64", "yori-macos-aarch64"]);
    assert_eq!(sums(&JOINT).missing_joint(), Vec::<&str>::new());
    let with_more = sums(&[JOINT.as_slice(), &["yori-relay-linux-x86_64"]].concat());
    assert_eq!(with_more.missing_joint(), Vec::<&str>::new());
    let linux = sums(&["yori-linux-x86_64", "yori-linux-aarch64"]);
    assert_eq!(linux.missing_joint(), ["Yori-macos-aarch64.zip", "yori-macos-aarch64"]);
    assert_eq!(sums(&[]).missing_joint(), JOINT);
}
