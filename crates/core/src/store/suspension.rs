use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::{StepRecord, StoreError, TokenHash};
use crate::{ResumeData, RunId, SuspendKind, SuspensionId};

/// A suspended step.
#[derive(Debug, Clone, PartialEq)]
pub struct Suspension {
    /// ID.
    pub id: SuspensionId,
    /// The run.
    pub run_id: RunId,
    /// The step.
    pub node_id: String,
    /// What is awaited.
    pub kind: SuspendKind,
    /// Hash of the resume token, unique when set.
    pub token_hash: Option<TokenHash>,
    /// Timer or timeout.
    pub wake_at: Option<DateTime<Utc>>,
    /// Content of the public page.
    pub page: serde_json::Value,
    /// Child runs awaited by [`SuspendKind::ChildRun`].
    pub child_run_ids: Vec<RunId>,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// When it was claimed.
    pub claimed_at: Option<DateTime<Utc>>,
    /// What it was claimed with, kept so a crash after the claim loses nothing.
    pub resume_data: Option<ResumeData>,
    /// When it was cancelled.
    pub cancelled_at: Option<DateTime<Utc>>,
}

/// How to find one suspension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimKey {
    /// By ID.
    Id(SuspensionId),
    /// By the hash of its resume token.
    Token(TokenHash),
}

/// The result of a claim.
#[derive(Debug, Clone, PartialEq)]
pub enum ClaimOutcome {
    /// This caller won; the record includes the claim.
    Claimed(Box<Suspension>),
    /// Someone claimed it earlier.
    AlreadyClaimed,
    /// The wait was cancelled.
    Cancelled,
    /// There is no such suspension.
    NotFound,
}

/// Suspended steps.
#[async_trait]
pub trait SuspensionStore: Send + Sync {
    /// Creates a suspension and, in the same transaction, saves the waiting step.
    /// Errors: [`StoreError::NotFound`] without the run, [`StoreError::Conflict`] if the
    /// run ended, [`StoreError::AlreadyExists`] for a used ID or token hash.
    async fn create_suspension(
        &self,
        suspension: Suspension,
        step: StepRecord,
    ) -> Result<(), StoreError>;

    /// Reads without claiming, for showing a resume page.
    async fn find_suspension(&self, key: &ClaimKey) -> Result<Option<Suspension>, StoreError>;

    /// Claims a suspension. Of any number of concurrent calls, exactly one gets
    /// [`ClaimOutcome::Claimed`].
    async fn claim(
        &self,
        key: &ClaimKey,
        data: ResumeData,
        at: DateTime<Utc>,
    ) -> Result<ClaimOutcome, StoreError>;

    /// All suspensions of a run, oldest first.
    async fn list_suspensions(&self, run: RunId) -> Result<Vec<Suspension>, StoreError>;

    /// Unclaimed, uncancelled suspensions that await this child run, oldest first.
    async fn find_by_child(&self, child: RunId) -> Result<Vec<Suspension>, StoreError>;

    /// Up to `limit` unclaimed, uncancelled suspensions with `wake_at <= now`, earliest
    /// first.
    async fn list_due(&self, now: DateTime<Utc>, limit: u32)
    -> Result<Vec<Suspension>, StoreError>;

    /// The earliest `wake_at` of unclaimed, uncancelled suspensions.
    async fn next_wake_at(&self) -> Result<Option<DateTime<Utc>>, StoreError>;

    /// Claimed suspensions of active runs whose step is still `waiting`: a crash hit
    /// between claim and resume. Oldest first. Call at startup.
    async fn claimed_pending(&self) -> Result<Vec<Suspension>, StoreError>;

    /// Cancels the run's unclaimed suspensions and returns how many.
    async fn cancel_suspensions(&self, run: RunId, at: DateTime<Utc>) -> Result<u64, StoreError>;
}
