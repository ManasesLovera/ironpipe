//! Background services started with the server.

mod agent_scheduler;
mod error_workflows;
pub(crate) mod listen;
mod retention;
mod scheduler;
mod telegram;
mod timers;

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    agent_scheduler::start(state, tasks, shutdown);
    error_workflows::start(state, tasks, shutdown);
    listen::start(state, tasks, shutdown);
    retention::start(state, tasks, shutdown);
    scheduler::start(state, tasks, shutdown);
    telegram::start(state, tasks, shutdown);
    timers::start(state, tasks, shutdown);
    crate::agents::whatsapp_web::start(state, tasks, shutdown);
}
