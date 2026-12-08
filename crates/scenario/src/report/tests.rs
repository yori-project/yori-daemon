//! Tests of run folders: their names, publishing and pruning, home copies and
//! their limits, file names, and report.json.

use super::folders::report_order;
use super::home_copy::{HomeCopy, size};
use super::*;
use crate::Mode;
use crate::scratch::TestScratch;
use crate::transcript::{ClientKind, MachineRecord, PersonRecord, Step, StepResult};
use anyhow::bail;
use std::time::UNIX_EPOCH;

/// A new folder `name` in the scratch root.
fn made(s: &TestScratch, name: &str) -> PathBuf {
    let dir = s.home(name).unwrap();
    fs::create_dir(&dir).unwrap();
    dir
}

#[test]
fn stamps_are_utc_and_sort_in_time_order() {
    let at = |secs: u64, micros: u64| UNIX_EPOCH + Duration::from_secs(secs) + Duration::from_micros(micros);
    assert_eq!(Stamp::of(at(0, 0)).folder(), "19700101T000000.000000Z");
    assert_eq!(Stamp::of(at(951_782_400, 7)).rfc3339(), "2000-02-29T00:00:00.000007Z");
    assert_eq!(Stamp::of(at(1_793_716_201, 123_456)).folder(), "20261103T143001.123456Z");
    assert_eq!(Stamp::of(at(4_102_444_799, 0)).rfc3339(), "2099-12-31T23:59:59.000000Z");
    assert!(Stamp::of(at(9, 999_999)).folder() < Stamp::of(at(10, 0)).folder());
}

#[test]
fn only_report_folders_are_reports() {
    assert_eq!(report_order("20261103T143001.123456Z"), Some(("20261103T143001.123456Z".into(), 0)));
    assert_eq!(report_order("20261103T143001.123456Z-12"), Some(("20261103T143001.123456Z".into(), 12)));
    for not in ["story.md", "summary.txt", ".writing-20261103T143001.123456Z-1-0", "20261103T143001Z", "x-1"] {
        assert_eq!(report_order(not), None, "{not}");
    }
    assert!(report_order("20261103T143001.123456Z-2") < report_order("20261103T143001.123456Z-10"));
}

#[test]
fn pruning_keeps_the_newest_by_name() {
    let s = TestScratch::new();
    let id = s.root();
    let names = [
        "20261103T100000.000000Z",
        "20261103T100000.000000Z-1",
        "20261103T100000.000000Z-10",
        "20261103T100000.000000Z-2",
        "20261103T090000.000000Z",
        "20261103T110000.000000Z",
        "20261103T120000.000000Z",
    ];
    for n in names {
        fs::create_dir(id.join(n)).unwrap();
        fs::write(id.join(n).join("report.json"), "{}").unwrap();
    }
    fs::create_dir(id.join(".writing-20261103T080000.000000Z-1-0")).unwrap();
    // Shaped like a report, but without its report.json: never pruned.
    fs::create_dir(id.join("20261103T070000.000000Z")).unwrap();
    fs::write(id.join("story.md"), "story").unwrap();
    prune(id, Kind::Failure, 3);
    let mut left: Vec<String> =
        fs::read_dir(id).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(
        left,
        [
            ".writing-20261103T080000.000000Z-1-0",
            "20261103T070000.000000Z",
            "20261103T100000.000000Z-10",
            "20261103T110000.000000Z",
            "20261103T120000.000000Z",
            "story.md",
        ]
    );
    s.remove();
}

/// The folders left in `dir`, sorted.
fn left_in(dir: &Path) -> Vec<String> {
    let mut left: Vec<String> =
        fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    left
}

