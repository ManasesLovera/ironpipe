//! Behavior every store must have. Call [`run_all`] from the store's tests:
//!
//! ```text
//! #[tokio::test]
//! async fn conforms() {
//!     conformance::run_all(|| async { SqliteStore::open_temporary().await }).await;
//! }
//! ```
//!
//! Each check gets a new, empty store from `make`. A failed check panics. Every check is
//! also public, so it can run as its own test.

mod agents;

pub use agents::agents;

use std::{collections::BTreeMap, future::Future, sync::Arc};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::{
    CredentialId, NodeError, ParentRun, PortMap, ResumeData, RunError, RunId, RunMode, RunStatus,
    SessionId, StepStatus, SuspendKind, SuspensionId, TokenId, VersionId, Workflow, WorkflowId,
    store::*,
};

/// Concurrent callers in the race checks.
const RACERS: usize = 50;

fn at(seconds: i64) -> DateTime<Utc> {
    // With milliseconds, so a store that drops them fails.
    DateTime::from_timestamp_millis(1_767_225_600_123 + seconds * 1000).expect("valid time")
}

async fn workflow(store: &impl Store, name: &str) -> WorkflowId {
    let id = WorkflowId::new();
    store
        .create_workflow(id, Workflow::new(name), at(0))
        .await
        .expect("create workflow");
    id
}

fn new_run(workflow_id: WorkflowId, created: i64) -> NewRun {
    NewRun {
        id: RunId::new(),
        workflow_id,
        version_id: None,
        definition: Workflow::new("Run copy"),
        trigger_node: "start".into(),
        mode: RunMode::Manual,
        input: Vec::new(),
        target_node: None,
        reuse: BTreeMap::new(),
        parent: None,
        dedupe_key: None,
        created_at: at(created),
    }
}

async fn run(store: &impl Store, workflow_id: WorkflowId, created: i64) -> RunId {
    let run = new_run(workflow_id, created);
    let id = run.id;
    store.create_run(run).await.expect("create run");
    id
}

fn step(node_id: &str, seq: u64, status: StepStatus) -> StepRecord {
    StepRecord {
        node_id: node_id.into(),
        seq,
        status,
        attempts: 1,
        input: PortMap::new(),
        output: None,
        error: None,
        logs: Vec::new(),
        started_at: Some(at(1)),
        ended_at: None,
    }
}

fn suspension(run_id: RunId, node_id: &str, token: u8, wake: Option<i64>) -> Suspension {
    Suspension {
        id: SuspensionId::new(),
        run_id,
        node_id: node_id.into(),
        kind: SuspendKind::Approval,
        token_hash: Some(TokenHash(vec![token; 32])),
        wake_at: wake.map(at),
        page: json!({ "title": "Approve" }),
        child_run_ids: Vec::new(),
        created_at: at(2),
        claimed_at: None,
        resume_data: None,
        cancelled_at: None,
    }
}

async fn suspend(store: &impl Store, s: &Suspension) {
    store
        .create_suspension(s.clone(), step(&s.node_id, 1, StepStatus::Waiting))
        .await
        .expect("create suspension");
}

fn publish(workflow_id: WorkflowId, revision: u64, path: Option<&str>) -> Publish {
    Publish {
        workflow_id,
        expected_revision: revision,
        version_id: VersionId::new(),
        name: "v".into(),
        description: String::new(),
        triggers: path
            .map(|path| TriggerSpec {
                node_id: "hook".into(),
                kind: TriggerKind::Webhook,
                method: Some("POST".into()),
                path: Some(path.into()),
            })
            .into_iter()
            .collect(),
        now: at(5),
    }
}

/// Runs `call` from many tasks at once and returns the results.
async fn race<S, T, F, Fut>(store: &Arc<S>, call: F) -> Vec<T>
where
    S: Store,
    T: Send + 'static,
    F: Fn(Arc<S>, usize) -> Fut,
    Fut: Future<Output = T> + Send + 'static,
{
    let tasks: Vec<_> = (0..RACERS)
        .map(|i| tokio::spawn(call(Arc::clone(store), i)))
        .collect();
    let mut results = Vec::with_capacity(RACERS);
    for task in tasks {
        results.push(task.await.expect("task"));
    }
    results
}

