//! Server-sent events for live runs.

use std::convert::Infallible;
use std::time::Duration;

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path, State},
    http::{
        HeaderMap, HeaderName, HeaderValue,
        header::{CACHE_CONTROL, CONTENT_TYPE},
    },
    response::Response,
    routing::get,
};
use futures_util::{Stream, stream};
use ironpipe_core::{RunEvent, RunEventKind, RunId, RunLauncher, broadcast};
use tokio_util::sync::CancellationToken;

use crate::{error::ApiError, state::AppState};

use super::runs::step_summaries;

/// Longest wait between two heartbeat comments.
const HEARTBEAT: Duration = Duration::from_secs(15);

pub(crate) fn router() -> Router<AppState> {
    Router::new().route("/api/runs/{id}/events", get(stream_run))
}

async fn stream_run(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let run_id: RunId = id.parse().map_err(|_| ApiError::not_found("run"))?;
    let last_event_id = parse_last_event_id(&headers);
    let initial = state
        .store()
        .load_run(run_id)
        .await?
        .ok_or_else(|| ApiError::not_found("run"))?;
    if initial.run.status.is_terminal() {
        return snapshot_only(&state, run_id, &initial, last_event_id).await;
    }

    // Subscribe before reading the snapshot so no event between the read and the
    // stream can be missed. The snapshot replaces the client's state on every
    // connection, so duplicates from before the read are harmless.
    let receiver = state.engine().subscribe(run_id);
    let Some(latest) = state.store().load_run(run_id).await? else {
        return Err(ApiError::not_found("run"));
    };
    let snapshot = snapshot_event(&state, run_id, &latest, last_event_id);
    let snapshot = encode_event(&snapshot)
        .ok_or_else(|| ApiError::internal("could not encode the run snapshot"))?;
    if latest.run.status.is_terminal() {
        return Ok(sse_response(single(Bytes::from(snapshot))));
    }
    Ok(sse_response(live_stream(
        state,
        receiver,
        run_id,
        last_event_id,
        Bytes::from(snapshot),
    )))
}

async fn snapshot_only(
    state: &AppState,
    run_id: RunId,
    stored: &ironpipe_core::store::RunState,
    last_event_id: u64,
) -> Result<Response, ApiError> {
    let snapshot = snapshot_event(state, run_id, stored, last_event_id);
    let snapshot = encode_event(&snapshot)
        .ok_or_else(|| ApiError::internal("could not encode the run snapshot"))?;
    Ok(sse_response(single(Bytes::from(snapshot))))
}

fn snapshot_event(
    state: &AppState,
    run_id: RunId,
    stored: &ironpipe_core::store::RunState,
    id: u64,
) -> RunEvent {
    RunEvent {
        id,
        run_id,
        at: state.clock().now(),
        kind: RunEventKind::Snapshot {
            status: stored.run.status,
            steps: step_summaries(stored),
        },
    }
}

fn parse_last_event_id(headers: &HeaderMap) -> u64 {
    headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(0)
}

fn event_name(kind: &RunEventKind) -> &'static str {
    match kind {
        RunEventKind::Snapshot { .. } => "snapshot",
        RunEventKind::RunStarted => "run_started",
        RunEventKind::StepStarted { .. } => "step_started",
        RunEventKind::StepLog { .. } => "step_log",
        RunEventKind::StepText { .. } => "step_text",
        RunEventKind::StepFinished(_) => "step_finished",
        RunEventKind::RunWaiting => "run_waiting",
        RunEventKind::RunFinished { .. } => "run_finished",
    }
}

/// One SSE frame: the event name is the serialized `type`, and the data is the
/// serialized event including its `id`.
fn encode_event(event: &RunEvent) -> Option<String> {
    let data = match serde_json::to_string(event) {
        Ok(data) => data,
        Err(error) => {
            tracing::error!(error = %error, "could not encode a run event");
            return None;
        }
    };
    Some(format!(
        "id: {}\nevent: {}\ndata: {}\n\n",
        event.id,
        event_name(&event.kind),
        data
    ))
}

fn single(chunk: Bytes) -> impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
    stream::iter(vec![Ok::<Bytes, Infallible>(chunk)])
}

struct Live {
    receiver: broadcast::Receiver<RunEvent>,
    interval: tokio::time::Interval,
    state: AppState,
    run_id: RunId,
    last_event_id: u64,
    closing: bool,
    pending: Option<Bytes>,
    shutdown: CancellationToken,
}

fn live_stream(
    state: AppState,
    receiver: broadcast::Receiver<RunEvent>,
    run_id: RunId,
    last_event_id: u64,
    snapshot: Bytes,
) -> impl Stream<Item = Result<Bytes, Infallible>> + Send + 'static {
    let now = tokio::time::Instant::now();
    let shutdown = state.shutdown_signal();
    let live = Live {
        receiver,
        interval: {
            let mut interval = tokio::time::interval_at(now + HEARTBEAT, HEARTBEAT);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            interval
        },
        state,
        run_id,
        last_event_id,
        closing: false,
        pending: Some(snapshot),
        shutdown,
    };
    stream::unfold(live, |mut live| async move {
        loop {
            if let Some(chunk) = live.pending.take() {
                return Some((Ok(chunk), live));
            }
            if live.closing {
                return None;
            }
            let received = tokio::select! {
                biased;
                () = live.shutdown.cancelled() => return None,
                received = live.receiver.recv() => Some(received),
                _ = live.interval.tick() => None,
            };
            let Some(received) = received else {
                live.pending = Some(Bytes::from_static(b": keep-alive\n\n"));
                continue;
            };
            match received {
                Ok(event) => {
                    if event.id <= live.last_event_id {
                        continue;
                    }
                    live.last_event_id = event.id;
                    let closing = matches!(event.kind, RunEventKind::RunFinished { .. });
                    if let Some(chunk) = encode_event(&event) {
                        live.pending = Some(Bytes::from(chunk));
                        live.closing = closing;
                    } else if closing {
                        return None;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // A slow client lost events. The snapshot restores the full state.
                    let stored = load_run(&live).await?;
                    let snapshot =
                        snapshot_event(&live.state, live.run_id, &stored, live.last_event_id);
                    let terminal = stored.run.status.is_terminal();
                    if let Some(chunk) = encode_event(&snapshot) {
                        live.pending = Some(Bytes::from(chunk));
                    } else if terminal {
                        return None;
                    }
                    live.closing = terminal;
                }
                Err(broadcast::error::RecvError::Closed) => {
                    // The engine dropped the run's channel. Read the final state from
                    // the store so the client still ends with it.
                    let stored = load_run(&live).await?;
                    let snapshot =
                        snapshot_event(&live.state, live.run_id, &stored, live.last_event_id);
                    if let Some(chunk) = encode_event(&snapshot) {
                        live.pending = Some(Bytes::from(chunk));
                    }
                    live.closing = true;
                }
            }
        }
    })
}

async fn load_run(live: &Live) -> Option<ironpipe_core::store::RunState> {
    match live.state.store().load_run(live.run_id).await {
        Ok(stored) => stored,
        Err(error) => {
            tracing::error!(error = %error, "could not read a run for the event stream");
            None
        }
    }
}

fn sse_response<S>(stream: S) -> Response
where
    S: Stream<Item = Result<Bytes, Infallible>> + Send + 'static,
{
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response
}
