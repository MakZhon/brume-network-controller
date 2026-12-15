//! Keep Hyper and Quinn background tasks inside one exchange.
use hyper::rt::Executor;
use hyper_util::rt::TokioExecutor;
use quinn::{AsyncTimer, AsyncUdpSocket, Runtime, TokioRuntime};
use std::{io, net::UdpSocket, pin::Pin, sync::Arc, time::Instant};
use tokio::sync::{mpsc, oneshot};

struct Task {
    stop: oneshot::Sender<()>,
    done: oneshot::Receiver<()>,
}

#[derive(Clone, Debug)]
pub struct Scoped(mpsc::Sender<Task>);

// Quinn normally detaches its endpoint and connection drivers. Register them
// with the same task scope; keep Tokio's timers and UDP implementation.
impl Runtime for Scoped {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + Send>>) {
        self.execute(future);
    }

    fn new_timer(&self, at: Instant) -> Pin<Box<dyn AsyncTimer>> {
        TokioRuntime.new_timer(at)
    }

    fn now(&self) -> Instant {
        TokioRuntime.now()
    }

    fn wrap_udp_socket(&self, socket: UdpSocket) -> io::Result<Arc<dyn AsyncUdpSocket>> {
        TokioRuntime.wrap_udp_socket(socket)
    }
}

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
        task.done.await.expect("driver task panicked");
    }
    result
}