/// Runs every check.
pub async fn run_all<S, F, Fut>(make: F)
where
    S: Store,
    F: Fn() -> Fut,
    Fut: Future<Output = S>,
{
    drafts(make().await).await;
    publishing(make().await).await;
    runs(make().await).await;
    run_lists(make().await).await;
    last_runs(make().await).await;
    suspensions(make().await).await;
    credentials(make().await).await;
    variables_and_settings(make().await).await;
    chat(make().await).await;
    schedules(make().await).await;
    auth(make().await).await;
    concurrency(make().await).await;
    agents::agents(&make).await;
}

/// Draft create, read, revision check, search, sort, paging, and archive.
pub async fn drafts(store: impl Store) {
    let id = workflow(&store, "Beta").await;
    let other = workflow(&store, "alpha").await;
    let again = store.create_workflow(id, Workflow::new("x"), at(0)).await;
    assert!(matches!(again, Err(StoreError::AlreadyExists(_))));

    let record = store.get_workflow(id).await.unwrap().unwrap();
    assert_eq!((record.revision, record.created_at), (1, at(0)));
    assert_eq!(store.get_workflow(WorkflowId::new()).await.unwrap(), None);

    let saved = store
        .save_draft(id, 1, Workflow::new("Gamma"), at(10))
        .await
        .unwrap();
    assert_eq!((saved.revision, saved.updated_at), (2, at(10)));
    let stale = store.save_draft(id, 1, Workflow::new("Lost"), at(11)).await;
    assert_eq!(stale, Err(StoreError::RevisionConflict { current: 2 }));
    assert_eq!(store.get_workflow(id).await.unwrap().unwrap(), saved);
    let missing = store
        .save_draft(WorkflowId::new(), 1, Workflow::new("x"), at(11))
        .await;
    assert!(matches!(missing, Err(StoreError::NotFound { .. })));

    let filter = WorkflowFilter {
        sort: WorkflowSort::Name,
        limit: 10,
        ..WorkflowFilter::default()
    };
    let ids = |page: WorkflowPage| page.workflows.iter().map(|w| w.id).collect::<Vec<_>>();
    assert_eq!(
        ids(store.list_workflows(&filter).await.unwrap()),
        [other, id]
    );
    let updated = WorkflowFilter {
        sort: WorkflowSort::Updated,
        offset: 1,
        ..filter.clone()
    };
    let page = store.list_workflows(&updated).await.unwrap();
    assert_eq!((page.total, ids(page)), (2, vec![other]));
    let search = WorkflowFilter {
        search: Some("AMM".into()),
        ..filter.clone()
    };
    assert_eq!(ids(store.list_workflows(&search).await.unwrap()), [id]);

    store.set_archived(id, true, at(12)).await.unwrap();
    assert_eq!(ids(store.list_workflows(&filter).await.unwrap()), [other]);
    let archived = WorkflowFilter {
        archived: true,
        ..filter
    };
    assert_eq!(ids(store.list_workflows(&archived).await.unwrap()), [id]);
    let refused = store.publish(publish(id, 2, None)).await;
    assert!(matches!(refused, Err(StoreError::Conflict(_))));
}

