//! The `error_workflows` background service.

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

/// Spawns the service's tasks. They must end when `shutdown` is cancelled.
pub(crate) fn start(_state: &AppState, _tasks: &mut JoinSet<()>, _shutdown: &CancellationToken) {}
