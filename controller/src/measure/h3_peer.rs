use super::{
    attempt::{Attempt, Limits, Stop},
    driver,
    probe::Target,
    quic::{self, Pair},
    server::{self, Mode, WATCHDOG},
    tls::{self, Case},
};
use axum::http::{HeaderMap, Version, header::LOCATION};
use bytes::Bytes;
use h3::error::Code;
use http_body_util::BodyExt;
use std::future::pending;
use tokio::{sync::oneshot, time::timeout};
#[derive(Clone, Copy, Debug)]
#[allow(
    dead_code,
    reason = "Negative cases exercised in the integration target"
)]
pub(super) enum Fixture {
    Reply(Mode),
    EarlyHints(Mode),
    Length(&'static str),
    Silent,
    StopRequest,
    ResetBefore(Code),
    ResetAfter,
    Close,
    NoFin,
    TrailersNoFin,
    Trailers,
    EmptyNoFin,
    EmptyThenData(usize),
    Cancel,
}

use Fixture::*;

async fn serve(
    pair: &Pair,
    target: Target,
    fixture: Fixture,
    prefix: oneshot::Receiver<()>,
    calls: &mut usize,
) {
    let incoming = pair.server.accept().await.unwrap();
    assert_eq!(incoming.remote_address(), pair.client.local_addr().unwrap());
    if matches!(fixture, Silent) {
        return pending().await;
    }
    let Ok(conn) = incoming.await else { return }; // TLS rejection
    let data = quic::handshake(&conn);
    assert_eq!(data.protocol.as_deref(), Some(b"h3".as_slice()));
    assert_eq!(data.server_name.as_deref(), Some(tls::NAME));
    if matches!(fixture, StopRequest) {
        // A tiny receive window holds the GET mid-HEADERS. Drain the
        // client's first unidirectional stream so SETTINGS can complete.
        let mut control = conn.accept_uni().await.unwrap();
        let drain = async { while control.read_chunk(1024, true).await.unwrap().is_some() {} };
        let (_response, mut request) = tokio::select! {
            stream = conn.accept_bi() => stream.unwrap(),
            () = drain => panic!("control stream ended before GET"),
        };
        request
            .stop(Code::H3_REQUEST_CANCELLED.value().try_into().unwrap())
            .unwrap();
        return pending().await;
    }
    let mut driver =
        h3::server::Connection::<_, Bytes>::new(h3_quinn::Connection::new(conn.clone()))
            .await
            .unwrap();
    let resolver = driver.accept().await.unwrap().unwrap();
    let (request, mut stream) = resolver.resolve_request().await.unwrap();
    let host = format!("{}:{}", tls::NAME, pair.server.local_addr().unwrap().port());
    server::check_get(&request, &host, target, Version::HTTP_3);
    *calls += 1;
    let respond = async {
        if let ResetBefore(code) = fixture {
            stream.stop_stream(code);
            return pending().await;
        }
        let mode = match fixture {
            EarlyHints(mode) => {
                for _ in 0..2 {
                    let hints = axum::http::Response::builder()
                        .status(103)
                        .body(())
                        .unwrap();
                    stream.send_response(hints).await.unwrap();
                }
                mode
            }
            Reply(mode) => mode,
            ResetAfter | Close | Cancel => Mode::Short,
            EmptyNoFin => Mode::HeadersOnly,
            _ => Mode::Normal,
        };
        let (mut parts, mut body) = server::reply(target, mode).await.into_parts();
        if let Length(value) = fixture {
            parts
                .headers
                .insert(axum::http::header::CONTENT_LENGTH, value.parse().unwrap());
        }
        if let Mode::Redirect(addr) = mode {
            parts
                .headers
                .insert(LOCATION, format!("https://{addr}/trap").parse().unwrap());
        }
        stream
            .send_response(axum::http::Response::from_parts(parts, ()))
            .await
            .unwrap();
        if let EmptyThenData(split) = fixture {
            assert_eq!(target, Target::Api);
            let mut data = body.collect().await.unwrap().to_bytes();
            if split != 0 {
                stream.send_data(data.split_to(split)).await.unwrap();
            }
            stream.send_data(Bytes::new()).await.unwrap();
            stream.send_data(data).await.unwrap();
            stream.finish().await.unwrap();
            return pending().await;
        }
        if matches!(fixture, EmptyNoFin) {
            stream.send_data(Bytes::new()).await.unwrap();
            return pending().await;
        }
        while let Some(frame) = body.frame().await {
            stream
                .send_data(frame.unwrap().into_data().unwrap())
                .await
                .unwrap();
        }
        match fixture {
            ResetAfter | Close => {
                prefix
                    .await
                    .expect("client must have validated the first block");
                if matches!(fixture, ResetAfter) {
                    stream.stop_stream(Code::H3_REQUEST_CANCELLED);
                } else {
                    conn.close(Code::H3_INTERNAL_ERROR.value().try_into().unwrap(), b"");
                }
            }
            TrailersNoFin | Trailers => {
                let mut trailers = HeaderMap::new();
                trailers.insert("x-lab", "end".parse().unwrap());
                stream.send_trailers(trailers).await.unwrap();
                if matches!(fixture, Trailers) {
                    stream.finish().await.unwrap();
                }
            }
            NoFin | Cancel => {}
            _ => stream.finish().await.unwrap(),
        }
        // Keep the stream alive (Drop can send FIN) and keep driving H3.
        pending::<()>().await
    };
    tokio::select! {
        () = respond => unreachable!(),
        second = driver.accept() => assert!(!matches!(second, Ok(Some(_))), "second request"),
    }
}

pub(super) async fn exchange(
    case: Case,
    target: Target,
    fixture: Fixture,
    limits: Limits,
) -> (u16, Attempt) {
    let run = driver::run(async |scope| {
        let window = matches!(fixture, StopRequest).then_some(8);
        let pair = Pair::bind(case, scope, window);
        let bound = pair.server.local_addr().unwrap();
        let (signal, validated) = oneshot::channel();
        let mut calls = 0;
        let report = {
            let mut client = Box::pin(pair.read(bound, target, signal, limits));
            let peer = Box::pin(serve(&pair, target, fixture, validated, &mut calls));
            tokio::select! {
                result = &mut client => result,
                () = peer => client.await,
            }
            .expect("owned address")
        };
        let handshakes = pair.client.stats().outgoing_handshakes;
        pair.close().await;
        if matches!(
            &report,
            Attempt::Interrupted {
                reason: Stop::BudgetExpired,
                ..
            }
        ) {
            assert!(handshakes <= 1 && calls <= 1);
        } else {
            assert_eq!(handshakes, 1);
            assert_eq!(
                calls,
                usize::from(case == Case::Trusted && !matches!(fixture, Silent | StopRequest))
            );
        }
        ((bound.port(), report), pair.sockets)
    });
    let (report, sockets) = timeout(WATCHDOG, Box::pin(run)).await.expect("H3 watchdog");
    assert!(
        sockets.iter().all(|s| s.upgrade().is_none()),
        "UDP socket retained"
    );
    #[cfg(test)]
    println!("{fixture:?}: {report:?}");
    report
}
