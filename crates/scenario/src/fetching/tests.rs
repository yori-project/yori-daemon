//! The fetcher against releases laid out in a folder as the releases' host
//! lays them out, reached by `file://`, and signed with a key made here,
//! which only these tests use.

use super::*;
use sha2::{Digest as _, Sha256};

/// The files every release here has, each its own bytes.
const BUILDS: [&str; 3] = ["yori-macos-aarch64", "yori-linux-aarch64", "yori-linux-x86_64"];

/// A releases' host in a folder, and the key it signs with.
struct Host {
    root: Folder,
    signer: minisign::SecretKey,
    key: PublicKey,
}

impl Host {
    fn new() -> Host {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let key = PublicKey::decode(&pair.pk.to_box().unwrap().into_string()).unwrap();
        Host { root: Folder::new("host"), signer: pair.sk, key }
    }

    fn source(&self) -> Source {
        Source { releases: format!("file://{}", self.root.0.display()), key: self.key.clone() }
    }

    /// Publish `version` of `program`, with every build, at its own address,
    /// and its signed list beside them.
    fn publishes(&self, program: Program, version: &str) {
        let dir = self.root.0.join(format!("download/v{version}"));
        std::fs::create_dir_all(&dir).unwrap();
        let mut list = String::new();
        for build in BUILDS {
            let bytes = format!("{build} of {version}");
            std::fs::write(dir.join(build), &bytes).unwrap();
            list += &format!("{}  {build}\n", hex(&Sha256::digest(bytes.as_bytes())));
        }
        std::fs::write(dir.join(SUMS), &list).unwrap();
        let comment = format!("{} {version} c0ffee", program.name());
        let signed = minisign::sign(None, &self.signer, list.as_bytes(), Some(&comment), None).unwrap();
        std::fs::write(dir.join(SIGNATURE), signed.into_string()).unwrap();
    }

    /// The latest address gives `list_of`'s list and `signature_of`'s
    /// signature: one release, or, mid-publish, two.
    fn latest_is(&self, list_of: &str, signature_of: &str) {
        let dir = self.root.0.join("latest/download");
        std::fs::create_dir_all(&dir).unwrap();
        let of = |version: &str, file: &str| self.root.0.join(format!("download/v{version}/{file}"));
        std::fs::copy(of(list_of, SUMS), dir.join(SUMS)).unwrap();
        std::fs::copy(of(signature_of, SIGNATURE), dir.join(SIGNATURE)).unwrap();
    }
}

/// A folder of this test's own, gone when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("yori-fetching-{name}-{}-{now}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn wanted(which: Which, files: &[&str]) -> Wanted {
    Wanted { program: Program::Yori, which, files: files.iter().map(|f| f.to_string()).collect() }
}