/// Versions, active triggers, path conflicts, restore, and unpublish.
pub async fn publishing(store: impl Store) {
    let first = workflow(&store, "First").await;
    let second = workflow(&store, "Second").await;
    let v1 = store.publish(publish(first, 1, Some("a"))).await.unwrap();
    assert_eq!(v1.summary.number, 1);
    assert_eq!(
        store.get_version(v1.summary.id).await.unwrap(),
        Some(v1.clone())
    );
    let record = store.get_workflow(first).await.unwrap().unwrap();
    assert_eq!(record.published_version_id, Some(v1.summary.id));

    let taken = store.publish(publish(second, 1, Some("a"))).await;
    match taken {
        Err(StoreError::PathConflict {
            workflow_id,
            workflow_name,
            path,
        }) => assert_eq!(
            (workflow_id, workflow_name, path),
            (first, "First".into(), "a".into())
        ),
        other => panic!("expected a path conflict, got {other:?}"),
    }
    let failed = store.get_workflow(second).await.unwrap().unwrap();
    assert_eq!(failed.published_version_id, None);
    assert!(store.list_versions(second).await.unwrap().is_empty());
    let stale = store.publish(publish(first, 9, None)).await;
    assert_eq!(stale, Err(StoreError::RevisionConflict { current: 1 }));

    // Publishing again replaces the triggers, so the old path becomes free.
    let draft = Workflow::new("Changed");
    store.save_draft(first, 1, draft, at(6)).await.unwrap();
    let v2 = store.publish(publish(first, 2, Some("b"))).await.unwrap();
    assert_eq!(v2.summary.number, 2);
    let numbers: Vec<u64> = store
        .list_versions(first)
        .await
        .unwrap()
        .iter()
        .map(|v| v.summary.number)
        .collect();
    assert_eq!(numbers, [2, 1]);
    store.publish(publish(second, 1, Some("a"))).await.unwrap();

    let by_path = TriggerFilter {
        kind: Some(TriggerKind::Webhook),
        method: Some("POST".into()),
        path: Some("b".into()),
        workflow_id: None,
    };
    let found = store.find_active_triggers(&by_path).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].workflow_id, found[0].version_id),
        (first, v2.summary.id)
    );

    let foreign = store.restore_version(second, v1.summary.id, 1, at(7)).await;
    assert!(matches!(foreign, Err(StoreError::NotFound { .. })));
    let restored = store
        .restore_version(first, v1.summary.id, 2, at(7))
        .await
        .unwrap();
    assert_eq!((restored.revision, restored.draft), (3, v1.definition));
    assert_eq!(restored.published_version_id, Some(v2.summary.id));

    store.unpublish(first, at(8)).await.unwrap();
    assert!(
        store
            .find_active_triggers(&by_path)
            .await
            .unwrap()
            .is_empty()
    );
    store.set_archived(second, true, at(9)).await.unwrap();
    let all = TriggerFilter::default();
    assert!(store.find_active_triggers(&all).await.unwrap().is_empty());
    let archived = store.get_workflow(second).await.unwrap().unwrap();
    assert_eq!(archived.published_version_id, None);
}

/// Run creation, status changes, steps, recovery, deletion, and retention.
pub async fn runs(store: impl Store) {
    let wf = workflow(&store, "W").await;
    let orphan = store.create_run(new_run(WorkflowId::new(), 0)).await;
    assert!(matches!(orphan, Err(StoreError::NotFound { .. })));

    let mut new = new_run(wf, 1);
    new.dedupe_key = Some("once".into());
    new.input = vec![crate::Item::default()];
    store.create_run(new.clone()).await.unwrap();
    let duplicate = store.create_run(new.clone()).await;
    assert!(matches!(duplicate, Err(StoreError::AlreadyExists(_))));
    let mut same_key = new_run(wf, 1);
    same_key.dedupe_key = new.dedupe_key.clone();
    let duplicate = store.create_run(same_key).await;
    assert!(matches!(duplicate, Err(StoreError::AlreadyExists(_))));

    let id = new.id;
    let state = store.load_run(id).await.unwrap().unwrap();
    assert_eq!(state.run.run, new);
    assert_eq!(state.run.status, RunStatus::Queued);
    assert_eq!(store.find_interrupted().await.unwrap().len(), 1);

    store
        .set_run_status(id, RunStatus::Running, None, at(2))
        .await
        .unwrap();
    store
        .save_step(id, step("b", 2, StepStatus::Running))
        .await
        .unwrap();
    store
        .save_step(id, step("a", 1, StepStatus::Success))
        .await
        .unwrap();
    let mut done = step("b", 2, StepStatus::Success);
    done.output = Some(PortMap::from([(
        "main".into(),
        vec![crate::Item::default()],
    )]));
    store.save_step(id, done.clone()).await.unwrap();
    let state = store.load_run(id).await.unwrap().unwrap();
    assert_eq!(state.steps, [step("a", 1, StepStatus::Success), done]);
    assert_eq!(state.run.started_at, Some(at(2)));
    let missing = store
        .save_step(RunId::new(), step("a", 1, StepStatus::Running))
        .await;
    assert!(matches!(missing, Err(StoreError::NotFound { .. })));

    assert!(matches!(
        store.delete_run(id).await,
        Err(StoreError::Conflict(_))
    ));
    store
        .set_run_status(id, RunStatus::Waiting, None, at(3))
        .await
        .unwrap();
    assert!(store.find_interrupted().await.unwrap().is_empty());
    assert_eq!(
        store.delete_runs_ended_before(at(100), 10).await.unwrap(),
        0
    );
    let error = RunError {
        node_id: Some("b".into()),
        error: NodeError::new("boom", "It failed."),
    };
    store
        .set_run_status(id, RunStatus::Failed, Some(error.clone()), at(4))
        .await
        .unwrap();
    let after = store
        .set_run_status(id, RunStatus::Running, None, at(5))
        .await;
    assert!(matches!(after, Err(StoreError::Conflict(_))));
    let state = store.load_run(id).await.unwrap().unwrap();
    assert_eq!(state.run.status, RunStatus::Failed);
    assert_eq!(
        (state.run.error, state.run.ended_at),
        (Some(error), Some(at(4)))
    );
    assert_eq!(state.run.started_at, Some(at(2)));

    let newer = run(&store, wf, 2).await;
    store
        .set_run_status(newer, RunStatus::Success, None, at(6))
        .await
        .unwrap();
    assert_eq!(store.delete_runs_ended_before(at(4), 10).await.unwrap(), 0);
    assert_eq!(store.delete_runs_ended_before(at(100), 1).await.unwrap(), 1);
    assert_eq!(store.load_run(id).await.unwrap(), None);
    store.delete_run(newer).await.unwrap();
    assert!(matches!(
        store.delete_run(newer).await,
        Err(StoreError::NotFound { .. })
    ));
}

