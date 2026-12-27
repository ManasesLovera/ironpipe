use std::{
    collections::BTreeMap,
    sync::{Mutex, MutexGuard, PoisonError},
};

mod agent;

use async_trait::async_trait;
use chrono::{DateTime, SubsecRound, Utc};
use serde_json::Value;

use crate::{
    CredentialId, ResumeData, RunError, RunId, RunStatus, SessionId, StepStatus, TokenId,
    VersionId, Workflow, WorkflowId, store::*,
};

/// An in-memory implementation of every store trait.
///
/// One lock guards all data, so every method is atomic as the contracts require.
#[derive(Debug, Default)]
pub struct MemoryStore {
    data: Mutex<Data>,
}

#[derive(Debug, Default)]
struct Data {
    workflows: BTreeMap<WorkflowId, WorkflowRecord>,
    versions: BTreeMap<VersionId, WorkflowVersion>,
    triggers: Vec<ActiveTrigger>,
    runs: BTreeMap<RunId, RunRecord>,
    steps: BTreeMap<RunId, BTreeMap<String, StepRecord>>,
    suspensions: Vec<Suspension>,
    credentials: BTreeMap<CredentialId, StoredCredential>,
    variables: BTreeMap<String, Value>,
    chats: BTreeMap<(WorkflowId, String), Vec<ChatMessage>>,
    schedules: BTreeMap<(WorkflowId, String), DateTime<Utc>>,
    owner: Option<Owner>,
    sessions: BTreeMap<SessionId, Session>,
    tokens: BTreeMap<TokenId, ApiToken>,
    settings: BTreeMap<String, Value>,
    agent: agent::AgentData,
}

fn ms(time: DateTime<Utc>) -> DateTime<Utc> {
    time.trunc_subsecs(3)
}

fn count(n: usize) -> u64 {
    n as u64
}

fn take<T>(items: impl Iterator<Item = T>, limit: u32) -> Vec<T> {
    items.take(limit as usize).collect()
}

