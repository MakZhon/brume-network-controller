//! Hyper delegates the actual H2 socket and per-stream work to its executor.
//! Keep that work inside the lifetime of one side of one exchange.
use hyper::rt::Executor;
use hyper_util::rt::TokioExecutor;
use tokio::sync::{mpsc, oneshot};

struct Task {
    stop: oneshot::Sender<()>,
    done: oneshot::Receiver<()>,
}

#[derive(Clone)]
pub struct Scoped(mpsc::Sender<Task>);

impl<F: Future<Output = ()> + Send + 'static> Executor<F> for Scoped {
    fn execute(&self, future: F) {
        let (stop, cancelled) = oneshot::channel();
        let (finished, done) = oneshot::channel();
        match self.0.try_send(Task { stop, done }) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Closed(_)) => return, // watchdog
            Err(mpsc::error::TrySendError::Full(_)) => panic!("unexpected task count for one GET"),
        }
        TokioExecutor::new().execute(async move {
            tokio::select! {
                biased;
                _ = cancelled => {}
                () = future => {}
            }
            // Both branches (including the socket or handler) are dropped.
            let _ = finished.send(());
        });
    }
}

pub async fn run<T>(operation: impl AsyncFnOnce(Scoped) -> T) -> T {
    // Exactly one request; registration must be synchronous for Executor.
    let (tx, mut tasks) = mpsc::channel(8);
    let result = operation(Scoped(tx)).await;
    while let Some(task) = tasks.recv().await {
        let _ = task.stop.send(());
        task.done.await.expect("Hyper task panicked");
    }
    result
}