/// Filters and cursor paging of the run list.
pub async fn run_lists(store: impl Store) {
    let wf = workflow(&store, "W").await;
    let other = workflow(&store, "Other").await;
    let a = run(&store, wf, 1).await;
    // Two runs created at the same moment are ordered by ID.
    let b = run(&store, wf, 2).await;
    let c = run(&store, wf, 2).await;
    let mut child = new_run(other, 3);
    child.trigger_node = "called".into();
    child.mode = RunMode::Published;
    child.parent = Some(ParentRun {
        run_id: a,
        node_id: "call".into(),
        depth: 1,
    });
    let d = child.id;
    store.create_run(child).await.unwrap();
    store
        .set_run_status(a, RunStatus::Success, None, at(4))
        .await
        .unwrap();

    let list = async |filter: RunFilter| {
        let page = store.list_runs(&filter).await.unwrap();
        page.runs.iter().map(|r| r.id).collect::<Vec<_>>()
    };
    let all = RunFilter {
        limit: 10,
        ..RunFilter::default()
    };
    assert_eq!(list(all.clone()).await, [d, c.max(b), c.min(b), a]);

    let mut seen = Vec::new();
    let mut filter = RunFilter {
        limit: 2,
        ..RunFilter::default()
    };
    loop {
        let page = store.list_runs(&filter).await.unwrap();
        seen.extend(page.runs.iter().map(|r| r.id));
        match page.next {
            Some(next) => filter.after = Some(next),
            None => break,
        }
    }
    assert_eq!(seen, list(all.clone()).await);

    let with = |change: fn(&mut RunFilter)| {
        let mut filter = all.clone();
        change(&mut filter);
        filter
    };
    assert_eq!(
        list(with(|f| f.statuses = vec![RunStatus::Success])).await,
        [a]
    );
    assert_eq!(list(with(|f| f.mode = Some(RunMode::Published))).await, [d]);
    assert_eq!(
        list(with(|f| f.trigger_node = Some("called".into()))).await,
        [d]
    );
    let filter = RunFilter {
        workflow_id: Some(other),
        ..all.clone()
    };
    assert_eq!(list(filter).await, [d]);
    let filter = RunFilter {
        parent_run_id: Some(a),
        ..all.clone()
    };
    assert_eq!(list(filter).await, [d]);
    let filter = RunFilter {
        created_from: Some(at(2)),
        created_before: Some(at(3)),
        ..all
    };
    assert_eq!(list(filter).await, [c.max(b), c.min(b)]);
}

