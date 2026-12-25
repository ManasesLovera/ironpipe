//! The `telegram` background service.
//!
//! Keeps one long poller per bot credential, loading active Telegram triggers from the
//! published workflows. Publishing or unpublishing a workflow updates the pollers
//! without a restart; unpublishing the last workflow that uses a credential stops its
//! poller.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use ironpipe_core::{
    CredentialError, CredentialId, CredentialResolver, EngineError, RunId, RunLauncher, RunMode,
    RunRequest, Secret, VersionId, Workflow, WorkflowId, async_trait,
    store::{Store, TriggerFilter, TriggerKind, WorkflowVersion},
};
use ironpipe_triggers::telegram::{
    BotApi, HandlerError, IncomingMessage, OffsetStore, Poller, TriggerFilters, UpdateHandler,
    bot_id_from_token, default_api_base,
};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio::task::{JoinHandle, JoinSet};
use tokio_util::sync::CancellationToken;

use crate::state::AppState;

/// Setting that overrides the Telegram Bot API address, for a self-hosted Bot API
/// server or a mock server in tests. It is internal and not part of the settings API.
const API_BASE_SETTING: &str = "telegram.api_base";
/// Prefix of the stored update position of each bot credential.
const OFFSET_SETTING_PREFIX: &str = "telegram.offset.";
/// Delay before reloading triggers after a store failure.
const RECONCILE_RETRY: Duration = Duration::from_secs(5);
/// How often triggers and credentials are rechecked without a publish event.
const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);

/// Spawns the service's tasks. They must end when `shutdown` is cancelled.
pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    // Subscribe before spawning, so a publish right after startup is not missed.
    let changes = crate::routes::workflows::subscribe_publish_changes();
    let state = state.clone();
    let shutdown = shutdown.clone();
    tasks.spawn(async move {
        run_manager(state, shutdown, changes).await;
    });
}

struct ActivePoller {
    cancel: CancellationToken,
    targets: Arc<RwLock<Arc<Vec<Target>>>>,
    handle: JoinHandle<()>,
    token: Secret,
}

impl ActivePoller {
    fn set_targets(&self, targets: Arc<Vec<Target>>) {
        *self.targets.write().unwrap_or_else(PoisonError::into_inner) = targets;
    }
}

/// A published trigger step that receives Telegram messages.
struct Target {
    workflow_id: WorkflowId,
    version_id: VersionId,
    node_id: String,
    definition: Arc<Workflow>,
    filters: TriggerFilters,
}

async fn run_manager(
    state: AppState,
    shutdown: CancellationToken,
    mut changes: broadcast::Receiver<()>,
) {
    let mut active: HashMap<CredentialId, ActivePoller> = HashMap::new();
    loop {
        let retry = match reconcile(&state, &shutdown, &mut active).await {
            Ok(()) => false,
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "Could not reload the Telegram triggers; retrying."
                );
                true
            }
        };
        tokio::select! {
            biased;
            _ = shutdown.cancelled() => break,
            changed = changes.recv() => {
                match changed {
                    Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => {
                        shutdown.cancelled().await;
                        break;
                    }
                }
            }
            () = wait_for_next(&state, retry) => {}
        }
    }
    for (id, poller) in active {
        stop_poller(id, poller).await;
    }
}

async fn wait_for_next(state: &AppState, retry: bool) {
    let wait = if retry {
        RECONCILE_RETRY
    } else {
        RECONCILE_INTERVAL
    };
    let delta =
        chrono::TimeDelta::from_std(wait).unwrap_or_else(|_| chrono::TimeDelta::seconds(30));
    if let Some(deadline) = state.clock().now().checked_add_signed(delta) {
        state.clock().sleep_until(deadline).await;
    }
}

async fn stop_poller(credential_id: CredentialId, poller: ActivePoller) {
    poller.cancel.cancel();
    if let Err(error) = poller.handle.await {
        tracing::warn!(
            credential_id = %credential_id,
            error = %error,
            "The Telegram poller stopped unexpectedly."
        );
    }
}