#[test]
fn passes_and_failures_are_pruned_apart() {
    let s = TestScratch::new();
    let id = s.root();
    let folder = |name: &str, file: &str| {
        fs::create_dir(id.join(name)).unwrap();
        fs::write(id.join(name).join(file), "x").unwrap();
    };
    // Two old failures, then many newer passes, as a --repeat with an
    // early failure leaves them.
    folder("20261103T090000.000000Z", "report.json");
    folder("20261103T090001.000000Z", "report.json");
    for i in 0..8 {
        folder(&format!("20261103T1000{i:02}.000000Z"), PASS_SUMMARY);
    }
    // Neither kind's: never pruned by either.
    fs::create_dir(id.join("20261103T080000.000000Z")).unwrap();
    fs::create_dir(id.join(".writing-20261103T080000.000000Z-1-0")).unwrap();

    prune(id, Kind::Pass, 3);
    prune(id, Kind::Failure, 3);
    assert_eq!(
        left_in(id),
        [
            ".writing-20261103T080000.000000Z-1-0",
            "20261103T080000.000000Z",
            "20261103T090000.000000Z",
            "20261103T090001.000000Z",
            "20261103T100005.000000Z",
            "20261103T100006.000000Z",
            "20261103T100007.000000Z",
        ],
        "the passes never pruned the failures"
    );
    prune(id, Kind::Failure, 1);
    assert!(!id.join("20261103T090000.000000Z").exists() && id.join("20261103T100005.000000Z").exists());
    // A folder with both files is a failure report, never a pass.
    assert!(Kind::Failure.counts(&id.join("20261103T090001.000000Z")));
    fs::write(id.join("20261103T090001.000000Z").join(PASS_SUMMARY), "x").unwrap();
    assert!(!Kind::Pass.counts(&id.join("20261103T090001.000000Z")));
    assert_eq!((Kind::Failure.kept(), Kind::Pass.kept()), (REPORTS_KEPT, PASSES_KEPT));
    assert_eq!((REPORTS_KEPT, PASSES_KEPT), (5, 5));
    s.remove();
}

#[test]
fn a_run_removes_the_story_and_summary_earlier_versions_shared() {
    let s = TestScratch::new();
    let home = made(&s, "studio");
    let root = s.root().join("reports");
    let id = root.join("S-980");
    let stale = || {
        fs::create_dir_all(&id).unwrap();
        for old in OLD_SHARED {
            fs::write(id.join(old), "from an old run").unwrap();
        }
    };
    stale();
    let mut passed = failed_run(&home, &["demo"]);
    (passed.passed, passed.failure) = (true, None);
    let pass = write_pass(&root, &passed, SystemTime::now()).unwrap();
    assert_eq!(left_in(&id), [pass.file_name().unwrap().to_str().unwrap()], "a pass removes them");
    stale();
    let fail = write_failure(&root, &NOTHING, &failed_run(&home, &["demo"]), SystemTime::now()).unwrap();
    for old in OLD_SHARED {
        assert!(!id.join(old).exists(), "a failure removes {old}");
    }
    assert!(pass.is_dir() && fail.is_dir());
}

#[test]
fn a_pass_folder_is_private_and_holds_its_story_and_summary() {
    let s = TestScratch::new();
    let home = made(&s, "studio");
    let mut o = failed_run(&home, &["demo"]);
    (o.passed, o.failure) = (true, None);
    let root = s.root().join("reports");
    let started = UNIX_EPOCH + Duration::from_secs(1_793_716_201);
    let dir = write_pass(&root, &o, started).unwrap();
    assert_eq!(dir.parent(), Some(root.join("S-980").as_path()));
    assert!(report_order(dir.file_name().unwrap().to_str().unwrap()).is_some(), "{}", dir.display());
    assert_eq!(left_in(&dir), ["story.md", PASS_SUMMARY]);
    assert_eq!(fs::read_to_string(dir.join("story.md")).unwrap(), "# S-980: nothing\n");
    assert_eq!(
        fs::read_to_string(dir.join(PASS_SUMMARY)).unwrap(),
        "2026-11-03T14:30:01.000000Z pass S-980 nothing 1.000 s\n"
    );
    assert_eq!((mode(&dir), mode(&dir.join("story.md")), mode(&dir.join(PASS_SUMMARY))), (0o700, 0o600, 0o600));

    // One that can't be published leaves nothing behind.
    let refused = |_: &Path, _: &Path, _: &str| -> Result<PathBuf> { bail!("no room") };
    let e = write_pass_with(&root, &o, started, refused).unwrap_err();
    assert_eq!(format!("{e:#}"), "no room");
    assert_eq!(left_in(&root.join("S-980")), [dir.file_name().unwrap().to_str().unwrap()]);
    s.remove();
}

#[test]
fn a_name_collision_gets_the_next_suffix() {
    let s = TestScratch::new();
    let id = s.root();
    let stamp = "20261103T100000.000000Z";
    let mut got = Vec::new();
    for i in 0..3 {
        let stage = id.join(format!(".writing-{i}"));
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("report.json"), "{}").unwrap();
        got.push(publish(&stage, id, stamp).unwrap());
    }
    let names: Vec<_> = got.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect();
    assert_eq!(names, [stamp, &format!("{stamp}-1"), &format!("{stamp}-2")]);
    s.remove();
}