/// The latest run on each row of the workflow list.
pub async fn last_runs(store: impl Store) {
    let wf = workflow(&store, "Alpha").await;
    let other = workflow(&store, "Beta").await;
    let idle = workflow(&store, "Gamma").await;
    let all = WorkflowFilter {
        sort: WorkflowSort::Name,
        limit: 10,
        ..WorkflowFilter::default()
    };
    let list = async |filter: &WorkflowFilter| {
        let page = store.list_workflows(filter).await.unwrap();
        page.workflows
            .into_iter()
            .map(|w| (w.id, w.last_run))
            .collect::<Vec<_>>()
    };
    let last = |id, status, started_at| {
        Some(WorkflowLastRun {
            id,
            status,
            started_at,
        })
    };
    assert_eq!(list(&all).await, [(wf, None), (other, None), (idle, None)]);

    // Inserted out of order: creation time decides, then the ID.
    let a = run(&store, wf, 3).await;
    let b = run(&store, wf, 3).await;
    let old = run(&store, wf, 1).await;
    let (second, first) = (a.min(b), a.max(b));
    let others = run(&store, other, 9).await;
    for (id, status) in [
        (old, RunStatus::Success),
        (second, RunStatus::Failed),
        (others, RunStatus::Waiting),
    ] {
        store
            .set_run_status(id, RunStatus::Running, None, at(10))
            .await
            .unwrap();
        store
            .set_run_status(id, status, None, at(11))
            .await
            .unwrap();
    }
    let others = last(others, RunStatus::Waiting, Some(at(10)));
    assert_eq!(
        list(&all).await,
        [
            (wf, last(first, RunStatus::Queued, None)),
            (other, others.clone()),
            (idle, None),
        ]
    );

    // The run is read for the rows of the page, whatever selects them.
    let page = WorkflowFilter {
        offset: 1,
        limit: 1,
        ..all.clone()
    };
    assert_eq!(list(&page).await, [(other, others.clone())]);
    let search = WorkflowFilter {
        search: Some("BET".into()),
        ..all.clone()
    };
    assert_eq!(list(&search).await, [(other, others.clone())]);
    store.set_archived(other, true, at(12)).await.unwrap();
    let archived = WorkflowFilter {
        archived: true,
        ..all.clone()
    };
    assert_eq!(list(&archived).await, [(other, others)]);

    // Deleting the latest run shows the one before it, then none.
    store
        .set_run_status(first, RunStatus::Cancelled, None, at(13))
        .await
        .unwrap();
    for (deleted, next) in [
        (first, last(second, RunStatus::Failed, Some(at(10)))),
        (second, last(old, RunStatus::Success, Some(at(10)))),
        (old, None),
    ] {
        store.delete_run(deleted).await.unwrap();
        assert_eq!(list(&all).await, [(wf, next), (idle, None)]);
    }
}

