//! One bounded, sequential pair per cycle. Only the lab build owns servers.
mod attempt;
mod driver;
mod fallback;
#[cfg(any(test, feature = "lab"))]
mod h3_peer;
mod paired;
mod probe;
mod profile;
mod quic;
#[cfg(any(test, feature = "lab"))]
mod server;
pub(crate) mod sites;
mod tls;

use crate::health::{
    CheckId, Cycle, Measurement, Outcome, Protocol, Revision, ServiceId, StreamKey, UnknownReason,
};
use attempt::{Attempt, Stop};
use fallback::{Download, Report};
use probe::Reading;
#[cfg(any(feature = "lab", test))]
use probe::Target;
pub(crate) use profile::Profile;
use serde::Serialize;

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Transfer {
    pub result: &'static str,
    pub protocol: Option<Protocol>,
    pub bytes: Option<usize>,
    pub h3: String,
    pub h2: Option<String>,
    pub controls: [String; 2],
    pub attempts: usize,
    pub elapsed_ms: u64,
}

fn reason(attempt: &Attempt) -> String {
    match attempt {
        Attempt::Finished(r) => result(r),
        Attempt::Interrupted {
            reason,
            target,
            elapsed,
            progress,
        } => format!(
            "{reason:?} ({target:?}, {} ms, {} B)",
            elapsed.as_millis(),
            progress.bytes()
        ),
    }
}

fn result(r: &Reading) -> String {
    match r.result {
        Ok(()) => "OK".into(),
        Err(problem) => format!("{problem:?}"),
    }
}

pub(crate) struct Sample {
    pub cycle: Cycle,
    pub transfer: Transfer,
}

impl Sample {
    fn new(stream: StreamKey, seq: u64, controls: [Reading; 2], pair: Report) -> Option<Self> {
        let (result_name, protocol, bytes) = match pair.download()? {
            Download::Direct(n) => ("received", Some(Protocol::Http3), Some(n)),
            Download::ViaH2(n) => ("received", Some(Protocol::Http2), Some(n)),
            Download::Stopped(Stop::Cancelled) => return None,
            Download::Stopped(Stop::BudgetExpired) => ("budget_expired", None, None),
            Download::Inconclusive => ("unknown", None, None),
            Download::BothFailed | Download::H3Failed => ("failed", None, None),
        };
        let transfer = Transfer {
            result: result_name,
            protocol,
            bytes,
            h3: reason(&pair.h3),
            h2: pair.h2.as_ref().map(reason),
            controls: controls.each_ref().map(result),
            attempts: pair.starts.len(),
            elapsed_ms: pair.elapsed.as_millis() as u64,
        };
        let mut cycle = Cycle {
            stream,
            revision: Revision(1),
            seq,
            observed_at: 0,
            controls: controls.map(|r| {
                r.measurement()
                    .unwrap_or_else(|| Measurement::new(Outcome::Unknown(UnknownReason::Missing)))
            }),
            checks: Default::default(),
        };
        for (id, attempt) in [
            (CheckId::VideoQuic, Some(&pair.h3)),
            (CheckId::VideoTcp, pair.h2.as_ref()),
        ] {
            if let Some(m) = attempt
                .and_then(Attempt::reading)
                .and_then(Reading::measurement)
            {
                cycle.checks.insert((ServiceId::File, id), m);
            }
        }
        Some(Self { cycle, transfer })
    }
}

#[cfg(any(feature = "lab", test))]
pub(crate) async fn demo(stream: StreamKey, seq: u64) -> Option<Sample> {
    use server::Mode;
    let listener = server::bind().await;
    let a = server::get_reading(&listener, Target::ControlA, Mode::Normal).await;
    let b = server::get_reading(&listener, Target::ControlB, Mode::Normal).await;
    // Only the peer follows this schedule. The client decides whether to retry.
    let mode = if matches!((seq - 1) % 10, 2..=5) {
        Mode::NoHeaders
    } else {
        Mode::Normal
    };
    let pair =
        fallback::Experiment::new(Target::Media, h3_peer::Fixture::Reply(mode), Mode::Normal)
            .run(fallback::Plan::Fallback)
            .await;
    Sample::new(stream, seq, [a, b], pair)
}

// Exercise the original lab path in test builds even when only probe-live
// is enabled. This fixture owns both ends on 127.0.0.1.
#[tokio::test]
async fn lab_download_is_independent_of_passive_observation() {
    let sample = demo(
        StreamKey {
            probe_id: "local".into(),
            path: crate::health::Path::Loopback,
            family: crate::health::Family::V4,
        },
        1,
    )
    .await
    .unwrap();
    assert_eq!(sample.transfer.result, "received");
    assert_eq!(sample.transfer.protocol, Some(Protocol::Http3));
}

#[cfg(test)]
#[tokio::test]
async fn m2d3_file_h2_timeout_before_headers_is_not_a_protocol_mismatch() {
    use crate::health::{Catalog, Event, Failure, Family, Monitor, Path, Series, Status};
    use probe::{Target, Transport};
    let listener = server::bind().await;
    let lab = tls::Lab::with_http(tls::Case::Trusted, tls::Http::H2);
    let reading = server::via(
        &listener,
        Target::Media,
        server::Mode::NoHeaders,
        Transport::TlsTcp(&lab),
    )
    .await;
    let timeout = reading.measurement().unwrap();
    assert_eq!(timeout.observed_protocol, Some(Protocol::Tcp));
    assert_eq!(timeout.http_code, None);
    assert_eq!(timeout.outcome, Outcome::Fail(Failure::Timeout));
    let stream = StreamKey {
        probe_id: "local".into(),
        path: Path::Loopback,
        family: Family::V4,
    };
    let mut monitor = Monitor::with_catalog(
        crate::collector::POLICY,
        Revision(1),
        [stream.clone()],
        Catalog::File,
    )
    .unwrap();
    let key = (ServiceId::File, CheckId::VideoTcp);
    let row = Series::Service(key.0, key.1);
    let mut wrong = timeout;
    wrong.observed_protocol = Some(Protocol::Http3);
    let mut tcp_only = timeout;
    tcp_only.outcome = Outcome::Pass;
    for (i, sample) in [wrong, tcp_only, timeout, timeout, timeout]
        .into_iter()
        .enumerate()
    {
        let seq = i as u64 + 1;
        let cycle = Cycle {
            stream: stream.clone(),
            revision: Revision(1),
            seq,
            observed_at: seq,
            controls: [Measurement::new(Outcome::Pass); 2],
            checks: [(key, sample)].into(),
        };
        monitor.apply(seq, Event::Cycle(cycle)).unwrap();
        let latest = monitor.snapshot().streams[&stream].series[&row]
            .latest
            .unwrap();
        assert_eq!(
            latest.assessed,
            if i < 2 {
                Outcome::Unknown(UnknownReason::ProtocolMismatch)
            } else {
                timeout.outcome
            }
        );
    }
    assert_eq!(
        monitor.snapshot().streams[&stream].series[&row].status,
        Status::Degraded
    );
}
