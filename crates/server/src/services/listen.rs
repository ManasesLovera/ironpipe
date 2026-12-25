//! The `listen` background service and test-listener registry.
//!
//! Test listening lets the editor wait for one event sent to a draft trigger.
//! Each listener belongs to the server instance that created it, expires after
//! 120 seconds, and is consumed by the first matching event or cancelled when
//! the owner stops listening.

use std::{
    collections::HashMap,
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use chrono::{DateTime, Duration as ChronoDuration, Utc};
use ironpipe_core::WorkflowId;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

/// How long a test listener waits for an event.
pub(crate) const LISTEN_TTL_SECS: i64 = 120;
/// How often expired listeners are pruned from memory.
const PRUNE_INTERVAL: Duration = Duration::from_secs(30);

/// A test listener waiting for one event.
#[derive(Debug, Clone)]
pub(crate) struct Listener {
    /// Process-unique generation, so claiming is atomic even if the same path is
    /// registered again.
    pub(crate) id: u64,
    /// The draft workflow that runs when the event arrives.
    pub(crate) workflow_id: WorkflowId,
    /// The webhook trigger step of the draft.
    pub(crate) trigger_node: String,
    /// Public path after `/hook-test/`.
    pub(crate) path: String,
    /// When listening stops.
    pub(crate) expires_at: DateTime<Utc>,
}

type Registry = HashMap<String, HashMap<String, Listener>>;

static LISTENERS: OnceLock<Mutex<Registry>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn listeners() -> &'static Mutex<Registry> {
    LISTENERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A stable key for one server instance, so two apps in one process do not share
/// listeners.
fn instance_key(state: &AppState) -> String {
    state.config().data_dir.to_string_lossy().into_owned()
}

/// Registers a listener for one draft trigger and returns when it expires.
///
/// Starting a new listener for a workflow or path replaces the old one.
pub(crate) fn register(
    state: &AppState,
    workflow_id: WorkflowId,
    trigger_node: &str,
    path: &str,
) -> DateTime<Utc> {
    let now = state.clock().now();
    let expires_at = now + ChronoDuration::seconds(LISTEN_TTL_SECS);
    let instance = instance_key(state);
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let listener = Listener {
        id,
        workflow_id,
        trigger_node: trigger_node.to_owned(),
        path: path.to_owned(),
        expires_at,
    };
    let mut registry = listeners().lock().unwrap_or_else(PoisonError::into_inner);
    let paths = registry.entry(instance).or_default();
    paths.retain(|_, existing| {
        existing.workflow_id != workflow_id && existing.path != listener.path
    });
    paths.insert(listener.path.clone(), listener);
    expires_at
}

/// Returns the active listener for `path`, dropping it if it has expired.
pub(crate) fn peek(state: &AppState, path: &str) -> Option<Listener> {
    let now = state.clock().now();
    let instance = instance_key(state);
    let mut registry = listeners().lock().unwrap_or_else(PoisonError::into_inner);
    let paths = registry.get_mut(&instance)?;
    let expired = paths
        .get(path)
        .is_none_or(|listener| now >= listener.expires_at);
    if expired {
        paths.remove(path);
        if paths.is_empty() {
            registry.remove(&instance);
        }
        return None;
    }
    paths.get(path).cloned()
}

/// Consumes the listener only if it is still the same generation and unexpired.
///
/// Returns `false` when another request already consumed it, a newer listener
/// replaced it, or it expired.
pub(crate) fn claim(state: &AppState, path: &str, id: u64) -> bool {
    let now = state.clock().now();
    let instance = instance_key(state);
    let mut registry = listeners().lock().unwrap_or_else(PoisonError::into_inner);
    let Some(paths) = registry.get_mut(&instance) else {
        return false;
    };
    let matches = paths
        .get(path)
        .is_some_and(|listener| listener.id == id && now < listener.expires_at);
    if !matches {
        if paths
            .get(path)
            .is_some_and(|listener| now >= listener.expires_at)
        {
            paths.remove(path);
        }
        if paths.is_empty() {
            registry.remove(&instance);
        }
        return false;
    }
    paths.remove(path);
    if paths.is_empty() {
        registry.remove(&instance);
    }
    true
}

/// Stops every listener of a workflow.
pub(crate) fn cancel(state: &AppState, workflow_id: WorkflowId) {
    let instance = instance_key(state);
    let mut registry = listeners().lock().unwrap_or_else(PoisonError::into_inner);
    let mut empty = false;
    if let Some(paths) = registry.get_mut(&instance) {
        paths.retain(|_, listener| listener.workflow_id != workflow_id);
        empty = paths.is_empty();
    }
    if empty {
        registry.remove(&instance);
    }
}

fn prune(state: &AppState) {
    let now = state.clock().now();
    let instance = instance_key(state);
    let mut registry = listeners().lock().unwrap_or_else(PoisonError::into_inner);
    let mut empty = false;
    if let Some(paths) = registry.get_mut(&instance) {
        paths.retain(|_, listener| now < listener.expires_at);
        empty = paths.is_empty();
    }
    if empty {
        registry.remove(&instance);
    }
}

/// Spawns the service's tasks. They must end when `shutdown` is cancelled.
pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    let state = state.clone();
    let shutdown = shutdown.clone();
    tasks.spawn(async move {
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                () = tokio::time::sleep(PRUNE_INTERVAL) => prune(&state),
            }
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;

    use ironpipe_core::Clock;
    use ironpipe_core::testkit::FakeClock;

    use super::*;

    #[test]
    fn register_peek_claim_and_expire() {
        let dir = tempfile::tempdir().expect("temp dir");
        let config = crate::Config {
            listen: "127.0.0.1:7878".parse().expect("listen"),
            public_url: "http://localhost:7878".parse().expect("url"),
            data_dir: dir.path().to_path_buf(),
            max_concurrent_runs: 20,
            run_retention_days: 30,
            max_body_bytes: 5 * 1024 * 1024,
            block_private_networks: false,
        };
        let clock = Arc::new(FakeClock::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let state = runtime.block_on(async {
            crate::AppState::open_with(
                config,
                crate::OpenOptions {
                    clock: Some(clock.clone()),
                    env_key: Some(
                        "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
                            .to_owned(),
                    ),
                    store: Some(Arc::new(ironpipe_core::testkit::MemoryStore::new())),
                },
            )
            .await
            .expect("state")
        });
        let workflow_id = WorkflowId::new();
        let expires = register(&state, workflow_id, "hook", "listen/path");
        assert_eq!(
            expires,
            clock.now() + ChronoDuration::seconds(LISTEN_TTL_SECS)
        );
        let listener = peek(&state, "listen/path").expect("listener");
        assert_eq!(listener.workflow_id, workflow_id);
        assert_eq!(listener.trigger_node, "hook");
        assert!(!claim(&state, "listen/path", listener.id + 1));
        assert!(peek(&state, "listen/path").is_some());
        assert!(claim(&state, "listen/path", listener.id));
        assert!(peek(&state, "listen/path").is_none());

        register(&state, workflow_id, "hook", "other");
        clock.advance(Duration::from_secs(120));
        assert!(peek(&state, "other").is_none());

        register(&state, workflow_id, "hook", "cancel-me");
        cancel(&state, workflow_id);
        assert!(peek(&state, "cancel-me").is_none());
    }
}
