//! The `agent_scheduler` background service.
//!
//! Runs agents whose schedule is enabled. Five-field cron expressions are read in
//! the workspace timezone. The service sleeps on the injected clock until the
//! nearest fire time and wakes early when an agent changes or a turn ends. It also
//! wakes every [`REFRESH_SECONDS`] while it watches an agent, because a timezone
//! change sends no notice.
//!
//! Times missed while the server was stopped are not caught up: only the latest due
//! time is saved, and it runs only when it is at most [`ON_TIME_GRACE_SECONDS`]
//! late. A fire time is saved before its turn starts, so a restart never repeats it.
//!
//! A turn stores its own session and reply. Nothing is sent to a channel.

use std::collections::{HashMap, HashSet};
use std::future::pending;

use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_ai::agent::TurnRequest;
use ironpipe_core::{Agent, AgentId, store::StoreError};
use ironpipe_triggers::schedule::{ON_TIME_GRACE_SECONDS, Schedule};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use crate::agents::AgentChange;
use crate::state::AppState;

/// Delay before retrying a failed store read or write.
const RETRY_DELAY_SECONDS: i64 = 1;

/// The longest sleep while an agent is watched.
const REFRESH_SECONDS: i64 = 60;

/// The timing of one watched agent.
struct Watched {
    cron: String,
    timezone: String,
    /// `None` when the schedule cannot fire, so it is reported only once.
    schedule: Option<Schedule>,
    /// The next fire is the first one after this time.
    base: DateTime<Utc>,
}

struct Scheduler {
    state: AppState,
    shutdown: CancellationToken,
    watched: HashMap<AgentId, Watched>,
    turns: JoinSet<()>,
    /// When the agents were last read successfully.
    last_pass: Option<DateTime<Utc>>,
}

/// Spawns the service's tasks. They must end when `shutdown` is cancelled.
pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    // Subscribe before spawning, so no early change is lost.
    let changes = state.subscribe_agent_changes();
    let scheduler = Scheduler {
        state: state.clone(),
        shutdown: shutdown.clone(),
        watched: HashMap::new(),
        turns: JoinSet::new(),
        last_pass: None,
    };
    tasks.spawn(scheduler.run(changes));
}

impl Scheduler {
    async fn run(mut self, mut changes: broadcast::Receiver<AgentChange>) {
        while !self.shutdown.is_cancelled() {
            let wake = match self.pass().await {
                Ok(wake) => wake,
                Err(error) => {
                    tracing::warn!(%error, "could not load agent schedules; retrying");
                    Some(self.state.clock().now() + TimeDelta::seconds(RETRY_DELAY_SECONDS))
                }
            };
            let clock = self.state.clock().clone();
            let sleep = async move {
                match wake {
                    Some(deadline) => clock.sleep_until(deadline).await,
                    None => pending().await,
                }
            };
            tokio::select! {
                biased;
                () = self.shutdown.cancelled() => break,
                // A lagged receiver is handled like any change: every pass reads all agents.
                received = changes.recv() => if matches!(received, Err(RecvError::Closed)) {
                    break;
                },
                Some(ended) = self.turns.join_next() => if let Err(error) = ended {
                    tracing::error!(panicked = error.is_panic(), "a scheduled agent turn stopped");
                },
                () = sleep => {}
            }
        }
        // Shutdown cancels the turns; wait so that each one stores how it ended.
        while self.turns.join_next().await.is_some() {}
    }

    /// Reads the agents, fires what is due, and returns when to wake next.
    async fn pass(&mut self) -> Result<Option<DateTime<Utc>>, StoreError> {
        let timezone = self.state.timezone().await?;
        let mut agents = self.state.store().list_agents().await?;
        agents.retain(|agent| agent.schedule.enabled && !agent.schedule.prompt.trim().is_empty());
        let ids: HashSet<AgentId> = agents.iter().map(|agent| agent.id).collect();
        self.watched.retain(|id, _| ids.contains(id));

        let now = self.state.clock().now();
        let mut wake: Option<DateTime<Utc>> = None;
        for agent in agents {
            if let Err(error) = self.watch(&agent, &timezone).await {
                tracing::warn!(agent = %agent.id, %error, "could not load an agent schedule");
                let retry = now + TimeDelta::seconds(RETRY_DELAY_SECONDS);
                wake = Some(wake.map_or(retry, |wake| wake.min(retry)));
                continue;
            }
            if let Some(next) = self.fire_if_due(agent, now).await {
                wake = Some(wake.map_or(next, |wake| wake.min(next)));
            }
        }
        self.last_pass = Some(now);

        let refresh = now + TimeDelta::seconds(REFRESH_SECONDS);
        Ok((!self.watched.is_empty()).then(|| wake.map_or(refresh, |wake| wake.min(refresh))))
    }

