use super::*;
use std::collections::BTreeMap;

fn tree(edges: &[(u32, u32)]) -> impl FnMut(u32) -> Vec<u32> {
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &(parent, child) in edges {
        children.entry(parent).or_default().push(child);
    }
    move |pid| children.get(&pid).cloned().unwrap_or_default()
}

#[test]
fn a_program_and_everything_descended_from_it_are_its_terminals() {
    let found = descendants(10, tree(&[(10, 11), (11, 12), (11, 13), (13, 14), (1, 99)]));
    assert_eq!(found, [10, 11, 12, 13, 14]);
}

#[test]
fn a_child_said_twice_is_one_process() {
    // Each of a process's threads lists the children it started.
    let found = descendants(10, tree(&[(10, 11), (10, 11), (11, 10)]));
    assert_eq!(found, [10, 11]);
}

#[test]
fn more_processes_than_a_terminal_may_have_fail_rather_than_tell_part() {
    let wide: Vec<(u32, u32)> = (0..10_000).map(|i| (1, 2 + i)).collect();
    let found = descendants(1, tree(&wide));
    assert!(found.len() > MAX_TERMINAL_PROCESSES, "found {}", found.len());
    let refused = at_most_a_terminals(found).unwrap_err();
    assert!(refused.to_string().contains("more than 4096 processes"), "{refused}");
    let exactly: Vec<u32> = (0..u32::try_from(MAX_TERMINAL_PROCESSES).unwrap()).collect();
    assert_eq!(at_most_a_terminals(exactly).unwrap().len(), MAX_TERMINAL_PROCESSES);
}

#[test]
fn a_cgroup_removed_holds_no_processes() {
    let gone = std::env::temp_dir().join(format!("yori-no-cgroup-{}", std::process::id()));
    assert_eq!(cgroup_processes(&gone).unwrap(), Vec::<u32>::new());
}

#[test]
fn a_program_that_ended_has_no_processes() {
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let pid = child.id();
    let program = Session::of_program(pid);
    child.wait().unwrap();
    assert_eq!(Processes::Program(program).pids().unwrap(), Vec::<u32>::new());
}

#[test]
fn a_running_program_is_found_with_its_children() {
    let mut shell = std::process::Command::new("sh").args(["-c", "sleep 30 & wait"]).spawn().unwrap();
    let program = Session::of_program(shell.id());
    let found = (0..100)
        .map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            Processes::Program(program).pids().unwrap()
        })
        .find(|pids| pids.len() == 2);
    let found = found.expect("the shell and its sleep");
    for &pid in &found {
        // SAFETY: kill has no memory effects; these are our own children.
        unsafe { libc::kill(libc::pid_t::try_from(pid).unwrap(), libc::SIGKILL) };
    }
    shell.wait().unwrap();
    assert_eq!(found[0], shell.id());
}