/// Claim once, due timers, child lookup, cancellation, and crash recovery.
pub async fn suspensions(store: impl Store) {
    let wf = workflow(&store, "W").await;
    let run_id = run(&store, wf, 1).await;
    let child = RunId::new();
    let approval = suspension(run_id, "approve", 1, Some(20));
    let mut waiting = suspension(run_id, "call", 2, Some(10));
    waiting.child_run_ids = vec![child];
    suspend(&store, &approval).await;
    suspend(&store, &waiting).await;

    // Creating is atomic with saving the step.
    let duplicate = suspension(run_id, "other", 1, None);
    let refused = store
        .create_suspension(duplicate, step("other", 3, StepStatus::Waiting))
        .await;
    assert!(matches!(refused, Err(StoreError::AlreadyExists(_))));
    let state = store.load_run(run_id).await.unwrap().unwrap();
    assert_eq!(state.steps.len(), 2);

    let by_token = ClaimKey::Token(TokenHash(vec![1; 32]));
    assert_eq!(
        store.find_suspension(&by_token).await.unwrap(),
        Some(approval.clone())
    );
    assert_eq!(store.find_by_child(child).await.unwrap(), [waiting.clone()]);
    assert_eq!(store.next_wake_at().await.unwrap(), Some(at(10)));
    assert!(store.list_due(at(9), 10).await.unwrap().is_empty());
    let due = store.list_due(at(20), 10).await.unwrap();
    assert_eq!(due, [waiting.clone(), approval.clone()]);
    assert_eq!(store.list_due(at(20), 1).await.unwrap().len(), 1);
    assert!(store.claimed_pending().await.unwrap().is_empty());

    let data = ResumeData::Submitted(json!({ "ok": true }));
    let outcome = store.claim(&by_token, data.clone(), at(11)).await.unwrap();
    let ClaimOutcome::Claimed(claimed) = outcome else {
        panic!("expected a claim, got {outcome:?}");
    };
    assert_eq!(
        (claimed.claimed_at, claimed.resume_data.as_ref()),
        (Some(at(11)), Some(&data))
    );
    assert_eq!(
        store
            .claim(&ClaimKey::Id(approval.id), ResumeData::Timer, at(12))
            .await
            .unwrap(),
        ClaimOutcome::AlreadyClaimed
    );
    assert_eq!(
        store
            .claim(
                &ClaimKey::Id(SuspensionId::new()),
                ResumeData::Timer,
                at(12)
            )
            .await
            .unwrap(),
        ClaimOutcome::NotFound
    );
    // Claimed but the step still waits, as after a crash.
    assert_eq!(store.claimed_pending().await.unwrap(), [*claimed]);
    store
        .save_step(run_id, step("approve", 1, StepStatus::Success))
        .await
        .unwrap();
    assert!(store.claimed_pending().await.unwrap().is_empty());

    assert_eq!(store.cancel_suspensions(run_id, at(13)).await.unwrap(), 1);
    let cancelled = store
        .claim(&ClaimKey::Id(waiting.id), ResumeData::TimedOut, at(14))
        .await
        .unwrap();
    assert_eq!(cancelled, ClaimOutcome::Cancelled);
    assert_eq!(store.next_wake_at().await.unwrap(), None);
    assert!(store.find_by_child(child).await.unwrap().is_empty());
    assert_eq!(store.list_suspensions(run_id).await.unwrap().len(), 2);

    // Ending a run cancels its waits, and an ended run takes no new ones.
    let ended = run(&store, wf, 2).await;
    let wait = suspension(ended, "wait", 3, Some(30));
    suspend(&store, &wait).await;
    store
        .set_run_status(ended, RunStatus::Cancelled, None, at(15))
        .await
        .unwrap();
    assert_eq!(
        store
            .claim(&ClaimKey::Id(wait.id), ResumeData::Timer, at(16))
            .await
            .unwrap(),
        ClaimOutcome::Cancelled
    );
    let late = store
        .create_suspension(
            suspension(ended, "late", 4, None),
            step("late", 2, StepStatus::Waiting),
        )
        .await;
    assert!(matches!(late, Err(StoreError::Conflict(_))));
    store.delete_run(ended).await.unwrap();
    assert_eq!(
        store.find_suspension(&ClaimKey::Id(wait.id)).await.unwrap(),
        None
    );
}

/// Encrypted credential records.
pub async fn credentials(store: impl Store) {
    let stored = |name: &str, byte: u8| StoredCredential {
        meta: CredentialMeta {
            id: CredentialId::new(),
            name: name.into(),
            credential_type: "bearer".into(),
            created_at: at(1),
            updated_at: at(1),
        },
        blob: EncryptedBlob {
            nonce: vec![byte; 24],
            ciphertext: vec![byte; 40],
        },
    };
    let mut one = stored("one", 1);
    let two = stored("two", 2);
    store.create_credential(one.clone()).await.unwrap();
    store.create_credential(two.clone()).await.unwrap();
    let again = store.create_credential(one.clone()).await;
    assert!(matches!(again, Err(StoreError::AlreadyExists(_))));
    assert_eq!(
        store.list_credentials().await.unwrap(),
        [one.meta.clone(), two.meta.clone()]
    );
    one.meta.name = "renamed".into();
    one.meta.updated_at = at(2);
    store.update_credential(one.clone()).await.unwrap();
    assert_eq!(
        store.get_credential(one.meta.id).await.unwrap(),
        Some(one.clone())
    );

    let partial = store
        .replace_blobs(vec![
            (one.meta.id, two.blob.clone()),
            (CredentialId::new(), two.blob.clone()),
        ])
        .await;
    assert!(matches!(partial, Err(StoreError::NotFound { .. })));
    let unchanged = store.get_credential(one.meta.id).await.unwrap().unwrap();
    assert_eq!(unchanged.blob, one.blob);
    store
        .replace_blobs(vec![(one.meta.id, two.blob.clone())])
        .await
        .unwrap();
    let rotated = store.get_credential(one.meta.id).await.unwrap().unwrap();
    assert_eq!(rotated.blob, two.blob);

    store.delete_credential(one.meta.id).await.unwrap();
    assert_eq!(store.get_credential(one.meta.id).await.unwrap(), None);
    assert!(store.delete_credential(one.meta.id).await.is_err());
    assert!(store.update_credential(one).await.is_err());
}

