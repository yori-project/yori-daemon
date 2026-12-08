//! The limits' tests: the cap, the user manager found, the slice's memory
//! guard, `RLIMIT_NPROC` blocked or set, and terminals' cgroups.

use super::cgroups::is_terminal_cgroup;
use super::systemd::{is_slice_name, is_yori_slice, memory_max_in, memory_max_set_by};
use super::*;
use std::ffi::OsString;
use std::path::Path;
use yori_proto::ProcessCap;

#[test]
fn a_cap_can_only_be_lowered() {
    assert_eq!(checked_cap(32), 32);
    assert_eq!(checked_cap(0), 1);
    assert_eq!(checked_cap(1 << 20), PROCESS_CAP);
}

#[test]
fn a_memory_max_is_read_from_the_slice_section_only_and_the_last_one_wins() {
    // What `systemctl --user set-property --runtime … MemoryMax=infinity` writes.
    let runtime = "# This is a drop-in unit file extension, created via \"systemctl set-property\"\n\
                   # or an equivalent operation. Do not edit.\n[Slice]\nMemoryMax=infinity\n";
    assert_eq!(memory_max_in(runtime).as_deref(), Some("infinity"));
    assert_eq!(memory_max_in("[Slice]\nTasksMax=64\n"), None, "another setting is no MemoryMax");
    assert_eq!(memory_max_in("[Slice]\nMemoryMax=2G\n MemoryMax = 4G \n").as_deref(), Some("4G"));
    assert_eq!(memory_max_in("[Slice]\nMemoryMax=2G\nMemoryMax=\n").as_deref(), Some(""), "undone");
    assert_eq!(memory_max_in("[Unit]\nMemoryMax=2G\n[Slice]\nCPUWeight=10\n"), None, "not in [Slice]");
}

#[test]
fn slice_names_are_checked() {
    for good in ["yori.slice", "yori_tests-ab12.slice", "a.b:c.slice"] {
        assert!(is_slice_name(good), "{good}");
    }
    for bad in ["yori", ".slice", "-.slice", "a--b.slice", "a b.slice", "a/b.slice", "yori-.slice", "x.scope"] {
        assert!(!is_slice_name(bad), "{bad}");
    }
    assert!(is_yori_slice("yori.slice") && is_yori_slice("yori_tests-ab.slice"));
    for other in ["app.slice", "user.slice", "background.slice"] {
        assert!(is_slice_name(other) && !is_yori_slice(other), "{other}");
    }
    let app = |k: &str| (k == SLICE_VAR).then(|| OsString::from("app.slice"));
    assert!(Systemd::find(app).unwrap_err().contains("Yori's own"));
}

#[test]
fn no_runtime_dir_means_no_systemd_and_says_why() {
    let none = Systemd::find(|_| None).unwrap_err();
    assert!(none.contains("XDG_RUNTIME_DIR") || none.contains("has no cgroups"), "{none}");
    let empty = std::env::temp_dir();
    let env = |k: &str| (k == "XDG_RUNTIME_DIR").then(|| empty.clone().into_os_string());
    assert!(Systemd::find(env).is_err());
    let bad = |k: &str| (k == SLICE_VAR).then(|| OsString::from("../etc"));
    assert!(Systemd::find(bad).unwrap_err().contains("isn't a systemd slice name"));
}

#[test]
fn only_a_yori_terminals_cgroup_is_ever_killed_by_path() {
    let good = Path::new("/sys/fs/cgroup/user.slice/u/yori.slice/yori-holder-ab.scope/terminal-1-cd");
    assert!(is_terminal_cgroup(good));
    // An exec's, too.
    assert!(is_terminal_cgroup(Path::new("/sys/fs/cgroup/u/yori.slice/yori-holder-ab.scope/exec-2-cd")));
    for bad in [
        "/sys/fs/cgroup/user.slice/u/app.slice/x.scope/terminal-1",
        "/sys/fs/cgroup/user.slice/u/app.slice/x.scope/exec-1",
        "/sys/fs/cgroup/yori-holder-ab.scope/outside",
        "/sys/fs/cgroup/yori-holder-ab.scope/holder",
        "/tmp/yori-holder-ab.scope/terminal-1",
        "/sys/fs/cgroup/yori-holder-ab.scope/../terminal-1",
        "sys/fs/cgroup/yori-holder-ab.scope/terminal-1",
    ] {
        assert!(!is_terminal_cgroup(Path::new(bad)), "{bad}");
        assert!(kill_terminal_cgroup(Path::new(bad)).is_err(), "{bad}");
    }
}

