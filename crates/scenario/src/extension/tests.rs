use super::*;
use std::cell::RefCell;

thread_local! {
    /// What the extensions below did, in order: each test's own, on its
    /// thread, where its world finishes or is dropped.
    static SAID: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn says(what: &str) {
    SAID.with(|said| said.borrow_mut().push(what.to_string()));
}

fn said() -> Vec<String> {
    SAID.with(|said| said.borrow().clone())
}

/// An extension that says what is done to it, and how often it was made.
#[derive(Default)]
struct First(u32);

#[derive(Default)]
struct Second;

#[derive(Default)]
struct Failing;

impl Extension for First {
    fn finish(&mut self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async {
            says("first finished");
            Ok(())
        })
    }

    fn kill_now(&mut self) {
        says("first killed");
    }
}

impl Extension for Second {
    fn finish(&mut self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async {
            says("second finished");
            Ok(())
        })
    }

    fn kill_now(&mut self) {
        says("second killed");
    }
}

impl Extension for Failing {
    fn finish(&mut self) -> BoxFuture<'_, Result<()>> {
        Box::pin(async {
            says("failing finished");
            anyhow::bail!("it couldn't finish")
        })
    }
}

#[tokio::test]
async fn each_type_is_made_once_and_the_world_finishes_them_newest_first_whatever_fails() {
    crate::end_hooks::as_the_cores_tests();
    let mut w = World::new("extensions").unwrap();
    w.extension::<First>().0 += 1;
    w.extension::<Failing>();
    w.extension::<Second>();
    w.extension::<First>().0 += 1;
    assert_eq!(w.extension::<First>().0, 2, "the same First both times");
    let finished = w.finish().await;
    assert_eq!(finished.unwrap_err().to_string(), "it couldn't finish");
    assert_eq!(said(), ["second finished", "failing finished", "first finished"]);
}

#[test]
fn a_world_dropped_unfinished_kills_them_newest_first() {
    crate::end_hooks::as_the_cores_tests();
    let mut w = World::new("extensions dropped").unwrap();
    w.extension::<First>();
    w.extension::<Second>();
    drop(w);
    assert_eq!(said(), ["second killed", "first killed"]);
}