async fn reject_finished(active: &mut HashMap<CredentialId, ActivePoller>) {
    let finished: Vec<CredentialId> = active
        .iter()
        .filter(|(_, poller)| poller.handle.is_finished())
        .map(|(id, _)| *id)
        .collect();
    for id in finished {
        if let Some(poller) = active.remove(&id) {
            poller.cancel.cancel();
            let result = poller.handle.await;
            if let Err(error) = result {
                tracing::warn!(
                    credential_id = %id,
                    error = %error,
                    "The Telegram poller stopped unexpectedly; restarting it."
                );
            }
        }
    }
}

async fn reconcile(
    state: &AppState,
    shutdown: &CancellationToken,
    active: &mut HashMap<CredentialId, ActivePoller>,
) -> Result<(), String> {
    reject_finished(active).await;
    let base = load_api_base(state).await?;
    let grouped = load_targets(state).await?;

    let mut desired: HashMap<CredentialId, CredentialPlan> = HashMap::new();
    let mut retrying: HashMap<CredentialId, Arc<Vec<Target>>> = HashMap::new();
    for (credential_id, targets) in grouped {
        let targets = Arc::new(targets);
        match resolve_token(state, credential_id).await {
            Resolution::Ready { token, bot_id } => {
                desired.insert(
                    credential_id,
                    CredentialPlan {
                        targets,
                        token,
                        bot_id,
                    },
                );
            }
            Resolution::Retry => {
                retrying.insert(credential_id, targets);
            }
            Resolution::Stop => {}
        }
    }
    let desired_ids: BTreeSet<CredentialId> = desired.keys().copied().collect();
    let retry_ids: BTreeSet<CredentialId> = retrying.keys().copied().collect();
    let remove: Vec<CredentialId> = active
        .keys()
        .filter(|id| should_remove_poller(id, &desired_ids, &retry_ids))
        .copied()
        .collect();
    for id in remove {
        if let Some(poller) = active.remove(&id) {
            stop_poller(id, poller).await;
        }
    }
    for (id, targets) in retrying {
        if let Some(existing) = active.get(&id) {
            existing.set_targets(targets);
        }
    }

    for (credential_id, plan) in desired {
        if let Some(existing) = active.get(&credential_id) {
            if existing.token == plan.token {
                existing.set_targets(plan.targets);
                continue;
            }
            if let Some(poller) = active.remove(&credential_id) {
                stop_poller(credential_id, poller).await;
            }
        }
        spawn_poller(state, shutdown, &base, credential_id, plan, active);
    }
    Ok(())
}

fn should_remove_poller(
    id: &CredentialId,
    desired: &BTreeSet<CredentialId>,
    retry: &BTreeSet<CredentialId>,
) -> bool {
    !desired.contains(id) && !retry.contains(id)
}

async fn load_api_base(state: &AppState) -> Result<String, String> {
    match state.store().get_setting(API_BASE_SETTING).await {
        Ok(None) | Ok(Some(Value::Null)) => Ok(default_api_base()),
        Ok(Some(Value::String(raw))) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Ok(default_api_base())
            } else {
                Ok(trimmed.to_owned())
            }
        }
        Ok(Some(_)) => Err(format!("The {API_BASE_SETTING} setting must be text.")),
        Err(error) => Err(format!(
            "Could not read the {API_BASE_SETTING} setting: {error}"
        )),
    }
}