    /// Adds the agent, or rebuilds it when its cron or the timezone changed.
    async fn watch(&mut self, agent: &Agent, timezone: &str) -> Result<(), StoreError> {
        let cron = &agent.schedule.cron;
        let previous = self.watched.get(&agent.id);
        if previous.is_some_and(|old| old.cron == *cron && old.timezone == timezone) {
            return Ok(());
        }
        // A new or edited cron starts at the edit; a new timezone starts now.
        let since = match previous {
            Some(old) if old.cron == *cron => self.last_pass.unwrap_or(agent.updated_at),
            _ => agent.updated_at,
        };
        let last_fired = self.state.store().schedule_last_fired(agent.id).await?;
        let schedule = Schedule::cron(cron, timezone)
            .inspect_err(|error| {
                tracing::warn!(agent = %agent.id, %error, "skipping an invalid agent schedule");
            })
            .ok();
        let watched = Watched {
            cron: cron.clone(),
            timezone: timezone.to_owned(),
            schedule,
            base: last_fired.map_or(since, |last| last.max(since)),
        };
        self.watched.insert(agent.id, watched);
        Ok(())
    }

    /// Saves and runs the latest due time, and returns the agent's next wake.
    async fn fire_if_due(&mut self, agent: Agent, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let watched = self.watched.get_mut(&agent.id)?;
        let schedule = watched.schedule.as_ref()?;
        let due = schedule.next_after(watched.base).and_then(|next| {
            if next > now {
                return Ok((None, next));
            }
            let latest = schedule.latest_at_or_before(watched.base, now)?;
            let following = schedule.next_after(latest.unwrap_or(now))?;
            Ok((latest, following))
        });
        let (latest, following) = match due {
            Ok(due) => due,
            Err(error) => {
                tracing::warn!(agent = %agent.id, %error, "skipping an agent schedule");
                watched.schedule = None;
                return None;
            }
        };
        let Some(latest) = latest else {
            return Some(following);
        };

        match self
            .state
            .store()
            .set_schedule_last_fired(agent.id, latest)
            .await
        {
            Ok(()) => watched.base = latest,
            // Deleted since the agents were read.
            Err(StoreError::NotFound { .. }) => return None,
            Err(error) => {
                tracing::warn!(agent = %agent.id, %error, "could not save an agent fire time");
                return Some(now + TimeDelta::seconds(RETRY_DELAY_SECONDS));
            }
        }
        if now - latest <= TimeDelta::seconds(ON_TIME_GRACE_SECONDS) {
            self.start_turn(agent, latest);
        }
        Some(following)
    }

    fn start_turn(&mut self, agent: Agent, fired_at: DateTime<Utc>) {
        let id = agent.id;
        let request = TurnRequest {
            channel: "schedule".to_owned(),
            session_key: format!("schedule:{id}:{}", fired_at.timestamp_millis()),
            external_user: None,
            input: agent.schedule.prompt.clone(),
            history: None,
            extra_instructions: None,
            cancel: self.shutdown.child_token(),
            agent,
        };
        let runtime = self.state.agents().runtime().clone();
        self.turns.spawn(async move {
            // The runtime stores the reply; nobody follows the progress.
            if let Err(error) = runtime.run_turn(request, &mut |_| {}).await {
                tracing::warn!(
                    agent = %id,
                    kind = ?error.kind,
                    %error,
                    "a scheduled agent turn failed"
                );
            }
        });
    }
}
