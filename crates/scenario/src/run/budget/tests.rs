//! Tests of a run's time budget.

use super::*;

/// Time spent preparing on tokio's clock, as `machine::time_preparing`
/// keeps it on the process's: so far, the part under way included.
#[derive(Clone, Default)]
struct Preparing(std::sync::Arc<std::sync::Mutex<(Duration, Option<tokio::time::Instant>)>>);

impl Preparing {
    fn begin(&self) {
        self.0.lock().unwrap().1 = Some(tokio::time::Instant::now());
    }

    fn end(&self) {
        let mut p = self.0.lock().unwrap();
        if let Some(since) = p.1.take() {
            p.0 += since.elapsed();
        }
    }

    fn so_far(&self) -> Duration {
        let p = self.0.lock().unwrap();
        p.0 + p.1.map(|since| since.elapsed()).unwrap_or_default()
    }
}

// On a paused clock: the story's sleeps take exactly as long as they
// say, however busy the machine.
#[tokio::test(start_paused = true)]
async fn a_runs_budget_leaves_out_the_time_spent_getting_yori_ready() {
    let budget = Duration::from_millis(200);
    // Getting yori ready for longer than the budget, then a little of
    // the story: it finishes.
    let preparing = Preparing::default();
    let story = async {
        preparing.begin();
        tokio::time::sleep(Duration::from_millis(400)).await;
        preparing.end();
        tokio::time::sleep(Duration::from_millis(50)).await;
        "done"
    };
    let spent = preparing.clone();
    assert_eq!(leaving_out(budget, story, move || spent.so_far()).await, Ok("done"));
    // A story itself longer than its budget still runs out, and so
    // does one that prepared first and then ran past what is left.
    let slow = tokio::time::sleep(Duration::from_millis(400));
    let spent = preparing.clone();
    assert_eq!(leaving_out(budget, slow, move || spent.so_far()).await, Err(()));
    let story = async {
        preparing.begin();
        tokio::time::sleep(Duration::from_millis(400)).await;
        preparing.end();
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    let spent = preparing.clone();
    assert_eq!(leaving_out(budget, story, move || spent.so_far()).await, Err(()));
}
