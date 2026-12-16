//! Two strict probes; only a sequential download has an aggregate result.
#[cfg(test)]
use super::probe::Reading;
#[cfg(any(test, feature = "lab"))]
use super::{
    attempt::Limits,
    h3_peer::{self, Fixture},
    server::{self, Mode, WATCHDOG},
    tls::{Case, Http, Lab},
};
use super::{
    attempt::{Attempt, Stop},
    probe::{Problem, Target},
};
#[cfg(test)]
use crate::health::{CheckId, Cycle, ServiceId};
use axum::http::Version;
#[cfg(test)]
use std::collections::btree_map::Entry;
#[cfg(any(test, feature = "lab"))]
use std::io::ErrorKind;
#[cfg(any(test, feature = "lab"))]
use tokio::time::timeout;
use tokio::time::{Duration, Instant};

pub(super) const TOTAL: Duration = Duration::from_secs(2);

#[cfg(any(test, feature = "lab"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Plan {
    #[allow(dead_code, reason = "Used by the standalone comparison tests")]
    Compare,
    Fallback,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Decision {
    Compare,
    Retry(Problem),
    Direct,
    Excluded(Problem),
    Stopped(Stop),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Download {
    Direct(usize),
    ViaH2(usize),
    H3Failed,
    BothFailed,
    Inconclusive,
    Stopped(Stop),
}

fn eligible(problem: Problem) -> bool {
    use Problem::*;
    matches!(
        problem,
        ConnectTimeout
            | FirstResponse
            | FirstBody
            | Idle
            | Deadline
            | ResponseReset(_)
            | RequestStopped(_)
            | PeerApplicationClose(_)
            | PeerTransportClose(_)
    )
}

fn decide(h3: &Attempt, by: Option<Instant>) -> Decision {
    let r = match h3 {
        Attempt::Finished(r) => r,
        Attempt::Interrupted { reason, .. } => return Decision::Stopped(*reason),
    };
    let Some(by) = by else {
        return Decision::Compare;
    };
    match r.result {
        Ok(()) => Decision::Direct,
        Err(e) if !eligible(e) => Decision::Excluded(e),
        Err(_) if Instant::now() >= by => Decision::Stopped(Stop::BudgetExpired),
        Err(e) => Decision::Retry(e),
    }
}

#[derive(Debug)]
pub(super) struct Report {
    pub h3: Attempt,
    pub decision: Decision,
    pub h2: Option<Attempt>,
    pub starts: Vec<(Version, Target)>,
    pub elapsed: Duration,
}

impl Report {
    pub fn download(&self) -> Option<Download> {
        let result = match self.decision {
            Decision::Compare => return None,
            Decision::Stopped(reason) => Download::Stopped(reason),
            Decision::Direct => Download::Direct(self.h3.reading().unwrap().bytes()),
            Decision::Excluded(_) => {
                if self.h3.reading().unwrap().measurement().is_some() {
                    Download::H3Failed
                } else {
                    Download::Inconclusive
                }
            }
            Decision::Retry(_) => match self.h2.as_ref().unwrap() {
                Attempt::Interrupted { reason, .. } => Download::Stopped(*reason),
                Attempt::Finished(r) if r.result.is_ok() => Download::ViaH2(r.bytes()),
                Attempt::Finished(r) if r.measurement().is_some() => Download::BothFailed,
                Attempt::Finished(_) => Download::Inconclusive,
            },
        };
        Some(result)
    }
}

#[cfg(any(test, feature = "lab"))]
pub(super) struct Experiment {
    pub target: Target,
    pub h3: Fixture,
    pub h2: Mode,
    pub quic_trust: Case,
    pub tcp_trust: Case,
    pub cancel: Option<Version>,
}

#[cfg(any(test, feature = "lab"))]
impl Experiment {
    pub fn new(target: Target, h3: Fixture, h2: Mode) -> Self {
        Self {
            target,
            h3,
            h2,
            quic_trust: Case::Trusted,
            tcp_trust: Case::Trusted,
            cancel: None,
        }
    }

    pub async fn run(self, plan: Plan) -> Report {
        timeout(WATCHDOG, Box::pin(self.execute(plan)))
            .await
            .expect("pair cleanup watchdog")
    }

    async fn execute(self, plan: Plan) -> Report {
        let start = Instant::now();
        let by = (plan == Plan::Fallback).then_some(start + TOTAL);
        let mut starts = vec![(Version::HTTP_3, self.target)];
        let (port, h3) = h3_peer::exchange(
            self.quic_trust,
            self.target,
            self.h3,
            Limits {
                by,
                cancel_on_prefix: self.cancel == Some(Version::HTTP_3),
            },
        )
        .await;
        let (decision, h2) = second(&h3, by, async |by| {
            // Count entry before bind, TLS and the HTTP handler.
            starts.push((Version::HTTP_2, self.target));
            let listener = server::bind().await;
            // TCP and UDP have independent ephemeral port spaces.
            let listener = if listener.local_addr().unwrap().port() == port {
                server::bind().await
            } else {
                listener
            };
            assert_ne!(listener.local_addr().unwrap().port(), port);
            let lab = Lab::with_http(self.tcp_trust, Http::H2);
            let result = server::h2_attempt(
                &listener,
                self.target,
                self.h2,
                &lab,
                Limits {
                    by,
                    cancel_on_prefix: self.cancel == Some(Version::HTTP_2),
                },
            )
            .await;
            if result.reading().is_some()
                || matches!(
                    result,
                    Attempt::Interrupted {
                        reason: Stop::Cancelled,
                        ..
                    }
                )
            {
                assert_eq!(
                    listener.into_std().unwrap().accept().unwrap_err().kind(),
                    ErrorKind::WouldBlock
                );
            }
            result
        })
        .await;
        let report = Report {
            h3,
            decision,
            h2,
            starts,
            elapsed: start.elapsed(),
        };
        #[cfg(test)]
        println!("{plan:?} {report:?} download={:?}", report.download());
        report
    }
}

// Even constructing the TCP lab is lazy. The closure can be invoked only once.
pub(super) async fn second(
    h3: &Attempt,
    by: Option<Instant>,
    launch: impl AsyncFnOnce(Option<Instant>) -> Attempt,
) -> (Decision, Option<Attempt>) {
    let decision = decide(h3, by);
    let h2 = match decision {
        Decision::Compare | Decision::Retry(_) => Some(launch(by).await),
        _ => None,
    };
    (decision, h2)
}

#[cfg(test)]
#[allow(dead_code, reason = "M2D.2D catalog adapter in the integration target")]
pub(super) fn insert(cycle: &mut Cycle, r: &Reading) {
    use CheckId::*;
    let key = match (r.target, r.progress.requested) {
        (Target::Page, Version::HTTP_3) => WebQuic,
        (Target::Page, Version::HTTP_2) => WebTcp,
        (Target::Api, Version::HTTP_3) => ApiQuic,
        (Target::Api, Version::HTTP_2) => ApiTcp,
        (Target::Media, Version::HTTP_3) => VideoQuic,
        (Target::Media, Version::HTTP_2) => VideoTcp,
        other => panic!("unexpected paired probe: {other:?}"),
    };
    if let Some(m) = r.measurement() {
        let Entry::Vacant(slot) = cycle.checks.entry((ServiceId::Youtube, key)) else {
            panic!("duplicate {key:?}");
        };
        slot.insert(m);
    }
}

#[cfg(test)]
#[allow(dead_code, reason = "M2D.2D catalog adapter in the integration target")]
pub(super) fn assemble(mut cycle: Cycle, reports: &[&Report]) -> Option<Cycle> {
    for r in reports {
        for attempt in std::iter::once(&r.h3).chain(&r.h2) {
            match attempt {
                Attempt::Finished(reading) => insert(&mut cycle, reading),
                Attempt::Interrupted {
                    reason: Stop::Cancelled,
                    ..
                } => return None,
                Attempt::Interrupted {
                    reason: Stop::BudgetExpired,
                    ..
                } => {}
            }
        }
    }
    Some(cycle)
}

#[test]
fn retry_allowlist_is_closed() {
    use Problem::*;
    let cancelled = h3::error::Code::H3_REQUEST_CANCELLED;
    for e in [
        ConnectTimeout,
        FirstResponse,
        FirstBody,
        Idle,
        Deadline,
        ResponseReset(cancelled),
        RequestStopped(cancelled),
        PeerApplicationClose(261),
        PeerTransportClose(0),
    ] {
        assert!(eligible(e), "{e:?}");
    }
    for e in [
        Connect,
        TlsTimeout,
        TlsInterrupted(ErrorKind::ConnectionReset),
        UntrustedCa,
        WrongName,
        Expired,
        Handshake,
        LocalQuicHandshake(0x130),
        PeerQuicHandshake(0x178),
        MissingAlpn,
        NoCommonAlpn,
        HttpVersion,
        Http,
        Status,
        StreamReset(h2::Reason::CANCEL),
        BrokenBody,
        BrokenTrailers,
        AmbiguousH3End,
        InvalidLength,
        ShortBody,
        TooLarge,
        WrongContent,
    ] {
        assert!(!eligible(e), "{e:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn shared_deadline_before_during_and_exactly_at_h2_completion() {
    use super::probe::{Budget, Progress};
    use futures_util::FutureExt;
    use tokio::{sync::oneshot, time::advance};

    let remaining = Duration::from_millis(300);
    let h3 = Attempt::Finished(Budget::phased(TOTAL).finish(
        Target::Media,
        Progress::new(Version::HTTP_3),
        Err(Problem::FirstResponse),
    ));
    for delay in [
        remaining - Duration::from_millis(1),
        remaining,
        remaining + Duration::from_millis(1),
    ] {
        let by = Instant::now() + TOTAL;
        advance(TOTAL - remaining).await;
        let (ready, wait) = oneshot::channel();
        let (prefix, _) = oneshot::channel();
        let mut run = std::pin::pin!(second(&h3, Some(by), async |deadline| {
            Limits {
                by: deadline,
                cancel_on_prefix: false,
            }
            .observe(
                Budget::phased(TOTAL),
                Target::Media,
                Version::HTTP_2,
                prefix,
                async |_, _| {
                    wait.await.unwrap();
                    Ok(())
                },
            )
            .await
        }));
        assert!(run.as_mut().now_or_never().is_none());
        advance(delay).await;
        ready.send(()).unwrap();
        let (decision, attempt) = run.await;
        assert_eq!(decision, Decision::Retry(Problem::FirstResponse));
        if delay < remaining {
            assert_eq!(attempt.unwrap().reading().unwrap().result, Ok(()));
            advance(remaining - delay).await;
        } else {
            assert!(matches!(
                attempt,
                Some(Attempt::Interrupted {
                    reason: Stop::BudgetExpired,
                    ..
                })
            ));
        }
        let (decision, attempt) = second(&h3, Some(by), async |_| panic!("late H2 entry")).await;
        assert_eq!(decision, Decision::Stopped(Stop::BudgetExpired));
        assert!(attempt.is_none());
    }
}

#[tokio::test(start_paused = true)]
async fn cleanup_can_exhaust_the_budget_before_h2_or_leave_a_partial_body() {
    use super::probe::{self, Budget, Progress};
    use futures_util::{FutureExt, StreamExt, stream};
    use tokio::{sync::oneshot, time::advance};

    for left in [Duration::ZERO, Duration::from_millis(100)] {
        let budget = Budget::phased(super::quic::TOTAL);
        let by = budget.start + TOTAL;
        advance(super::quic::TOTAL).await;
        let h3 = Attempt::Finished(budget.finish(
            Target::Media,
            Progress::new(Version::HTTP_3),
            Err(Problem::Deadline),
        ));
        // Simulate QUIC cleanup without relying on real scheduler latency.
        advance(by - Instant::now() - left).await;
        let (prefix, mut seen) = oneshot::channel();
        let mut pair = std::pin::pin!(second(&h3, Some(by), async |deadline| {
            assert!(!left.is_zero(), "H2 started too late");
            let inner = Budget::phased(TOTAL);
            Limits {
                by: deadline,
                ..Limits::default()
            }
            .observe(
                inner,
                Target::Media,
                Version::HTTP_2,
                prefix,
                async |progress, signal| {
                    let chunk = bytes::Bytes::from(vec![probe::reference(0)]);
                    let chunks = stream::iter([Ok(chunk)]).chain(stream::pending());
                    probe::consume(chunks, Target::Media, inner, progress, signal, 1).await
                },
            )
            .await
        }));
        if left.is_zero() {
            let (decision, attempt) = pair.await;
            assert_eq!(decision, Decision::Stopped(Stop::BudgetExpired));
            assert!(attempt.is_none());
        } else {
            assert!(pair.as_mut().now_or_never().is_none());
            seen.try_recv().unwrap();
            advance(left).await;
            let (decision, attempt) = pair.await;
            assert_eq!(decision, Decision::Retry(Problem::Deadline));
            assert!(matches!(attempt, Some(Attempt::Interrupted {
                reason: Stop::BudgetExpired, progress, elapsed, ..
            }) if progress.bytes() == 1 && elapsed == left));
        }
    }
}