async fn load_targets(state: &AppState) -> Result<HashMap<CredentialId, Vec<Target>>, String> {
    let triggers = state
        .store()
        .find_active_triggers(&TriggerFilter {
            kind: Some(TriggerKind::Telegram),
            ..TriggerFilter::default()
        })
        .await
        .map_err(|error| format!("Could not list active Telegram triggers: {error}"))?;
    let mut versions: HashMap<VersionId, Option<Arc<Workflow>>> = HashMap::new();
    let mut grouped: HashMap<CredentialId, Vec<Target>> = HashMap::new();
    for trigger in triggers {
        let version_id = trigger.version_id;
        let definition = if let Some(cached) = versions.get(&version_id) {
            cached.clone()
        } else {
            let loaded = state
                .store()
                .get_version(version_id)
                .await
                .map_err(|error| format!("Could not read a workflow version: {error}"))?
                .map(|version: WorkflowVersion| Arc::new(version.definition));
            versions.insert(version_id, loaded.clone());
            loaded
        };
        let Some(definition) = definition else {
            tracing::warn!(
                workflow_id = %trigger.workflow_id,
                version_id = %version_id,
                "A Telegram trigger points at a missing version."
            );
            continue;
        };
        let Some(node) = definition
            .nodes
            .iter()
            .find(|node| node.id == trigger.trigger.node_id)
        else {
            tracing::warn!(
                workflow_id = %trigger.workflow_id,
                node_id = %trigger.trigger.node_id,
                "A Telegram trigger points at a missing step."
            );
            continue;
        };
        let Some(credential_raw) = node
            .params
            .get("credential")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            tracing::warn!(
                workflow_id = %trigger.workflow_id,
                node_id = %trigger.trigger.node_id,
                "A Telegram trigger has no bot credential."
            );
            continue;
        };
        let Ok(credential_id) = credential_raw.parse::<CredentialId>() else {
            tracing::warn!(
                workflow_id = %trigger.workflow_id,
                node_id = %trigger.trigger.node_id,
                "A Telegram trigger references an invalid credential ID."
            );
            continue;
        };
        grouped.entry(credential_id).or_default().push(Target {
            workflow_id: trigger.workflow_id,
            version_id,
            node_id: trigger.trigger.node_id.clone(),
            definition: Arc::clone(&definition),
            filters: TriggerFilters::from_params(&node.params),
        });
    }
    Ok(grouped)
}

enum Resolution {
    Ready { token: Secret, bot_id: String },
    Stop,
    Retry,
}

async fn resolve_token(state: &AppState, credential_id: CredentialId) -> Resolution {
    let resolver: &dyn CredentialResolver = state.secrets().as_ref();
    resolve_token_with(resolver, credential_id).await
}

async fn resolve_token_with(
    resolver: &dyn CredentialResolver,
    credential_id: CredentialId,
) -> Resolution {
    let id_text = credential_id.to_string();
    let credential = match resolver.get(&id_text).await {
        Ok(credential) => credential,
        Err(error @ CredentialError::NotFound(_)) => {
            tracing::warn!(
                credential_id = %credential_id,
                error = %error,
                "The Telegram credential does not exist; its poller was stopped."
            );
            return Resolution::Stop;
        }
        Err(error) => {
            tracing::warn!(
                credential_id = %credential_id,
                error = %error,
                "Could not load the Telegram credential; its poller is kept and retried."
            );
            return Resolution::Retry;
        }
    };
    if credential.credential_type != "telegram" {
        tracing::warn!(
            credential_id = %credential_id,
            "The credential used by a Telegram trigger is not a Telegram bot credential."
        );
        return Resolution::Stop;
    }
    let Some(token) = credential.field("token").filter(|token| !token.is_empty()) else {
        tracing::warn!(
            credential_id = %credential_id,
            "The Telegram credential has no bot token."
        );
        return Resolution::Stop;
    };
    let token = Secret::new(token.to_owned());
    let Some(bot_id) = bot_id_from_token(&token) else {
        tracing::warn!(
            credential_id = %credential_id,
            "The Telegram credential's bot token is not valid."
        );
        return Resolution::Stop;
    };
    Resolution::Ready { token, bot_id }
}

struct CredentialPlan {
    targets: Arc<Vec<Target>>,
    token: Secret,
    bot_id: String,
}

