//! The steps in report.json: every step of the run, and the one it failed at
//! with what was expected and what was seen.

use super::seconds;
use crate::transcript::{Step, StepResult};
use serde::Serialize;

/// The step the run failed at: the first failed one, or else the one
/// still running when the run was stopped.
pub(super) fn failed_step(steps: &[Step]) -> Option<FailedStepJson> {
    let (index, step) = steps
        .iter()
        .enumerate()
        .find(|(_, s)| matches!(s.result, StepResult::Failed(_)))
        .or_else(|| steps.iter().enumerate().rfind(|(_, s)| s.result == StepResult::Running))?;
    let expected_by_default = format!("{} {}", step.who, step.what);
    let (result, expected, seen) = match &step.result {
        StepResult::Failed(why) => {
            let (expected, seen) = match why.split_once('\n') {
                Some((first, rest)) if first.starts_with("expected: ") => {
                    (first.trim_start_matches("expected: ").to_string(), rest.to_string())
                }
                None if why.starts_with("expected: ") => {
                    (why.trim_start_matches("expected: ").to_string(), String::new())
                }
                _ => (expected_by_default, why.clone()),
            };
            ("failed", expected, seen)
        }
        _ => ("running", expected_by_default, "still waiting when the run stopped".to_string()),
    };
    Some(FailedStepJson {
        index: index + 1,
        who: step.who.clone(),
        what: step.what.clone(),
        result,
        expected,
        seen,
        at_seconds: seconds(step.at),
        seconds: step.took.map(seconds),
    })
}

#[derive(Serialize)]
pub(super) struct FailedStepJson {
    index: usize,
    who: String,
    what: String,
    result: &'static str,
    expected: String,
    seen: String,
    at_seconds: f64,
    seconds: Option<f64>,
}

#[derive(Serialize)]
pub(super) struct StepJson {
    index: usize,
    who: String,
    what: String,
    result: &'static str,
    at_seconds: f64,
    seconds: Option<f64>,
    failure: Option<String>,
}

impl StepJson {
    pub(super) fn of(i: usize, s: &Step) -> StepJson {
        let (result, failure) = match &s.result {
            StepResult::Passed => ("passed", None),
            StepResult::Running => ("running", None),
            StepResult::Failed(why) => ("failed", Some(why.clone())),
        };
        StepJson {
            index: i + 1,
            who: s.who.clone(),
            what: s.what.clone(),
            result,
            at_seconds: seconds(s.at),
            seconds: s.took.map(seconds),
            failure,
        }
    }
}