/// What is in `dir`, by name, sorted.
fn listed(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[tokio::test]
async fn the_latest_is_resolved_once_by_its_signatures_version_even_mid_publish() {
    let (host, cache) = (Host::new(), Folder::new("cache"));
    host.publishes(Program::Yori, "0.4.38");
    host.publishes(Program::Yori, "0.4.39");
    // 0.4.39's signature is at the latest address, its list not yet.
    host.latest_is("0.4.38", "0.4.39");
    let fetched = fetched(&host.source(), &cache.0, &wanted(Which::Latest, &["yori-linux-x86_64"])).await.unwrap();
    assert_eq!(fetched.sums.version, "0.4.39");
    let file = fetched.file("yori-linux-x86_64").unwrap();
    assert_eq!(std::fs::read_to_string(file).unwrap(), "yori-linux-x86_64 of 0.4.39");
    assert_eq!(file, cache.0.join("0.4.39/yori-linux-x86_64"));
}

#[tokio::test]
async fn a_named_version_comes_from_the_cache_with_no_host_and_each_use_checks_it_again() {
    let (host, cache) = (Host::new(), Folder::new("cache"));
    host.publishes(Program::Yori, "0.4.38");
    let want = wanted(Which::Version("0.4.38".into()), &["yori-macos-aarch64"]);
    fetched(&host.source(), &cache.0, &want).await.unwrap();
    // The host is gone: the cache answers.
    let gone = Source { releases: format!("file://{}/nothing-here", cache.0.display()), key: host.key.clone() };
    let again = fetched(&gone, &cache.0, &want).await.unwrap();
    assert_eq!(again.sums.version, "0.4.38");
    // A file changed in the cache no longer matches its list: it is
    // fetched again, which with no host fails.
    std::fs::write(cache.0.join("0.4.38/yori-macos-aarch64"), b"changed").unwrap();
    assert!(fetched(&gone, &cache.0, &want).await.is_err(), "a changed file was used");
    // The latest can't be known with no host.
    let latest = fetched(&gone, &cache.0, &wanted(Which::Latest, &[])).await.err().unwrap();
    assert!(format!("{latest:#}").contains("the latest release can't be known"), "{latest:#}");
}

#[tokio::test]
async fn what_is_fetched_is_renamed_into_place_and_nothing_else_is_left() {
    let (host, cache) = (Host::new(), Folder::new("cache"));
    host.publishes(Program::Yori, "0.4.38");
    // A Mac's own build, and the Linux one a released `yori connect` sends
    // a server, for a run that selects an `ssh` scenario.
    let both = ["yori-macos-aarch64", "yori-linux-aarch64"];
    fetched(&host.source(), &cache.0, &wanted(Which::Version("0.4.38".into()), &both)).await.unwrap();
    assert_eq!(listed(&cache.0), ["0.4.38"]);
    assert_eq!(listed(&cache.0.join("0.4.38")), [SUMS, SIGNATURE, "yori-linux-aarch64", "yori-macos-aarch64"]);
}

#[tokio::test]
async fn every_file_is_handed_out_executable_fetched_or_kept_without_its_mode() {
    let (host, cache) = (Host::new(), Folder::new("cache"));
    host.publishes(Program::Yori, "0.4.38");
    let want = wanted(Which::Version("0.4.38".into()), &["yori-linux-x86_64"]);
    let mode = |fetched: &Fetched| {
        std::fs::metadata(fetched.file("yori-linux-x86_64").unwrap()).unwrap().permissions().mode() & 0o777
    };
    // Into an empty cache.
    let fresh = fetched(&host.source(), &cache.0, &want).await.unwrap();
    assert_eq!(mode(&fresh), EXECUTABLE);
    // Kept, but not executable, as an earlier fetcher left it.
    let kept = cache.0.join("0.4.38/yori-linux-x86_64");
    std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o644)).unwrap();
    let again = fetched(&host.source(), &cache.0, &want).await.unwrap();
    assert_eq!(mode(&again), EXECUTABLE);
}

#[tokio::test]
async fn a_list_signed_by_another_key_or_as_another_program_is_refused_and_nothing_is_kept() {
    let (host, cache) = (Host::new(), Folder::new("cache"));
    host.publishes(Program::YoriRelay, "0.4.38");
    let want = wanted(Which::Version("0.4.38".into()), &["yori-linux-x86_64"]);
    let relays = fetched(&host.source(), &cache.0, &want).await.err().unwrap();
    assert!(format!("{relays:#}").contains("signed as yori-relay's, not yori's"), "{relays:#}");
    host.publishes(Program::Yori, "0.4.38");
    let other = Host::new();
    let theirs = Source { releases: host.source().releases, key: other.key.clone() };
    let refused = fetched(&theirs, &cache.0, &want).await.err().unwrap();
    assert!(format!("{refused:#}").contains("isn't signed by Yori's release key"), "{refused:#}");
    assert!(listed(&cache.0.join("0.4.38")).is_empty(), "something refused was kept");
}

#[tokio::test]
async fn a_build_the_release_has_none_of_is_said() {
    let (host, cache) = (Host::new(), Folder::new("cache"));
    host.publishes(Program::Yori, "0.4.38");
    let want = wanted(Which::Version("0.4.38".into()), &["yori-freebsd-x86_64"]);
    let missing = fetched(&host.source(), &cache.0, &want).await.err().unwrap();
    assert!(format!("{missing:#}").contains("release 0.4.38 has no yori-freebsd-x86_64"), "{missing:#}");
}

#[test]
fn joint_releases_and_the_relays_own_are_kept_apart() {
    let joint = cache_of(Program::Yori).unwrap();
    let relays = cache_of(Program::YoriRelay).unwrap();
    assert!(joint.ends_with("yori/releases") && relays.ends_with("yori/relay-releases"), "{joint:?} {relays:?}");
}

#[test]
fn the_published_source_of_each_program_is_its_own_repositorys_releases() {
    let published = |program| Source::published(program).unwrap().releases;
    assert_eq!(published(Program::Yori), "https://github.com/yori-project/yori/releases");
    assert_eq!(published(Program::YoriRelay), "https://github.com/yori-project/yori-relay/releases");
}
