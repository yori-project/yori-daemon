//! Typing through a connection while its path changes: one
//! line after another into a file, a person's pace apart, each to arrive
//! once and in order.

use crate::prelude::*;

/// Alice ends the file she typed into, and the shell says it holds
/// exactly the `lines` she typed, each once, in order.
pub(super) async fn every_line_arrived_once_and_in_order(alice: &Person, t: &Terminal, lines: usize) -> Result<()> {
    alice.types(t, "\x04").await?;
    alice.types(t, "awk '$0 != \"k\" NR-1 {bad=1} END {print (bad ? \"BAD\" : \"GOOD\") NR}' typed\r").await?;
    alice.sees(t, &format!("GOOD{lines}")).await
}

/// The lines Alice types while the connection moves, or its machine does.
#[derive(Default)]
pub(super) struct Typed {
    count: std::sync::atomic::AtomicUsize,
    done: std::sync::atomic::AtomicBool,
}

impl Typed {
    /// Type `k0`, `k1`, … a line at a time until told to stop: how many.
    pub(super) async fn lines(&self, alice: &Person, t: &Terminal) -> Result<usize> {
        use std::sync::atomic::Ordering::Relaxed;
        let mut typed = 0;
        while !self.done.load(Relaxed) {
            alice.types(t, &format!("k{typed}\r")).await?;
            typed += 1;
            self.count.store(typed, Relaxed);
            // A person's pace, not a wait for anything.
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Ok(typed)
    }

    /// Wait until `more` lines past those typed now have been.
    pub(super) async fn more(&self, more: usize) -> Result<()> {
        use std::sync::atomic::Ordering::Relaxed;
        let until = self.count.load(Relaxed) + more;
        let typed = || async { (self.count.load(Relaxed) >= until).then_some(()).ok_or(()) };
        yori_scenario::poll(CHECK_TIMEOUT, typed).await.map_err(|()| anyhow::anyhow!("Alice stopped typing"))
    }

    pub(super) fn stop(&self) {
        self.done.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}