#[test]
fn the_rlimit_is_the_cap_or_lower() {
    let (soft, hard) = nproc_limit(32).unwrap();
    assert!(soft <= 32 && hard <= 32 && soft <= hard, "{soft} {hard}");
    let (soft, _) = nproc_limit(PROCESS_CAP).unwrap();
    assert!(soft <= libc::rlim_t::from(PROCESS_CAP));
}

#[test]
fn a_user_already_near_the_per_user_cap_gets_none_and_is_told_why() {
    // Near: within an eighth (512 of 4096), or over.
    assert!(!too_close(0, 4096) && !too_close(3583, 4096));
    assert!(too_close(3584, 4096) && too_close(4096, 4096) && too_close(10_000, 4096));
    assert!(!too_close(27, 32) && too_close(28, 32));

    // Counts given, never processes started.
    let (soft, hard) = nproc_limit(32).unwrap();
    let far = rlimit_cap(32, "no cgroup", Some(0));
    assert_eq!(far, (ProcessCap::Rlimit { max: soft, why: "no cgroup".into() }, Some((soft, hard))));
    let (cap, nproc) = rlimit_cap(32, "no cgroup", Some(soft));
    let why = format!("you already run {soft} {} (a per-user cap of {soft} would block you)", imp::COUNTED);
    assert_eq!((cap, nproc), (ProcessCap::None { why: why.clone() }, None), "nothing is set");
    assert_eq!(blocked(32, Some(soft)).map(|b| b.why()), Some(why));
    // Not counted (it couldn't be): the cap is set, as before.
    assert!(matches!(rlimit_cap(32, "no cgroup", None), (ProcessCap::Rlimit { .. }, Some(_))));
    assert_eq!(blocked(32, None), None);
}

#[test]
fn a_memory_max_in_the_slice_s_own_unit_file_counts_and_drop_ins_apply_after_it() {
    let dir = std::env::temp_dir().join(format!("yori-unit-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("yori.slice.d")).unwrap();
    let unit = dir.join("yori.slice");
    std::fs::write(&unit, "[Unit]\nDescription=Yori\n\n[Slice]\nMemoryMax=3G\n").unwrap();
    let tasks = dir.join("yori.slice.d/50-TasksMax.conf");
    std::fs::write(&tasks, "[Slice]\nTasksMax=64\n").unwrap();
    let undo = dir.join("yori.slice.d/60-MemoryMax.conf");
    std::fs::write(&undo, "[Slice]\nMemoryMax=\n").unwrap();
    let show = |drop_ins: &[&Path]| {
        let paths: Vec<String> = drop_ins.iter().map(|p| p.display().to_string()).collect();
        format!("FragmentPath={}\nDropInPaths={}", unit.display(), paths.join(" "))
    };

    // A unit file of the user's own (`systemctl --user edit --full`):
    // its MemoryMax counts, and another drop-in leaves it alone.
    assert_eq!(memory_max_set_by(&show(&[])).as_deref(), Some("3G"));
    assert_eq!(memory_max_set_by(&show(&[&tasks])).as_deref(), Some("3G"));
    // A later drop-in that empties it undoes it.
    assert_eq!(memory_max_set_by(&show(&[&tasks, &undo])), None);
    // No unit file, no drop-in: nobody set one.
    assert_eq!(memory_max_set_by("FragmentPath=\nDropInPaths="), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_users_own_lower_limit_is_said_to_still_apply() {
    // Their own RLIMIT_NPROC of 2048, below Yori's 4096, and 2000 running.
    let b = blocked_with(4096, Some((2048, 2048)), Some(2000)).unwrap();
    assert_eq!(b, Blocked { tasks: 2000, soft: 2048, own: Some(2048) });
    let why = b.why();
    assert!(why.starts_with("your own per-user limit of 2048 still applies (you already run 2000"), "{why}");
    assert!(!why.contains("no process cap"), "{why}");
    // At Yori's own cap, it is Yori's that would block them: none is set.
    let b = blocked_with(4096, Some((4096, 4096)), Some(4000)).unwrap();
    assert_eq!(b.own, None);
    assert!(b.why().contains("(a per-user cap of 4096 would block you)"), "{}", b.why());
    // Far from their own limit: nothing to say.
    assert_eq!(blocked_with(4096, Some((2048, 2048)), Some(10)), None);
}

#[test]
fn the_user_s_processes_and_threads_are_counted() {
    let n = user_tasks().expect("a count from /proc");
    // This test's own threads at least, and nothing absurd.
    assert!(n >= 2, "{n}");
}
