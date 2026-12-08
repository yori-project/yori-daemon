//! The programs a run used, in its report and its story.

use super::*;

#[test]
fn each_program_the_run_used_is_said_with_its_version_and_where_it_came_from() {
    let s = TestScratch::new();
    let home = made(&s, "studio");
    let dir = made(&s, "report");
    let mut run = failed_run(&home, &["demo"]);
    run.transcript.programs = vec![crate::runner::programs::ProgramRecord {
        name: "yori".into(),
        version: "yori 0.4.38 (a1b2c3d, local build)".into(),
        from: "YORI_BIN".into(),
    }];
    fill(&dir, &NOTHING, &run, SystemTime::now()).unwrap();
    let r = read_json(&dir.join("report.json"));
    let said =
        serde_json::json!([{"name": "yori", "version": "yori 0.4.38 (a1b2c3d, local build)", "from": "YORI_BIN"}]);
    assert_eq!(r["programs"], said, "{r:#}");
    let story = crate::story::write(&run.transcript, None, Duration::ZERO);
    assert!(story.contains("Programs: yori 0.4.38 (a1b2c3d, local build) (YORI_BIN)."), "{story}");
    s.remove();
}
