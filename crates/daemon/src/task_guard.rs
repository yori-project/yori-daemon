//! Tasks with an owner: each aborted when its guard is dropped, so no task
//! outlives what started it.

use tokio::task::JoinHandle;

/// A task that is aborted when this is dropped, so every task has an owner.
pub(crate) struct TaskGuard(JoinHandle<()>);

impl TaskGuard {
    pub fn spawn(f: impl Future<Output = ()> + Send + 'static) -> TaskGuard {
        TaskGuard(tokio::spawn(f))
    }

    /// As [`TaskGuard::spawn`], on `runtime`.
    pub fn on(runtime: &tokio::runtime::Handle, f: impl Future<Output = ()> + Send + 'static) -> TaskGuard {
        TaskGuard(runtime.spawn(f))
    }

    pub fn is_finished(&self) -> bool {
        self.0.is_finished()
    }

    /// Wait for the task to end by itself.
    pub async fn wait(&mut self) {
        let _ = (&mut self.0).await;
    }

    /// Stop the task, and wait until it has stopped.
    pub async fn stop(&mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for TaskGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}
