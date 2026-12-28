//! What a restart says.

use super::restarted::summary;
use super::*;
use yori_proto::HolderInfo;

#[test]
fn the_summary_says_what_happened() {
    let me = build_info("0.1.2+d4e5f6a", 1, 9, 15);
    let build = yori_proto::Build { release: "0.1.2".into(), build: me.build.clone(), made: yori_proto::Made::Unsaid };
    let holder = |b: &str, current: bool| HolderInfo {
        build: b.into(),
        version: "0.1.0".into(),
        generation: 1,
        revision: 1,
        pid: Some(1),
        terminals: 1,
        current,
        problem: None,
    };
    let terminal = |n: &str| yori_proto::TerminalStatus {
        name: n.into(),
        holder: "a".into(),
        approximate: None,
        unreachable: false,
    };
    let s = DaemonStatus {
        build,
        pid: 1,
        holders: vec![holder("aaaaaaaaaaaa", false)],
        terminals: (0..7).map(|i| terminal(&i.to_string())).collect(),
        lost: vec![],
        ended: vec![],
        left_alone: vec![],
        set_aside: vec![],
    };
    assert_eq!(
        summary(&me, &s, false),
        "restarted onto 0.1.2+d4e5f6a (build aaaaaaaaaaaa); 7 terminals kept; 1 old holder draining"
    );
    assert_eq!(
        summary(&me, &s, true),
        "restarted onto 0.1.2+d4e5f6a (build aaaaaaaaaaaa) in place (pid 1); 7 terminals kept; 1 old holder draining"
    );
    let quit = yori_proto::EndedTerminal { name: "quitter".into(), code: Some(7) };
    let s = DaemonStatus { ended: vec![quit], terminals: vec![], holders: vec![], ..s };
    assert_eq!(
        summary(&me, &s, false),
        "restarted onto 0.1.2+d4e5f6a (build aaaaaaaaaaaa); 0 terminals kept; ended meanwhile: quitter (exit code 7)"
    );
}

/// `yori holders`, whose first line `yori connect` reads from another
/// machine's `yori`: its daemon line and holder lines for each sample
/// status, a blank line after each.
#[test]
fn release_prints_its_holders() {
    let mut lines = Vec::new();
    for status in yori_golden::samples::<DaemonStatus>() {
        // And again with every holder answering, as sampled, then each
        // current or draining the other way.
        let mut answering = status.clone();
        answering.holders.iter_mut().for_each(|holder| holder.problem = None);
        let mut turned = answering.clone();
        turned.holders.iter_mut().for_each(|holder| holder.current = !holder.current);
        for status in [status, answering, turned] {
            lines.extend(holders::holders_lines(&status));
            lines.push(String::new());
        }
    }
    crate::golden::folder().check("cli/holders.txt", &crate::golden::text(lines));
}

/// `yori restart --check`'s exit codes and words, each line `exit <code>:`
/// then what it says, as 0.1.1's said them: it can hand over (to stdout);
/// the running daemon is too old to (to stderr); and it refuses (to
/// stderr). Of a daemon too old, only how it is said is the same, its
/// exit code and `yori: ` before the words: 0.1.1 named one from before
/// holders, and this build names every one older than 0.1.1. A refusal's
/// words are the running daemon's own, and a daemon of this flow refuses
/// for other reasons than 0.1.1's, so of a refusal too only how it is said
/// is the same.
#[test]
fn release_says_whether_it_can_restart() {
    let running = build_info("0.1.1+a1b2c3d", 1, 9, 15);
    let me = build_info("0.1.2+d4e5f6a", 1, 9, 15);
    let said =
        yori_proto::Build { release: "0.1.1".into(), build: running.build.clone(), made: yori_proto::Made::Unsaid };
    let lines = [2, 1].map(|terminals| format!("exit 0: {}", can_hand_over(&said, terminals, &me)));
    let golden = String::from_utf8(crate::golden::folder().read("cli/restart-check.txt")).unwrap();
    let golden: Vec<&str> = golden.lines().collect();
    let (accepted, rest) = golden.split_at(lines.len());
    assert_eq!(accepted, lines);
    let (too_old, refused) = rest.split_first().expect("a line for a daemon too old");
    let older = anyhow::anyhow!("protocol 11 is not supported (this daemon speaks 1)");
    let too_old_now = format!("exit {TOO_OLD_TO_HAND_OVER}: {}", too_old_to_hand_over(&older, &me.to_string()));
    let said_alike = |line: &str| line.split_once(": yori: ").map(|(exit, _)| exit.to_owned());
    assert_eq!(said_alike(too_old), said_alike(&too_old_now), "{too_old}\n{too_old_now}");
    let refusal = format!("exit {}: {}", crate::FAILED, crate::failed_saying(&anyhow::anyhow!("a refusal")));
    let before_the_words = refusal.strip_suffix("a refusal").expect("the refusal's words come last");
    assert!(!refused.is_empty() && refused.iter().all(|line| line.starts_with(before_the_words)), "{refused:?}");
}

fn build_info(version: &str, generation: u32, holder_revision: u32, state_format: u32) -> BuildInfo {
    BuildInfo { version: version.into(), build: "aaaaaaaaaaaa".into(), generation, holder_revision, state_format }
}

/// Every kind of file the daemon's and the client's schemas declare, and
/// the trust store (JSON, which no schema declares), is a kind this build
/// says it reads as a successor, and each is said once: a kind left out
/// would keep every successor out, or be checked by no one. But for those a
/// successor needn't read.
#[test]
fn a_successor_says_every_kind_of_file_the_schemas_declare_once() {
    let mut declared = yori_daemon::declared_file_kinds();
    declared.extend(yori_client::declared_file_kinds());
    declared.retain(|kind| !yori_daemon::NEEDED_BY_NO_SUCCESSOR.contains(&kind.as_str()));
    declared.push("trust".into());
    declared.sort();
    let me = build_info("0.1.2+d4e5f6a", 1, 9, 15);
    let mut said: Vec<String> = successor(&me).files.into_iter().map(|reading| reading.kind).collect();
    said.sort();
    let mut once = said.clone();
    once.dedup();
    assert_eq!(said, once, "a kind is said twice");
    assert_eq!(said, declared);
}