fn spawn_poller(
    state: &AppState,
    shutdown: &CancellationToken,
    base: &str,
    credential_id: CredentialId,
    plan: CredentialPlan,
    active: &mut HashMap<CredentialId, ActivePoller>,
) {
    let CredentialPlan {
        targets,
        token,
        bot_id,
    } = plan;
    let api = match BotApi::new(base, token.clone(), state.http().clone()) {
        Ok(api) => api,
        Err(error) => {
            tracing::error!(
                credential_id = %credential_id,
                error = %error,
                "The Telegram poller could not start."
            );
            return;
        }
    };
    let shared = Arc::new(RwLock::new(targets));
    let handler = Arc::new(TelegramHandler {
        state: state.clone(),
        credential_id,
        bot_id,
        targets: Arc::clone(&shared),
    });
    let offsets = Arc::new(SettingsOffsets {
        store: Arc::clone(state.store()),
    });
    let cancel = shutdown.child_token();
    let poller = Poller::new(
        api,
        credential_id.to_string(),
        handler,
        offsets,
        Arc::clone(state.clock()),
        cancel.clone(),
    );
    let handle = tokio::spawn(poller.run());
    active.insert(
        credential_id,
        ActivePoller {
            cancel,
            targets: shared,
            handle,
            token,
        },
    );
}

struct TelegramHandler {
    state: AppState,
    credential_id: CredentialId,
    bot_id: String,
    targets: Arc<RwLock<Arc<Vec<Target>>>>,
}

impl TelegramHandler {
    fn targets(&self) -> Arc<Vec<Target>> {
        Arc::clone(&self.targets.read().unwrap_or_else(PoisonError::into_inner))
    }
}

#[async_trait]
impl UpdateHandler for TelegramHandler {
    async fn handle(&self, update: &Value) -> Result<(), HandlerError> {
        let Some(message) = IncomingMessage::from_update(update) else {
            return Ok(());
        };
        let targets = self.targets();
        if targets.is_empty() {
            return Ok(());
        }
        let item = message.item();
        for target in targets.as_slice() {
            if !target.filters.matches(&message) {
                continue;
            }
            let dedupe_key = format!(
                "telegram:{}:{}:{}:{}:{}",
                self.bot_id,
                self.credential_id,
                message.update_id,
                target.workflow_id,
                target.node_id
            );
            let request = RunRequest {
                run_id: RunId::new(),
                workflow_id: target.workflow_id,
                version_id: Some(target.version_id),
                definition: (*target.definition).clone(),
                trigger_node: target.node_id.clone(),
                mode: RunMode::Published,
                input: vec![item.clone()],
                target_node: None,
                reuse: BTreeMap::new(),
                parent: None,
                dedupe_key: Some(dedupe_key),
            };
            match self.state.engine().start(request).await {
                Ok(_handle) => {}
                Err(EngineError::Conflict(_)) => {
                    tracing::debug!(
                        credential_id = %self.credential_id,
                        workflow_id = %target.workflow_id,
                        node_id = %target.node_id,
                        update_id = message.update_id,
                        "Skipping a Telegram update that was already delivered to this workflow."
                    );
                }
                Err(
                    error @ (EngineError::Store(_)
                    | EngineError::Internal(_)
                    | EngineError::ShuttingDown),
                ) => {
                    return Err(HandlerError::new(error.to_string()));
                }
                Err(error) => {
                    tracing::warn!(
                        credential_id = %self.credential_id,
                        workflow_id = %target.workflow_id,
                        node_id = %target.node_id,
                        error = %error,
                        "A Telegram update could not start its workflow."
                    );
                }
            }
        }
        Ok(())
    }
}

struct SettingsOffsets {
    store: Arc<dyn Store>,
}

fn offset_key(credential_id: &str, bot_id: &str) -> String {
    format!("{OFFSET_SETTING_PREFIX}{credential_id}.{bot_id}")
}