#[test]
fn home_copies_skip_sockets_links_and_big_files() {
    let s = TestScratch::new();
    let home = made(&s, "studio");
    let out = made(&s, "copy");
    fs::write(home.join("small"), "hi").unwrap();
    fs::write(home.join("big"), vec![b'x'; (LIMITS.file + 1) as usize]).unwrap();
    let mut log = vec![b'a'; LIMITS.file as usize];
    log.extend_from_slice(b"the end\n");
    fs::write(home.join("daemon.log"), &log).unwrap();
    fs::write(home.join("daemon.timed.log"), &log).unwrap();
    std::os::unix::fs::symlink("/etc/passwd", home.join("link")).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(home.join("daemon.sock")).unwrap();
    fs::create_dir(home.join("sub")).unwrap();
    fs::write(home.join("sub").join("inner"), "in").unwrap();

    let mut copy = HomeCopy::new(LIMITS);
    copy.tree(&home, &out, Path::new(""), 0);
    assert_eq!(fs::read_to_string(out.join("small")).unwrap(), "hi");
    assert_eq!(fs::read_to_string(out.join("sub").join("inner")).unwrap(), "in");
    for name in ["daemon.log", "daemon.timed.log"] {
        let copied_log = fs::read(out.join(name)).unwrap();
        assert_eq!(copied_log.len() as u64, LIMITS.file, "{name}");
        assert!(copied_log.ends_with(b"the end\n"), "{name} keeps its end");
    }
    for gone in ["big", "link", "daemon.sock"] {
        assert!(fs::symlink_metadata(out.join(gone)).is_err(), "{gone} was copied");
    }
    let why = |p: &str| copy.skipped.iter().find(|s| s.path == p).map(|s| s.why.clone()).unwrap_or_default();
    assert!(why("big").contains("over the 4 MiB limit"), "{}", why("big"));
    assert!(why("daemon.log").contains("only its last"), "{}", why("daemon.log"));
    assert!(why("link").contains("symbolic link"), "{}", why("link"));
    assert_eq!(why("daemon.sock"), "a socket");
    s.remove();
}

#[test]
fn file_names_are_safe_and_unique() {
    let mut used = BTreeSet::from(["report.json".to_string()]);
    assert_eq!(unique(&mut used, "alice"), "alice");
    assert_eq!(unique(&mut used, "alice"), "alice-2");
    assert_eq!(unique(&mut used, "report.json"), "report.json-2");
    assert_eq!(unique(&mut used, "../up"), "_.._up");
    assert_eq!(unique(&mut used, ""), "_");
    assert_eq!(unique(&mut used, "a b/c"), "a_b_c");
    // Case-insensitive filesystems: `Pair` and `pair` mustn't share a file.
    assert_eq!(unique(&mut used, "Pair"), "Pair");
    assert_eq!(unique(&mut used, "pair"), "pair-2");
    assert_eq!(unique(&mut used, "PAIR"), "PAIR-3");
    assert_eq!(unique(&mut used, "Report.JSON"), "Report.JSON-3");
}

#[test]
fn long_names_are_cut_short_and_stay_apart() {
    let long = "t".repeat(250);
    let name = file_name(&long);
    assert_eq!(name.len(), MAX_NAME, "{name}");
    assert!(name.starts_with(&"t".repeat(55)), "{name}");
    assert_eq!(name, file_name(&long), "the same name gives the same file name");
    let other = file_name(&format!("{long}u"));
    assert_ne!(name, other, "two long names that start the same stay apart");
    assert_eq!(other.len(), MAX_NAME);
    assert_eq!(file_name(&"t".repeat(MAX_NAME)), "t".repeat(MAX_NAME), "a name that fits is kept");
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn nothing(_: &mut crate::World) -> crate::ScenarioFuture<'_> {
    Box::pin(async { Ok(()) })
}

static NOTHING: Scenario = Scenario { id: "S-980", name: "nothing", tags: &[], story: "nothing", run: nothing };