/// Variables and settings.
pub async fn variables_and_settings(store: impl Store) {
    store.set_variable("a", json!(1)).await.unwrap();
    store.set_variable("a", json!("two")).await.unwrap();
    assert_eq!(store.get_variable("a").await.unwrap(), Some(json!("two")));
    let set = BTreeMap::from([("b".to_owned(), json!({ "c": [true] }))]);
    store.replace_variables(set.clone()).await.unwrap();
    assert_eq!(store.list_variables().await.unwrap(), set);
    store.delete_variable("b").await.unwrap();
    assert!(store.delete_variable("b").await.is_err());

    const DAYS: SettingKey<u32> = SettingKey::new("days");
    assert_eq!(store.get_typed(&DAYS).await.unwrap(), None);
    store.set_typed(&DAYS, &30).await.unwrap();
    assert_eq!(store.get_typed(&DAYS).await.unwrap(), Some(30));
    store
        .set_settings(BTreeMap::from([
            ("days".to_owned(), Value::Null),
            ("zone".to_owned(), json!("UTC")),
        ]))
        .await
        .unwrap();
    assert_eq!(store.get_setting("days").await.unwrap(), None);
    assert_eq!(store.get_setting("zone").await.unwrap(), Some(json!("UTC")));
}

/// Conversation memory.
pub async fn chat(store: impl Store) {
    let (wf, other) = (WorkflowId::new(), WorkflowId::new());
    let wf_row = |id| store.create_workflow(id, Workflow::new("c"), at(0));
    wf_row(wf).await.unwrap();
    wf_row(other).await.unwrap();
    let message = |content: &str| ChatMessage {
        role: ChatRole::User,
        content: content.into(),
        created_at: at(1),
    };
    store
        .append_messages(wf, "s", vec![message("1"), message("2")])
        .await
        .unwrap();
    store
        .append_messages(wf, "s", vec![message("3")])
        .await
        .unwrap();
    assert_eq!(
        store.last_messages(wf, "s", 2).await.unwrap(),
        [message("2"), message("3")]
    );
    assert_eq!(store.last_messages(wf, "s", 10).await.unwrap().len(), 3);
    assert!(store.last_messages(wf, "t", 10).await.unwrap().is_empty());
    assert!(
        store
            .last_messages(other, "s", 10)
            .await
            .unwrap()
            .is_empty()
    );
}

/// Fire times saved together with their runs.
pub async fn schedules(store: impl Store) {
    let wf = workflow(&store, "W").await;
    assert_eq!(store.last_fired(wf, "s").await.unwrap(), None);
    let first = new_run(wf, 10);
    assert!(
        store
            .fire(wf, "s", at(10), Some(first.clone()))
            .await
            .unwrap()
    );
    let repeat = new_run(wf, 10);
    assert!(
        !store
            .fire(wf, "s", at(10), Some(repeat.clone()))
            .await
            .unwrap()
    );
    assert!(!store.fire(wf, "s", at(9), None).await.unwrap());
    assert_eq!(store.load_run(repeat.id).await.unwrap(), None);
    assert!(store.load_run(first.id).await.unwrap().is_some());

    // A run that cannot be created leaves the time unchanged.
    let failed = store.fire(wf, "s", at(20), Some(first)).await;
    assert!(matches!(failed, Err(StoreError::AlreadyExists(_))));
    assert_eq!(store.last_fired(wf, "s").await.unwrap(), Some(at(10)));
    assert!(store.fire(wf, "s", at(30), None).await.unwrap());
    assert_eq!(store.last_fired(wf, "s").await.unwrap(), Some(at(30)));
}