#[async_trait]
impl OffsetStore for SettingsOffsets {
    async fn load(&self, credential_id: &str, bot_id: &str) -> Result<Option<i64>, String> {
        let key = offset_key(credential_id, bot_id);
        match self
            .store
            .get_setting(&key)
            .await
            .map_err(|error| format!("The stored update position could not be read: {error}"))?
        {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(number)) => number.as_i64().map(Some).ok_or_else(|| {
                "The stored Telegram update position is not a whole number.".to_owned()
            }),
            Some(_) => Err("The stored Telegram update position is not a whole number.".to_owned()),
        }
    }

    async fn save(&self, credential_id: &str, bot_id: &str, offset: i64) -> Result<(), String> {
        self.store
            .set_settings(BTreeMap::from([(
                offset_key(credential_id, bot_id),
                json!(offset),
            )]))
            .await
            .map_err(|error| format!("The Telegram update position could not be saved: {error}"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use ironpipe_core::{
        Credential, CredentialError, CredentialId, CredentialResolver, Secret, async_trait,
    };

    use super::*;

    struct FakeResolver(Result<Credential, CredentialError>);

    #[async_trait]
    impl CredentialResolver for FakeResolver {
        async fn get(&self, _id: &str) -> Result<Credential, CredentialError> {
            self.0.clone()
        }
    }

    fn credential(kind: &str, token: Option<&str>) -> Credential {
        let mut fields = BTreeMap::new();
        if let Some(token) = token {
            fields.insert("token".to_owned(), Secret::new(token));
        }
        Credential {
            id: CredentialId::new(),
            name: "Bot".into(),
            credential_type: kind.into(),
            fields,
        }
    }

    #[tokio::test]
    async fn credential_errors_are_classified() {
        let id = CredentialId::new();
        let missing = FakeResolver(Err(CredentialError::NotFound(id.to_string())));
        assert!(matches!(
            resolve_token_with(&missing, id).await,
            Resolution::Stop
        ));
        for error in [
            CredentialError::Unavailable("db down".into()),
            CredentialError::Decrypt,
        ] {
            let resolver = FakeResolver(Err(error));
            assert!(matches!(
                resolve_token_with(&resolver, id).await,
                Resolution::Retry
            ));
        }
        let wrong_type = FakeResolver(Ok(credential("bearer", Some("123456:secret"))));
        assert!(matches!(
            resolve_token_with(&wrong_type, id).await,
            Resolution::Stop
        ));
        let no_token = FakeResolver(Ok(credential("telegram", None)));
        assert!(matches!(
            resolve_token_with(&no_token, id).await,
            Resolution::Stop
        ));
        let bad_token = FakeResolver(Ok(credential("telegram", Some("not-a-token"))));
        assert!(matches!(
            resolve_token_with(&bad_token, id).await,
            Resolution::Stop
        ));
        let ready = FakeResolver(Ok(credential("telegram", Some("123456:rotated_secret"))));
        match resolve_token_with(&ready, id).await {
            Resolution::Ready { token, bot_id } => {
                assert_eq!(token.expose(), "123456:rotated_secret");
                assert_eq!(bot_id, "123456");
            }
            other => panic!(
                "expected ready, got {other:?}",
                other = match other {
                    Resolution::Stop => "stop",
                    Resolution::Retry => "retry",
                    Resolution::Ready { .. } => "ready",
                }
            ),
        }
    }

    #[test]
    fn temporary_credential_failures_keep_existing_pollers() {
        let id = CredentialId::new();
        let other = CredentialId::new();
        let desired = BTreeSet::from([other]);
        let retry = BTreeSet::from([id]);
        assert!(!should_remove_poller(&id, &desired, &retry));
        assert!(!should_remove_poller(&other, &desired, &retry));
        let gone = CredentialId::new();
        assert!(should_remove_poller(&gone, &desired, &retry));
    }
}
