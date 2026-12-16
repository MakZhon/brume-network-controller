use super::{ApiError, AppState};
use crate::{
    collector::{POLICY, Published, Scenario},
    health::{Check, Outcome, Revision, Series, SeriesState, Stamp, StreamKey},
};
use axum::{
    Json,
    extract::{Query, State, rejection::QueryRejection},
    http::header,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize, Serializer};
use std::{collections::BTreeMap, sync::Arc};

impl Serialize for Outcome {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut result = serializer.serialize_struct("Outcome", 2)?;
        match self {
            Self::Pass => {
                result.serialize_field("outcome", "pass")?;
                result.serialize_field("reason", &None::<&str>)?;
            }
            Self::Fail(reason) => {
                result.serialize_field("outcome", "fail")?;
                result.serialize_field("reason", reason)?;
            }
            Self::Unknown(reason) => {
                result.serialize_field("outcome", "unknown")?;
                result.serialize_field("reason", reason)?;
            }
            Self::UnsupportedTransport => {
                result.serialize_field("outcome", "unsupported")?;
                result.serialize_field("reason", "unsupported_transport")?;
            }
        }
        result.end()
    }
}

#[derive(Serialize)]
struct Envelope<'a, T> {
    api_version: &'static str,
    source: &'static str,
    run_id: &'a str,
    snapshot_id: u64,
    at_s: u64,
    scenario: Option<Scenario>,
    finished: bool,
    data: T,
}

fn reply<T: Serialize>(run_id: &str, view: &Published, data: T) -> Response {
    let body = Envelope {
        api_version: "v1",
        source: view.source(),
        run_id,
        snapshot_id: view.snapshot_id,
        scenario: view.scenario,
        at_s: view.at_s,
        finished: view.finished,
        data,
    };
    ([(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Empty {}

#[derive(Deserialize)]
pub(super) enum Window {
    #[serde(rename = "1h")]
    Hour,
    #[serde(rename = "24h")]
    Day,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MetricsQuery {
    window: Window,
}

type Params<T> = Result<Query<T>, QueryRejection>;

fn read<T>(state: &AppState, query: Params<T>) -> Result<(Arc<Published>, T), ApiError> {
    // Drop the watch borrow before building or serializing any response.
    let view = Arc::clone(&state.snapshots.borrow());
    let Query(params) = query.map_err(|_| ApiError::Query(view.snapshot_id, view.source()))?;
    Ok((view, params))
}

#[derive(Serialize)]
struct Checks {
    checks: Vec<&'static Check>,
}

pub(super) async fn checks(
    State(state): State<AppState>,
    query: Params<Empty>,
) -> Result<Response, ApiError> {
    let (view, _) = read(&state, query)?;
    let checks = view
        .scenario
        .map_or(crate::health::Catalog::File, Scenario::check_catalog)
        .checks()
        .collect();
    Ok(reply(&state.run_id, &view, Checks { checks }))
}

#[derive(Serialize)]
pub(super) struct Health<'a> {
    accepted_cycles: u64,
    ignored_cycles: u64,
    stale_after_s: u64,
    streams: Vec<Stream<'a>>,
}

#[derive(Serialize)]
struct Stream<'a> {
    key: &'a StreamKey,
    revision: Revision,
    last: Option<Stamp>,
    freshness: &'static str,
    series: &'a BTreeMap<Series, SeriesState>,
}

pub(super) async fn health(
    State(state): State<AppState>,
    query: Params<Empty>,
) -> Result<Response, ApiError> {
    let (view, _) = read(&state, query)?;
    Ok(reply(&state.run_id, &view, summary(&view)))
}

pub(super) fn summary(view: &Published) -> Health<'_> {
    let streams = view
        .health
        .streams
        .iter()
        .map(|(key, stream)| Stream {
            key,
            revision: stream.revision,
            last: stream.last,
            freshness: match stream.last {
                None => "unknown",
                Some(s) if view.at_s - s.received_at >= POLICY.stale_after_s => "stale",
                Some(_) => "fresh",
            },
            series: &stream.series,
        })
        .collect();
    Health {
        accepted_cycles: view.health.accepted_cycles,
        ignored_cycles: view.health.ignored_cycles,
        stale_after_s: POLICY.stale_after_s,
        streams,
    }
}

pub(super) async fn incidents(
    State(state): State<AppState>,
    query: Params<Empty>,
) -> Result<Response, ApiError> {
    let (view, _) = read(&state, query)?;
    Ok(reply(&state.run_id, &view, &view.incidents))
}

pub(super) async fn metrics(
    State(state): State<AppState>,
    query: Params<MetricsQuery>,
) -> Result<Response, ApiError> {
    let (view, query) = read(&state, query)?;
    let grid = match query.window {
        Window::Hour => &view.hour,
        Window::Day => &view.day,
    };
    Ok(reply(&state.run_id, &view, grid))
}
