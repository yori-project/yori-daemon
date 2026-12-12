use super::*;
use crate::{ScenarioFuture, World};

fn nothing(_: &mut World) -> ScenarioFuture<'_> {
    Box::pin(async { Ok(()) })
}

static SHARES: Scenario =
    Scenario { id: "S-001", name: "shares", tags: &["fast", "protocol"], story: "Shares a terminal.", run: nothing };
static SHARES_CLI: Scenario =
    Scenario { id: "S-001", name: "shares_cli", tags: &["cli"], story: "shares a terminal", run: nothing };
static OTHER_STORY: Scenario =
    Scenario { id: "S-002", name: "other_story", tags: &["protocol"], story: "not the row's", run: nothing };
static TWO: Scenario = Scenario { id: "S-002", name: "two", tags: &["protocol"], story: "a story", run: nothing };
static NO_ROW: Scenario = Scenario { id: "S-009", name: "no_row", tags: &["protocol"], story: "", run: nothing };

const CATALOG_MD: &str = "# Scenarios\n\n### Ours\n\n| Id | Story | Kinds | Milestone |\n|---|---|---|---|\n\
    | S-001 | shares a terminal | protocol, cli | M2 |\n| S-002 | a story | protocol | M3 |\n\
    | S-003…004 | later | protocol | M99 |\n\n### Theirs\n\n| S-002 | a story | web | M3 |\n";

const KINDS: &[&str] = &["protocol", "cli"];

const CATALOG: &str = "docs/testing/stories.md";

const ROADMAP: &str = "docs/plans/ours.md";

fn ours<'a>(scenarios: &'a [&'static Scenario], holds: Holds<'a>, waiting: Waiting) -> EndCatalog<'a> {
    EndCatalog {
        catalog: CATALOG,
        roadmap: ROADMAP,
        section: "### Ours",
        kinds: KINDS,
        scenarios,
        holds,
        waiting,
        pending: &[],
    }
}

fn problems(scenarios: &[&'static Scenario]) -> Vec<String> {
    problems_waiting(scenarios, Waiting::NONE, "")
}

fn problems_waiting(scenarios: &[&'static Scenario], waiting: Waiting, roadmap_md: &str) -> Vec<String> {
    let docs = Docs { catalog_md: CATALOG_MD, roadmap_md };
    disagreements(&docs, &ours(scenarios, Holds::NotTagged("web"), waiting))
}

#[test]
fn scenarios_and_rows_that_match_agree() {
    assert_eq!(problems(&[&SHARES, &SHARES_CLI, &TWO]), Vec::<String>::new());
}

#[test]
fn each_disagreement_is_said() {
    let said = problems(&[&SHARES, &OTHER_STORY, &NO_ROW]);
    assert_eq!(
        said,
        [
            "S-002's story is \"not the row's\" in the code but \"a story\" in docs/testing/stories.md",
            "S-009 (no_row) has no row in docs/testing/stories.md",
            "S-001 (cli, M2) is in docs/testing/stories.md but has no scenario",
        ]
    );
}

#[test]
fn a_scenario_of_the_other_end_is_refused() {
    static ELSEWHERE: Scenario =
        Scenario { id: "S-002", name: "elsewhere", tags: &["protocol", "web"], story: "a story", run: nothing };
    assert_eq!(
        problems(&[&SHARES, &SHARES_CLI, &ELSEWHERE]),
        ["S-002 (elsewhere) is tagged `web`: it is the other end's scenario"]
    );
    assert_eq!(
        wrong_end_problems(&ours(&[&TWO], Holds::Tagged("web"), Waiting::NONE)),
        ["S-002 (two) isn't tagged `web`: it is the other end's scenario"]
    );
}

#[test]
fn a_row_of_an_unknown_kind_or_a_missing_section_is_refused() {
    assert_eq!(
        row_of("| S-001 | a story | web | M2 |", KINDS).err().unwrap(),
        "unknown client kind \"web\" in | S-001 | a story | web | M2 |"
    );
    let missing = EndCatalog { section: "### Missing", ..ours(&[], Holds::NotTagged("web"), Waiting::NONE) };
    assert_eq!(rows_of(CATALOG_MD, &missing).err().unwrap(), "docs/testing/stories.md has no \"### Missing\"");
}

#[test]
fn a_row_a_later_task_adds_waits_for_it_and_only_until_its_scenario_exists() {
    let docs = Docs { catalog_md: CATALOG_MD, roadmap_md: "" };
    let (built, with_two) = ([&SHARES, &SHARES_CLI], [&SHARES, &SHARES_CLI, &TWO]);
    let pending = |pending| EndCatalog { pending, ..ours(&built, Holds::NotTagged("web"), Waiting::NONE) };
    assert_eq!(disagreements(&docs, &pending(&[("S-002", "protocol", "T3.9")])), Vec::<String>::new());
    let end = EndCatalog { scenarios: &with_two, ..pending(&[("S-002", "protocol", "T3.9")]) };
    assert_eq!(disagreements(&docs, &end), ["S-002 (protocol) exists now: remove it from PENDING (T3.9)"]);
    assert_eq!(
        disagreements(&docs, &pending(&[("S-002", "protocol", "T3.9"), ("S-003", "protocol", "T99.1")])),
        ["PENDING lists S-003 (protocol, T99.1), but no built milestone's row has it"]
    );
}

#[test]
fn a_range_covers_each_id_in_it() {
    let row = row_of("| S-026…028 | a story | protocol | M3 |", KINDS).unwrap();
    assert!(row.covers("S-026") && row.covers("S-028") && !row.covers("S-029"));
}

#[test]
fn an_end_checks_each_scenario_it_lets_wait_even_one_whose_id_the_other_end_holds_too() {
    // S-002 has a row in both sections, as an id both ends hold does.
    let waiting = Waiting { unbuilt: &[("T5.6", "the sidebar")], may_pend: &[("S-002", &["T5.6"])] };
    let roadmap = "- **T5.6 The sidebar.** Planned.\n";
    assert_eq!(problems_waiting(&[&SHARES, &SHARES_CLI, &TWO], waiting, roadmap), Vec::<String>::new());
    let built = Waiting { unbuilt: &[], may_pend: &[("S-002", &["T5.6"])] };
    assert_eq!(
        problems_waiting(&[&SHARES, &SHARES_CLI, &TWO], built, roadmap),
        ["MAY_PEND lets S-002 wait for [\"T5.6\"], all built now: take it out"]
    );
    let not_ours = Waiting { unbuilt: &[("T5.6", "the sidebar")], may_pend: &[("S-002", &["T5.6"])] };
    assert_eq!(
        problems_waiting(&[&SHARES, &SHARES_CLI], not_ours, roadmap),
        [
            "S-002 (protocol, M3) is in docs/testing/stories.md but has no scenario",
            "MAY_PEND lists S-002, which isn't a scenario of this end"
        ]
    );
}

#[test]
fn a_task_left_unbuilt_is_one_the_ends_roadmap_has_and_does_not_mark_built() {
    let waiting = Waiting { unbuilt: &[("T5.6", "the sidebar"), ("T5.7", "the strip")], may_pend: &[] };
    let roadmap = "- **T5.6 The sidebar.** **Built**: drawn.\n";
    assert_eq!(
        problems_waiting(&[&SHARES, &SHARES_CLI, &TWO], waiting, roadmap),
        [
            "UNBUILT lists T5.6, but docs/plans/ours.md marks it built: take it out of UNBUILT",
            "UNBUILT lists T5.7 (the strip), which docs/plans/ours.md has no entry for",
        ]
    );
}
