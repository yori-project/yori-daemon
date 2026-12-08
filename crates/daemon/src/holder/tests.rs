//! The holder's tests: the daemons' pids it spares.

use super::serve::{MOST_SPARED, Spare, running, spare_if};
use std::sync::{Arc, Mutex};

#[test]
fn the_daemons_spared_are_few_and_never_ones_that_exited() {
    // No real processes (forking here would hold other tests' locks):
    // pids 1000 and up "run", 999 has exited.
    let spared: Spare = Arc::new(Mutex::new(Vec::new()));
    let runs = |p: u32| p >= 1000;
    spare_if(&spared, 999, runs);
    spare_if(&spared, 1000, runs);
    assert_eq!(*spared.lock().unwrap(), [1000], "one that exited is dropped");
    spare_if(&spared, 1000, runs);
    assert_eq!(*spared.lock().unwrap(), [1000], "never twice");
    for pid in 1001..1030 {
        spare_if(&spared, pid, runs);
    }
    let newest: Vec<u32> = (1030 - MOST_SPARED as u32..1030).collect();
    assert_eq!(*spared.lock().unwrap(), newest, "only the newest are kept");
    // Our own process runs, as far as the real check goes.
    assert!(running(std::process::id()));
}