/// A failed run with one person who saw `terminals`, on a machine whose home is `home`.
fn failed_run(home: &Path, terminals: &[&str]) -> Outcome {
    use crate::transcript::{ScreenRecord, Transcript};
    let screen = |t: &&str| ScreenRecord {
        terminal: t.to_string(),
        size: (80, 24),
        text: format!("in {t}"),
        styled: format!("\x1b[1min {t}").into_bytes(),
        titles: vec![(Duration::from_millis(5), format!("title of {t}"))],
        presence: Vec::new(),
        ended: None,
    };
    let transcript = Transcript {
        title: "S-980: nothing".into(),
        steps: vec![Step {
            who: "alice".into(),
            what: "sees \"x\" in demo".into(),
            at: Duration::ZERO,
            took: Some(Duration::from_millis(500)),
            result: StepResult::Failed("expected: alice sees \"x\" in demo\nstill not so".into()),
        }],
        machines: vec![MachineRecord {
            name: "studio".into(),
            mode: Mode::Process,
            home: home.to_path_buf(),
            log: Some(home.join("daemon.log")),
            pid: None,
            binary: None,
            binary_modified: None,
        }],
        people: vec![PersonRecord {
            name: "alice".into(),
            machine: "studio".into(),
            role: yori_proto::Role::Owner,
            client: ClientKind::Protocol,
            screens: terminals.iter().map(screen).collect(),
            app: None,
        }],
        root: PathBuf::new(),
        net: crate::NetRecord::default(),
        programs: Vec::new(),
    };
    Outcome {
        id: "S-980",
        name: "nothing",
        passed: false,
        pending: None,
        skipped: None,
        failure: Some("expected: alice sees \"x\" in demo\nstill not so".into()),
        took: Duration::from_secs(1),
        transcript,
        story: "# S-980: nothing\n".into(),
        story_path: None,
        report_dir: None,
    }
}

fn read_json(path: &Path) -> serde_json::Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn a_report_that_cant_be_published_leaves_no_staging_folder() {
    let s = TestScratch::new();
    let home = made(&s, "studio");
    let o = failed_run(&home, &["demo"]);
    let root = s.root().join("reports");
    let refused = |_: &Path, _: &Path, _: &str| -> Result<PathBuf> { bail!("no room") };
    let e = write_failure_with(&root, &NOTHING, &o, SystemTime::now(), refused).unwrap_err();
    assert_eq!(format!("{e:#}"), "no room");
    let left: Vec<_> = fs::read_dir(root.join("S-980")).unwrap().collect();
    assert!(left.is_empty(), "the staging folder was removed: {left:?}");
    s.remove();
}

#[test]
fn a_file_that_cant_be_written_is_listed_and_the_rest_is_written() {
    let s = TestScratch::new();
    let home = made(&s, "studio");
    fs::write(home.join("daemon.log"), "listening\n").unwrap();
    let dir = made(&s, "report");
    // Something already where alice's folder goes: none of her files can be written.
    fs::write(dir.join("alice"), "in the way").unwrap();
    fill(&dir, &NOTHING, &failed_run(&home, &["demo"]), SystemTime::now()).unwrap();

    let r = read_json(&dir.join("report.json"));
    assert_eq!(fs::read_to_string(dir.join("story.md")).unwrap(), "# S-980: nothing\n");
    assert_eq!(r["failed_step"]["expected"], "alice sees \"x\" in demo", "{r:#}");
    let alice = &r["people"][0];
    assert!(alice["dir"].is_null() && alice["titles"].is_null() && alice["presence"].is_null(), "{r:#}");
    assert!(alice["screens"][0]["text"].is_null() && alice["screens"][0]["ansi"].is_null(), "{r:#}");
    let skipped: Vec<String> = r["skipped"].as_array().unwrap().iter().map(|s| s["path"].to_string()).collect();
    for path in ["alice", "alice/demo.screen.txt", "alice/demo.screen.ansi", "alice/titles.txt"] {
        assert!(skipped.contains(&format!("{path:?}")), "{path} isn't listed: {skipped:?}");
    }
    assert!(r["skipped"][0]["why"].as_str().unwrap().starts_with("couldn't be made"), "{r:#}");
    // The machine is still copied.
    assert_eq!(r["machines"][0]["daemon_log"], "studio/daemon.log", "{r:#}");
    assert_eq!(fs::read_to_string(dir.join("studio/daemon.log")).unwrap(), "listening\n");
    s.remove();
}