/// Owner, sessions, and API tokens.
pub async fn auth(store: impl Store) {
    assert_eq!(store.owner().await.unwrap(), None);
    assert!(store.set_password_hash("x".into()).await.is_err());
    assert!(matches!(
        store.set_profile("A".into(), "a@b.co".into()).await,
        Err(StoreError::NotFound { .. })
    ));
    let owner = Owner {
        full_name: "Ada Lovelace".into(),
        email: "ada@example.com".into(),
        password_hash: "hash".into(),
        created_at: at(1),
    };
    store.create_owner(owner.clone()).await.unwrap();
    assert_eq!(store.owner().await.unwrap(), Some(owner.clone()));
    let again = store.create_owner(owner.clone()).await;
    assert!(matches!(again, Err(StoreError::AlreadyExists(_))));
    store
        .set_profile("Grace Hopper".into(), "grace@example.com".into())
        .await
        .unwrap();
    assert_eq!(
        store.owner().await.unwrap(),
        Some(Owner {
            full_name: "Grace Hopper".into(),
            email: "grace@example.com".into(),
            ..owner
        })
    );
    store.set_password_hash("new".into()).await.unwrap();
    let stored = store.owner().await.unwrap().unwrap();
    assert_eq!(stored.password_hash, "new");

    let session = |byte: u8, expires: i64| Session {
        id: SessionId::new(),
        token_hash: TokenHash(vec![byte; 32]),
        created_at: at(1),
        expires_at: at(expires),
        last_seen_at: at(1),
        user_agent: Some("test".into()),
        ip: None,
    };
    let (a, b, c) = (session(1, 100), session(2, 10), session(3, 100));
    for s in [&a, &b, &c] {
        store.create_session(s.clone()).await.unwrap();
    }
    assert!(store.create_session(session(1, 5)).await.is_err());
    assert_eq!(
        store.find_session(&a.token_hash).await.unwrap(),
        Some(a.clone())
    );
    assert_eq!(store.delete_expired_sessions(at(10)).await.unwrap(), 1);
    store.touch_session(a.id, at(50)).await.unwrap();
    let found = store.find_session(&a.token_hash).await.unwrap().unwrap();
    assert_eq!(found.last_seen_at, at(50));
    assert_eq!(store.delete_sessions_except(Some(a.id)).await.unwrap(), 1);
    assert_eq!(store.list_sessions().await.unwrap().len(), 1);
    store.delete_session(a.id).await.unwrap();
    assert!(store.delete_session(a.id).await.is_err());
    assert_eq!(store.find_session(&a.token_hash).await.unwrap(), None);

    let token = ApiToken {
        id: TokenId::new(),
        name: "ci".into(),
        token_hash: TokenHash(vec![9; 32]),
        created_at: at(1),
        last_used_at: None,
    };
    store.create_token(token.clone()).await.unwrap();
    assert!(store.create_token(token.clone()).await.is_err());
    store.touch_token(token.id, at(2)).await.unwrap();
    let found = store.find_token(&token.token_hash).await.unwrap().unwrap();
    assert_eq!(found.last_used_at, Some(at(2)));
    assert_eq!(store.list_tokens().await.unwrap(), [found]);
    store.delete_token(token.id).await.unwrap();
    assert_eq!(store.find_token(&token.token_hash).await.unwrap(), None);
}

/// Exactly one winner when many callers race.
pub async fn concurrency(store: impl Store) {
    let store = Arc::new(store);
    let wf = workflow(&*store, "W").await;

    let saves = race(&store, |store, i| async move {
        store
            .save_draft(wf, 1, Workflow::new(format!("{i}")), at(1))
            .await
    })
    .await;
    assert_eq!(saves.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        saves
            .iter()
            .all(|r| matches!(r, Ok(_) | Err(StoreError::RevisionConflict { current: 2 })))
    );

    let run_id = run(&*store, wf, 1).await;
    let wait = suspension(run_id, "wait", 1, None);
    suspend(&*store, &wait).await;
    let key = ClaimKey::Id(wait.id);
    let claims = race(&store, |store, _| {
        let key = key.clone();
        async move { store.claim(&key, ResumeData::Timer, at(3)).await.unwrap() }
    })
    .await;
    let won = claims
        .iter()
        .filter(|c| matches!(c, ClaimOutcome::Claimed(_)))
        .count();
    assert_eq!(won, 1);

    let fires = race(&store, |store, _| async move {
        let run = new_run(wf, 40);
        store.fire(wf, "s", at(40), Some(run)).await.unwrap()
    })
    .await;
    assert_eq!(fires.iter().filter(|&&fired| fired).count(), 1);

    let owners = race(&store, |store, _| async move {
        store
            .create_owner(Owner {
                full_name: "A".into(),
                email: "a@example.com".into(),
                password_hash: "h".into(),
                created_at: at(1),
            })
            .await
    })
    .await;
    assert_eq!(owners.iter().filter(|r| r.is_ok()).count(), 1);
}