impl MemoryStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Data> {
        self.data.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Data {
    fn workflow(&mut self, id: WorkflowId) -> Result<&mut WorkflowRecord, StoreError> {
        self.workflows
            .get_mut(&id)
            .ok_or_else(|| StoreError::not_found("workflow", id))
    }

    fn check_revision(
        &mut self,
        id: WorkflowId,
        expected: u64,
    ) -> Result<&mut WorkflowRecord, StoreError> {
        let record = self.workflow(id)?;
        if record.revision == expected {
            Ok(record)
        } else {
            Err(StoreError::RevisionConflict {
                current: record.revision,
            })
        }
    }

    fn replace_draft(
        &mut self,
        id: WorkflowId,
        expected: u64,
        draft: Workflow,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError> {
        let record = self.check_revision(id, expected)?;
        record.draft = draft;
        record.revision += 1;
        record.updated_at = ms(now);
        Ok(record.clone())
    }

    fn unpublish(&mut self, id: WorkflowId, now: DateTime<Utc>) -> Result<(), StoreError> {
        let record = self.workflow(id)?;
        record.published_version_id = None;
        record.updated_at = ms(now);
        self.triggers.retain(|t| t.workflow_id != id);
        Ok(())
    }

    fn insert_run(&mut self, mut run: NewRun) -> Result<(), StoreError> {
        if !self.workflows.contains_key(&run.workflow_id) {
            return Err(StoreError::not_found("workflow", run.workflow_id));
        }
        if self.runs.contains_key(&run.id) {
            return Err(StoreError::AlreadyExists("run"));
        }
        if run.dedupe_key.is_some()
            && self
                .runs
                .values()
                .any(|r| r.run.dedupe_key == run.dedupe_key)
        {
            return Err(StoreError::AlreadyExists("run with this dedupe key"));
        }
        run.created_at = ms(run.created_at);
        self.runs.insert(
            run.id,
            RunRecord {
                run,
                status: RunStatus::Queued,
                error: None,
                started_at: None,
                ended_at: None,
            },
        );
        Ok(())
    }

    fn run(&mut self, id: RunId) -> Result<&mut RunRecord, StoreError> {
        self.runs
            .get_mut(&id)
            .ok_or_else(|| StoreError::not_found("run", id))
    }

    fn put_step(&mut self, run: RunId, mut step: StepRecord) -> Result<(), StoreError> {
        self.run(run)?;
        step.started_at = step.started_at.map(ms);
        step.ended_at = step.ended_at.map(ms);
        self.steps
            .entry(run)
            .or_default()
            .insert(step.node_id.clone(), step);
        Ok(())
    }

    fn remove_run(&mut self, id: RunId) {
        self.runs.remove(&id);
        self.steps.remove(&id);
        self.suspensions.retain(|s| s.run_id != id);
    }

    fn cancel_suspensions(&mut self, run: RunId, at: DateTime<Utc>) -> u64 {
        let mut cancelled = 0;
        for s in &mut self.suspensions {
            if s.run_id == run && s.claimed_at.is_none() && s.cancelled_at.is_none() {
                s.cancelled_at = Some(ms(at));
                cancelled += 1;
            }
        }
        cancelled
    }

    fn suspension_index(&self, key: &ClaimKey) -> Option<usize> {
        self.suspensions.iter().position(|s| match key {
            ClaimKey::Id(id) => s.id == *id,
            ClaimKey::Token(hash) => s.token_hash.as_ref() == Some(hash),
        })
    }

    fn open_suspensions(&self) -> impl Iterator<Item = &Suspension> {
        self.suspensions
            .iter()
            .filter(|s| s.claimed_at.is_none() && s.cancelled_at.is_none())
    }
}

fn summary(data: &Data, record: &WorkflowRecord) -> WorkflowSummary {
    let last_run = data
        .runs
        .values()
        .filter(|r| r.run.workflow_id == record.id)
        .max_by_key(|r| (r.run.created_at, r.run.id))
        .map(|r| WorkflowLastRun {
            id: r.run.id,
            status: r.status,
            started_at: r.started_at,
        });
    WorkflowSummary {
        id: record.id,
        name: record.draft.name.clone(),
        revision: record.revision,
        published_version_id: record.published_version_id,
        archived: record.archived,
        created_at: record.created_at,
        updated_at: record.updated_at,
        last_run,
    }
}

fn run_summary(record: &RunRecord) -> RunSummary {
    let run = &record.run;
    RunSummary {
        id: run.id,
        workflow_id: run.workflow_id,
        workflow_name: run.definition.name.clone(),
        version_id: run.version_id,
        trigger_node: run.trigger_node.clone(),
        mode: run.mode,
        status: record.status,
        parent_run_id: run.parent.as_ref().map(|p| p.run_id),
        error: record.error.clone(),
        created_at: run.created_at,
        started_at: record.started_at,
        ended_at: record.ended_at,
    }
}

#[async_trait]
impl WorkflowStore for MemoryStore {
    async fn create_workflow(
        &self,
        id: WorkflowId,
        draft: Workflow,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError> {
        let mut data = self.lock();
        if data.workflows.contains_key(&id) {
            return Err(StoreError::AlreadyExists("workflow"));
        }
        let record = WorkflowRecord {
            id,
            draft,
            revision: 1,
            published_version_id: None,
            archived: false,
            created_at: ms(now),
            updated_at: ms(now),
        };
        data.workflows.insert(id, record.clone());
        Ok(record)
    }

    async fn get_workflow(&self, id: WorkflowId) -> Result<Option<WorkflowRecord>, StoreError> {
        Ok(self.lock().workflows.get(&id).cloned())
    }

    async fn list_workflows(&self, filter: &WorkflowFilter) -> Result<WorkflowPage, StoreError> {
        let data = self.lock();
        let search = filter.search.as_ref().map(|s| s.to_ascii_lowercase());
        let mut rows: Vec<&WorkflowRecord> = data
            .workflows
            .values()
            .filter(|w| w.archived == filter.archived)
            .filter(|w| {
                search
                    .as_ref()
                    .is_none_or(|s| w.draft.name.to_ascii_lowercase().contains(s))
            })
            .collect();
        match filter.sort {
            WorkflowSort::Updated => {
                rows.sort_by_key(|w| std::cmp::Reverse((w.updated_at, w.id)));
            }
            WorkflowSort::Created => {
                rows.sort_by_key(|w| std::cmp::Reverse((w.created_at, w.id)));
            }
            WorkflowSort::Name => {
                rows.sort_by_key(|w| (w.draft.name.to_ascii_lowercase(), w.id));
            }
        }
        let total = count(rows.len());
        let offset = usize::try_from(filter.offset).unwrap_or(usize::MAX);
        Ok(WorkflowPage {
            workflows: take(
                rows.into_iter().skip(offset).map(|w| summary(&data, w)),
                filter.limit,
            ),
            total,
        })
    }

    async fn save_draft(
        &self,
        id: WorkflowId,
        expected_revision: u64,
        draft: Workflow,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError> {
        self.lock().replace_draft(id, expected_revision, draft, now)
    }

    async fn set_archived(
        &self,
        id: WorkflowId,
        archived: bool,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        if archived {
            data.unpublish(id, now)?;
        }
        let record = data.workflow(id)?;
        record.archived = archived;
        record.updated_at = ms(now);
        Ok(())
    }

    async fn publish(&self, publish: Publish) -> Result<WorkflowVersion, StoreError> {
        let mut data = self.lock();
        let id = publish.workflow_id;
        let record = data.check_revision(id, publish.expected_revision)?;
        if record.archived {
            return Err(StoreError::Conflict(
                "an archived workflow cannot be published",
            ));
        }
        let definition = record.draft.clone();
        if data.versions.contains_key(&publish.version_id) {
            return Err(StoreError::AlreadyExists("version"));
        }
        for (i, spec) in publish.triggers.iter().enumerate() {
            let Some(path) = &spec.path else { continue };
            let same = |other: &TriggerSpec| {
                other.kind == spec.kind && other.method == spec.method && other.path == spec.path
            };
            let owner = data
                .triggers
                .iter()
                .find(|t| t.workflow_id != id && same(&t.trigger))
                .map(|t| t.workflow_id)
                .or_else(|| publish.triggers[..i].iter().any(same).then_some(id));
            if let Some(owner) = owner {
                return Err(StoreError::PathConflict {
                    workflow_id: owner,
                    workflow_name: data.workflow(owner)?.draft.name.clone(),
                    path: path.clone(),
                });
            }
        }
        let number = 1 + count(
            data.versions
                .values()
                .filter(|v| v.summary.workflow_id == id)
                .count(),
        );
        let version = WorkflowVersion {
            summary: VersionSummary {
                id: publish.version_id,
                workflow_id: id,
                number,
                name: publish.name,
                description: publish.description,
                created_at: ms(publish.now),
            },
            definition,
        };
        data.versions.insert(publish.version_id, version.clone());
        data.unpublish(id, publish.now)?;
        data.workflow(id)?.published_version_id = Some(publish.version_id);
        data.triggers
            .extend(publish.triggers.into_iter().map(|trigger| ActiveTrigger {
                workflow_id: id,
                version_id: publish.version_id,
                trigger,
            }));
        Ok(version)
    }

    async fn unpublish(&self, id: WorkflowId, now: DateTime<Utc>) -> Result<(), StoreError> {
        self.lock().unpublish(id, now)
    }

    async fn list_versions(&self, id: WorkflowId) -> Result<Vec<WorkflowVersion>, StoreError> {
        let mut versions: Vec<WorkflowVersion> = self
            .lock()
            .versions
            .values()
            .filter(|v| v.summary.workflow_id == id)
            .cloned()
            .collect();
        versions.sort_by_key(|v| std::cmp::Reverse(v.summary.number));
        Ok(versions)
    }

    async fn get_version(&self, id: VersionId) -> Result<Option<WorkflowVersion>, StoreError> {
        Ok(self.lock().versions.get(&id).cloned())
    }

    async fn restore_version(
        &self,
        id: WorkflowId,
        version_id: VersionId,
        expected_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError> {
        let mut data = self.lock();
        let definition = data
            .versions
            .get(&version_id)
            .filter(|v| v.summary.workflow_id == id)
            .map(|v| v.definition.clone())
            .ok_or_else(|| StoreError::not_found("version", version_id))?;
        data.replace_draft(id, expected_revision, definition, now)
    }

    async fn find_active_triggers(
        &self,
        filter: &TriggerFilter,
    ) -> Result<Vec<ActiveTrigger>, StoreError> {
        let mut found: Vec<ActiveTrigger> = self
            .lock()
            .triggers
            .iter()
            .filter(|t| {
                filter.kind.is_none_or(|k| t.trigger.kind == k)
                    && filter.workflow_id.is_none_or(|w| t.workflow_id == w)
                    && (filter.method.is_none() || t.trigger.method == filter.method)
                    && (filter.path.is_none() || t.trigger.path == filter.path)
            })
            .cloned()
            .collect();
        found.sort_by(|a, b| {
            (a.workflow_id, &a.trigger.node_id).cmp(&(b.workflow_id, &b.trigger.node_id))
        });
        Ok(found)
    }
}

#[async_trait]
impl RunStore for MemoryStore {
    async fn create_run(&self, run: NewRun) -> Result<(), StoreError> {
        self.lock().insert_run(run)
    }

    async fn set_run_status(
        &self,
        id: RunId,
        status: RunStatus,
        error: Option<RunError>,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        let record = data.run(id)?;
        if record.status.is_terminal() {
            return Err(StoreError::Conflict("the run has already ended"));
        }
        record.status = status;
        record.error = error;
        if status == RunStatus::Running {
            record.started_at.get_or_insert(ms(at));
        }
        if status.is_terminal() {
            record.ended_at = Some(ms(at));
            data.cancel_suspensions(id, at);
        }
        Ok(())
    }

    async fn save_step(&self, run: RunId, step: StepRecord) -> Result<(), StoreError> {
        self.lock().put_step(run, step)
    }

    async fn load_run(&self, id: RunId) -> Result<Option<RunState>, StoreError> {
        let data = self.lock();
        Ok(data.runs.get(&id).map(|run| {
            let mut steps: Vec<StepRecord> = data
                .steps
                .get(&id)
                .map(|steps| steps.values().cloned().collect())
                .unwrap_or_default();
            steps.sort_by_key(|s| s.seq);
            RunState {
                run: run.clone(),
                steps,
            }
        }))
    }

    async fn list_runs(&self, filter: &RunFilter) -> Result<RunPage, StoreError> {
        let data = self.lock();
        let after = filter.after.map(|c| (c.created_at, c.id));
        let mut rows: Vec<&RunRecord> = data
            .runs
            .values()
            .filter(|r| {
                let run = &r.run;
                filter.workflow_id.is_none_or(|w| run.workflow_id == w)
                    && filter
                        .trigger_node
                        .as_ref()
                        .is_none_or(|n| &run.trigger_node == n)
                    && (filter.statuses.is_empty() || filter.statuses.contains(&r.status))
                    && filter.mode.is_none_or(|m| run.mode == m)
                    && filter
                        .parent_run_id
                        .is_none_or(|p| run.parent.as_ref().is_some_and(|x| x.run_id == p))
                    && filter.created_from.is_none_or(|t| run.created_at >= t)
                    && filter.created_before.is_none_or(|t| run.created_at < t)
                    && after.is_none_or(|a| (run.created_at, run.id) < a)
            })
            .collect();
        rows.sort_by_key(|r| std::cmp::Reverse((r.run.created_at, r.run.id)));
        let limit = filter.limit as usize;
        let next = (rows.len() > limit)
            .then(|| limit.checked_sub(1).map(|last| &rows[last].run))
            .flatten()
            .map(|run| RunCursor {
                created_at: run.created_at,
                id: run.id,
            });
        Ok(RunPage {
            runs: take(rows.into_iter().map(run_summary), filter.limit),
            next,
        })
    }

    async fn delete_run(&self, id: RunId) -> Result<(), StoreError> {
        let mut data = self.lock();
        if !data.run(id)?.status.is_terminal() {
            return Err(StoreError::Conflict("an active run cannot be deleted"));
        }
        data.remove_run(id);
        Ok(())
    }

    async fn delete_runs_ended_before(
        &self,
        cutoff: DateTime<Utc>,
        limit: u32,
    ) -> Result<u64, StoreError> {
        let mut data = self.lock();
        let mut old: Vec<(DateTime<Utc>, RunId)> = data
            .runs
            .values()
            .filter_map(|r| Some((r.ended_at?, r.run.id)))
            .filter(|(ended, _)| *ended < cutoff)
            .collect();
        old.sort_unstable();
        old.truncate(limit as usize);
        for &(_, id) in &old {
            data.remove_run(id);
        }
        Ok(count(old.len()))
    }

    async fn find_interrupted(&self) -> Result<Vec<RunRecord>, StoreError> {
        let mut runs: Vec<RunRecord> = self
            .lock()
            .runs
            .values()
            .filter(|r| matches!(r.status, RunStatus::Queued | RunStatus::Running))
            .cloned()
            .collect();
        runs.sort_by_key(|r| (r.run.created_at, r.run.id));
        Ok(runs)
    }
}

#[async_trait]
impl SuspensionStore for MemoryStore {
    async fn create_suspension(
        &self,
        mut suspension: Suspension,
        step: StepRecord,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        if data.run(suspension.run_id)?.status.is_terminal() {
            return Err(StoreError::Conflict("the run has already ended"));
        }
        if data.suspensions.iter().any(|s| {
            s.id == suspension.id
                || (s.token_hash.is_some() && s.token_hash == suspension.token_hash)
        }) {
            return Err(StoreError::AlreadyExists("suspension"));
        }
        suspension.created_at = ms(suspension.created_at);
        suspension.wake_at = suspension.wake_at.map(ms);
        data.put_step(suspension.run_id, step)?;
        data.suspensions.push(suspension);
        Ok(())
    }

    async fn find_suspension(&self, key: &ClaimKey) -> Result<Option<Suspension>, StoreError> {
        let data = self.lock();
        Ok(data
            .suspension_index(key)
            .map(|i| data.suspensions[i].clone()))
    }

    async fn claim(
        &self,
        key: &ClaimKey,
        resume: ResumeData,
        at: DateTime<Utc>,
    ) -> Result<ClaimOutcome, StoreError> {
        let mut data = self.lock();
        let Some(i) = data.suspension_index(key) else {
            return Ok(ClaimOutcome::NotFound);
        };
        let suspension = &mut data.suspensions[i];
        if suspension.claimed_at.is_some() {
            Ok(ClaimOutcome::AlreadyClaimed)
        } else if suspension.cancelled_at.is_some() {
            Ok(ClaimOutcome::Cancelled)
        } else {
            suspension.claimed_at = Some(ms(at));
            suspension.resume_data = Some(resume);
            Ok(ClaimOutcome::Claimed(Box::new(suspension.clone())))
        }
    }

    async fn list_suspensions(&self, run: RunId) -> Result<Vec<Suspension>, StoreError> {
        let mut found: Vec<Suspension> = self
            .lock()
            .suspensions
            .iter()
            .filter(|s| s.run_id == run)
            .cloned()
            .collect();
        found.sort_by_key(|s| (s.created_at, s.id));
        Ok(found)
    }

    async fn find_by_child(&self, child: RunId) -> Result<Vec<Suspension>, StoreError> {
        let mut found: Vec<Suspension> = self
            .lock()
            .open_suspensions()
            .filter(|s| s.child_run_ids.contains(&child))
            .cloned()
            .collect();
        found.sort_by_key(|s| (s.created_at, s.id));
        Ok(found)
    }

    async fn list_due(
        &self,
        now: DateTime<Utc>,
        limit: u32,
    ) -> Result<Vec<Suspension>, StoreError> {
        let mut due: Vec<Suspension> = self
            .lock()
            .open_suspensions()
            .filter(|s| s.wake_at.is_some_and(|t| t <= now))
            .cloned()
            .collect();
        due.sort_by_key(|s| (s.wake_at, s.id));
        due.truncate(limit as usize);
        Ok(due)
    }

    async fn next_wake_at(&self) -> Result<Option<DateTime<Utc>>, StoreError> {
        Ok(self
            .lock()
            .open_suspensions()
            .filter_map(|s| s.wake_at)
            .min())
    }

    async fn claimed_pending(&self) -> Result<Vec<Suspension>, StoreError> {
        let data = self.lock();
        let mut found: Vec<Suspension> = data
            .suspensions
            .iter()
            .filter(|s| {
                s.claimed_at.is_some()
                    && data
                        .runs
                        .get(&s.run_id)
                        .is_some_and(|r| !r.status.is_terminal())
                    && data
                        .steps
                        .get(&s.run_id)
                        .and_then(|steps| steps.get(&s.node_id))
                        .is_some_and(|step| step.status == StepStatus::Waiting)
            })
            .cloned()
            .collect();
        found.sort_by_key(|s| (s.created_at, s.id));
        Ok(found)
    }

    async fn cancel_suspensions(&self, run: RunId, at: DateTime<Utc>) -> Result<u64, StoreError> {
        Ok(self.lock().cancel_suspensions(run, at))
    }
}

#[async_trait]
impl CredentialStore for MemoryStore {
    async fn create_credential(&self, mut credential: StoredCredential) -> Result<(), StoreError> {
        let mut data = self.lock();
        if data.credentials.contains_key(&credential.meta.id) {
            return Err(StoreError::AlreadyExists("credential"));
        }
        credential.meta.created_at = ms(credential.meta.created_at);
        credential.meta.updated_at = ms(credential.meta.updated_at);
        data.credentials.insert(credential.meta.id, credential);
        Ok(())
    }

    async fn get_credential(
        &self,
        id: CredentialId,
    ) -> Result<Option<StoredCredential>, StoreError> {
        Ok(self.lock().credentials.get(&id).cloned())
    }

    async fn list_credentials(&self) -> Result<Vec<CredentialMeta>, StoreError> {
        Ok(self
            .lock()
            .credentials
            .values()
            .map(|c| c.meta.clone())
            .collect())
    }

    async fn update_credential(&self, mut credential: StoredCredential) -> Result<(), StoreError> {
        let mut data = self.lock();
        let id = credential.meta.id;
        let stored = data
            .credentials
            .get_mut(&id)
            .ok_or_else(|| StoreError::not_found("credential", id))?;
        credential.meta.created_at = ms(credential.meta.created_at);
        credential.meta.updated_at = ms(credential.meta.updated_at);
        *stored = credential;
        Ok(())
    }

    async fn replace_blobs(
        &self,
        blobs: Vec<(CredentialId, EncryptedBlob)>,
    ) -> Result<(), StoreError> {
        let mut data = self.lock();
        if let Some((id, _)) = blobs
            .iter()
            .find(|(id, _)| !data.credentials.contains_key(id))
        {
            return Err(StoreError::not_found("credential", id));
        }
        for (id, blob) in blobs {
            if let Some(stored) = data.credentials.get_mut(&id) {
                stored.blob = blob;
            }
        }
        Ok(())
    }

    async fn delete_credential(&self, id: CredentialId) -> Result<(), StoreError> {
        match self.lock().credentials.remove(&id) {
            Some(_) => Ok(()),
            None => Err(StoreError::not_found("credential", id)),
        }
    }
}

#[async_trait]
impl VariableStore for MemoryStore {
    async fn list_variables(&self) -> Result<BTreeMap<String, Value>, StoreError> {
        Ok(self.lock().variables.clone())
    }

    async fn get_variable(&self, key: &str) -> Result<Option<Value>, StoreError> {
        Ok(self.lock().variables.get(key).cloned())
    }

    async fn set_variable(&self, key: &str, value: Value) -> Result<(), StoreError> {
        self.lock().variables.insert(key.to_owned(), value);
        Ok(())
    }

    async fn delete_variable(&self, key: &str) -> Result<(), StoreError> {
        match self.lock().variables.remove(key) {
            Some(_) => Ok(()),
            None => Err(StoreError::not_found("variable", key)),
        }
    }

    async fn replace_variables(
        &self,
        variables: BTreeMap<String, Value>,
    ) -> Result<(), StoreError> {
        self.lock().variables = variables;
        Ok(())
    }
}

#[async_trait]
impl ChatStore for MemoryStore {
    async fn append_messages(
        &self,
        workflow: WorkflowId,
        session: &str,
        messages: Vec<ChatMessage>,
    ) -> Result<(), StoreError> {
        self.lock()
            .chats
            .entry((workflow, session.to_owned()))
            .or_default()
            .extend(messages.into_iter().map(|m| ChatMessage {
                created_at: ms(m.created_at),
                ..m
            }));
        Ok(())
    }

    async fn last_messages(
        &self,
        workflow: WorkflowId,
        session: &str,
        limit: u32,
    ) -> Result<Vec<ChatMessage>, StoreError> {
        let data = self.lock();
        let messages = data.chats.get(&(workflow, session.to_owned()));
        Ok(messages.map_or_else(Vec::new, |m| {
            m[m.len().saturating_sub(limit as usize)..].to_vec()
        }))
    }
}

#[async_trait]
impl ScheduleStore for MemoryStore {
    async fn last_fired(
        &self,
        workflow: WorkflowId,
        node_id: &str,
    ) -> Result<Option<DateTime<Utc>>, StoreError> {
        Ok(self
            .lock()
            .schedules
            .get(&(workflow, node_id.to_owned()))
            .copied())
    }

    async fn fire(
        &self,
        workflow: WorkflowId,
        node_id: &str,
        fired_at: DateTime<Utc>,
        run: Option<NewRun>,
    ) -> Result<bool, StoreError> {
        let mut data = self.lock();
        let key = (workflow, node_id.to_owned());
        let fired_at = ms(fired_at);
        if data
            .schedules
            .get(&key)
            .is_some_and(|&last| last >= fired_at)
        {
            return Ok(false);
        }
        if let Some(run) = run {
            data.insert_run(run)?;
        }
        data.schedules.insert(key, fired_at);
        Ok(true)
    }
}

#[async_trait]
impl AuthStore for MemoryStore {
    async fn create_owner(&self, mut owner: Owner) -> Result<(), StoreError> {
        let mut data = self.lock();
        if data.owner.is_some() {
            return Err(StoreError::AlreadyExists("owner"));
        }
        owner.created_at = ms(owner.created_at);
        data.owner = Some(owner);
        Ok(())
    }

    async fn owner(&self) -> Result<Option<Owner>, StoreError> {
        Ok(self.lock().owner.clone())
    }

    async fn set_profile(&self, full_name: String, email: String) -> Result<(), StoreError> {
        match &mut self.lock().owner {
            Some(owner) => {
                owner.full_name = full_name;
                owner.email = email;
                Ok(())
            }
            None => Err(StoreError::not_found("owner", "")),
        }
    }

    async fn set_password_hash(&self, hash: String) -> Result<(), StoreError> {
        match &mut self.lock().owner {
            Some(owner) => {
                owner.password_hash = hash;
                Ok(())
            }
            None => Err(StoreError::not_found("owner", "")),
        }
    }

    async fn create_session(&self, mut session: Session) -> Result<(), StoreError> {
        let mut data = self.lock();
        if data.sessions.contains_key(&session.id)
            || data
                .sessions
                .values()
                .any(|s| s.token_hash == session.token_hash)
        {
            return Err(StoreError::AlreadyExists("session"));
        }
        session.created_at = ms(session.created_at);
        session.expires_at = ms(session.expires_at);
        session.last_seen_at = ms(session.last_seen_at);
        data.sessions.insert(session.id, session);
        Ok(())
    }

    async fn find_session(&self, hash: &TokenHash) -> Result<Option<Session>, StoreError> {
        Ok(self
            .lock()
            .sessions
            .values()
            .find(|s| &s.token_hash == hash)
            .cloned())
    }

    async fn list_sessions(&self) -> Result<Vec<Session>, StoreError> {
        Ok(self.lock().sessions.values().cloned().collect())
    }

    async fn touch_session(&self, id: SessionId, at: DateTime<Utc>) -> Result<(), StoreError> {
        let mut data = self.lock();
        let session = data
            .sessions
            .get_mut(&id)
            .ok_or_else(|| StoreError::not_found("session", id))?;
        session.last_seen_at = ms(at);
        Ok(())
    }

    async fn delete_session(&self, id: SessionId) -> Result<(), StoreError> {
        match self.lock().sessions.remove(&id) {
            Some(_) => Ok(()),
            None => Err(StoreError::not_found("session", id)),
        }
    }

    async fn delete_sessions_except(&self, keep: Option<SessionId>) -> Result<u64, StoreError> {
        let mut data = self.lock();
        let before = data.sessions.len();
        data.sessions.retain(|id, _| Some(*id) == keep);
        Ok(count(before - data.sessions.len()))
    }

    async fn delete_expired_sessions(&self, now: DateTime<Utc>) -> Result<u64, StoreError> {
        let mut data = self.lock();
        let before = data.sessions.len();
        data.sessions.retain(|_, s| s.expires_at > now);
        Ok(count(before - data.sessions.len()))
    }

    async fn create_token(&self, mut token: ApiToken) -> Result<(), StoreError> {
        let mut data = self.lock();
        if data.tokens.contains_key(&token.id)
            || data
                .tokens
                .values()
                .any(|t| t.token_hash == token.token_hash)
        {
            return Err(StoreError::AlreadyExists("token"));
        }
        token.created_at = ms(token.created_at);
        token.last_used_at = token.last_used_at.map(ms);
        data.tokens.insert(token.id, token);
        Ok(())
    }

    async fn find_token(&self, hash: &TokenHash) -> Result<Option<ApiToken>, StoreError> {
        Ok(self
            .lock()
            .tokens
            .values()
            .find(|t| &t.token_hash == hash)
            .cloned())
    }

    async fn list_tokens(&self) -> Result<Vec<ApiToken>, StoreError> {
        Ok(self.lock().tokens.values().cloned().collect())
    }

    async fn touch_token(&self, id: TokenId, at: DateTime<Utc>) -> Result<(), StoreError> {
        let mut data = self.lock();
        let token = data
            .tokens
            .get_mut(&id)
            .ok_or_else(|| StoreError::not_found("token", id))?;
        token.last_used_at = Some(ms(at));
        Ok(())
    }

    async fn delete_token(&self, id: TokenId) -> Result<(), StoreError> {
        match self.lock().tokens.remove(&id) {
            Some(_) => Ok(()),
            None => Err(StoreError::not_found("token", id)),
        }
    }
}

#[async_trait]
impl SettingsStore for MemoryStore {
    async fn get_setting(&self, key: &str) -> Result<Option<Value>, StoreError> {
        Ok(self.lock().settings.get(key).cloned())
    }

    async fn set_settings(&self, values: BTreeMap<String, Value>) -> Result<(), StoreError> {
        let mut data = self.lock();
        for (key, value) in values {
            if value.is_null() {
                data.settings.remove(&key);
            } else {
                data.settings.insert(key, value);
            }
        }
        Ok(())
    }
}