#[test]
fn long_and_differently_cased_terminal_names_each_get_their_files() {
    let s = TestScratch::new();
    let home = made(&s, "studio");
    let dir = made(&s, "report");
    let long = "t".repeat(250);
    fill(&dir, &NOTHING, &failed_run(&home, &["Pair", "pair", &long]), SystemTime::now()).unwrap();

    let r = read_json(&dir.join("report.json"));
    assert_eq!(r["skipped"], serde_json::json!([]), "{r:#}");
    let screens = r["people"][0]["screens"].as_array().unwrap();
    let texts: Vec<&str> = screens.iter().map(|s| s["text"].as_str().unwrap()).collect();
    assert_eq!(texts[..2], ["alice/Pair.screen.txt", "alice/pair-2.screen.txt"]);
    assert!(texts[2].len() < 100, "{}", texts[2]);
    for (text, terminal) in texts.iter().zip(["Pair", "pair", long.as_str()]) {
        assert_eq!(fs::read_to_string(dir.join(text)).unwrap(), format!("in {terminal}\n"));
    }
    let titles = fs::read_to_string(dir.join("alice/titles.txt")).unwrap();
    assert!(titles.contains(&format!("\t{long}\ttitle of {long}")), "{titles}");
    s.remove();
}

#[test]
fn report_folders_and_files_are_private() {
    let s = TestScratch::new();
    let home = made(&s, "studio");
    fs::create_dir(home.join("holders")).unwrap();
    fs::write(home.join("holders").join("one"), "1").unwrap();
    let root = s.root().join("reports");
    let dir = write_failure(&root, &NOTHING, &failed_run(&home, &["demo"]), SystemTime::now()).unwrap();
    for folder in [&dir, &dir.join("alice"), &dir.join("studio"), &dir.join("studio/holders")] {
        assert_eq!(mode(folder), 0o700, "{}", folder.display());
    }
    for file in ["report.json", "story.md", "alice/demo.screen.txt", "studio/holders/one"] {
        assert_eq!(mode(&dir.join(file)), 0o600, "{file}");
    }
    s.remove();
}

#[test]
fn home_copies_stop_at_their_limits() {
    let s = TestScratch::new();
    let limits = Limits { file: 100, home: 10, entries: 5, depth: 3 };
    let copy_of = |home: &Path, out: &Path| {
        let mut copy = HomeCopy::new(limits);
        copy.tree(home, out, Path::new(""), 0);
        copy.skipped.iter().map(|s| (s.path.clone(), s.why.clone())).collect::<Vec<_>>()
    };

    // Entries: the sixth file and everything after it in that folder.
    let (home, out) = (made(&s, "many"), made(&s, "many-copy"));
    for i in 0..8 {
        fs::write(home.join(format!("f{i}")), "").unwrap();
    }
    let skipped = copy_of(&home, &out);
    assert_eq!(fs::read_dir(&out).unwrap().count(), 5);
    assert_eq!(skipped, [("f5".to_string(), "the copy stops after 5 files and folders".to_string())]);

    // Depth: a, a/b and a/b/c are copied; a/b/c's folders aren't.
    let (home, out) = (made(&s, "deep"), made(&s, "deep-copy"));
    fs::create_dir_all(home.join("a/b/c/d/e")).unwrap();
    let skipped = copy_of(&home, &out);
    assert!(out.join("a/b").is_dir() && !out.join("a/b/c").exists(), "{skipped:?}");
    assert_eq!(skipped, [("a/b/c".to_string(), "folders more than 3 deep aren't copied".to_string())]);

    // Bytes: 6 fit in the home's 10, the next 6 don't, 4 more still do.
    let (home, out) = (made(&s, "full"), made(&s, "full-copy"));
    fs::write(home.join("a"), "123456").unwrap();
    fs::write(home.join("b"), "123456").unwrap();
    fs::write(home.join("c"), "1234").unwrap();
    let skipped = copy_of(&home, &out);
    assert!(out.join("a").is_file() && !out.join("b").exists() && out.join("c").is_file());
    assert_eq!(skipped, [("b".to_string(), "6 bytes, past the 10 bytes limit for a home".to_string())]);

    assert_eq!((LIMITS.file, LIMITS.home, LIMITS.entries, LIMITS.depth), (4 << 20, 32 << 20, 2_000, 16));
    assert_eq!(size(LIMITS.home), "32 MiB");
    s.remove();
}

mod programs;
