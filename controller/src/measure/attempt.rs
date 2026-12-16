//! Stop the read inside the driver scope. Cleanup must still be awaited.
use super::probe::{Budget, Problem, Progress, Reading, Target};
use axum::http::Version;
use std::future::pending;
use tokio::{
    sync::oneshot,
    time::{Duration, Instant, timeout_at},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stop {
    Cancelled,
    BudgetExpired,
}

#[derive(Debug)]
pub(super) enum Attempt {
    Finished(Reading),
    Interrupted {
        reason: Stop,
        target: Target,
        elapsed: Duration,
        progress: Progress,
    },
}

impl Attempt {
    pub fn reading(&self) -> Option<&Reading> {
        match self {
            Self::Finished(r) => Some(r),
            Self::Interrupted { .. } => None,
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Limits {
    pub by: Option<Instant>,
    pub cancel_on_prefix: bool,
}

impl Limits {
    pub async fn observe(
        self,
        budget: Budget,
        target: Target,
        version: Version,
        prefix: oneshot::Sender<()>,
        exchange: impl AsyncFnOnce(&mut Progress, oneshot::Sender<()>) -> Result<(), Problem>,
    ) -> Attempt {
        let mut progress = Progress::new(version);
        let (cancel, mut received) = oneshot::channel();
        let signal = if self.cancel_on_prefix {
            cancel
        } else {
            prefix
        };
        let expired = || self.by.is_some_and(|by| Instant::now() >= by);
        let limit = async {
            match self.by {
                Some(by) => tokio::time::sleep_until(by).await,
                None => pending().await,
            }
        };
        let result = if expired() {
            Err(Stop::BudgetExpired)
        } else {
            let read = timeout_at(budget.total_by, exchange(&mut progress, signal));
            tokio::select! {
                biased;
                () = limit => Err(Stop::BudgetExpired),
                Ok(()) = &mut received, if self.cancel_on_prefix => Err(Stop::Cancelled),
                result = read => {
                    // A ready read can signal cancellation in this same poll.
                    if self.cancel_on_prefix && received.try_recv().is_ok() {
                        Err(Stop::Cancelled)
                    } else {
                        Ok(result.unwrap_or(Err(Problem::Deadline)))
                    }
                }
            }
        };
        // Check the actual finish timestamp, not just timer readiness before
        // polling. This also covers a read that crossed the deadline in poll.
        let (reason, elapsed, progress) = match result {
            Ok(result) => {
                let r = budget.finish(target, progress, result);
                if self.by.is_none_or(|by| budget.start + r.elapsed < by) {
                    return Attempt::Finished(r);
                }
                (Stop::BudgetExpired, r.elapsed, r.progress)
            }
            Err(reason) => (reason, budget.start.elapsed(), progress),
        };
        Attempt::Interrupted {
            reason,
            target,
            elapsed,
            progress,
        }
    }
}

#[tokio::test(start_paused = true)]
async fn outer_expiry_drops_pending_read_and_joins_registered_driver() {
    use super::{driver, server::WATCHDOG};
    use hyper::rt::Executor;
    use tokio::time::timeout;

    let remaining = Duration::from_millis(200);
    let limits = Limits {
        by: Some(Instant::now() + remaining),
        cancel_on_prefix: false,
    };
    let (release, worker) = oneshot::channel::<()>();
    let (resume, body) = oneshot::channel::<()>();
    let result = timeout(
        WATCHDOG,
        driver::run(async |scope| {
            let (started, running) = oneshot::channel();
            scope.execute(async move {
                started.send(()).unwrap();
                worker.await.unwrap();
            });
            running.await.unwrap();
            let (prefix, _) = oneshot::channel();
            limits
                .observe(
                    Budget::phased(Duration::from_secs(1)),
                    Target::Media,
                    Version::HTTP_2,
                    prefix,
                    async |_, _| {
                        body.await.unwrap();
                        Ok(())
                    },
                )
                .await
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(result, Attempt::Interrupted { reason: Stop::BudgetExpired, elapsed, .. } if elapsed == remaining)
    );
    assert!(resume.is_closed() && release.is_closed());
}
