#[async_trait]
impl WorkflowStore for CrashStore {
    async fn create_workflow(&self, id: WorkflowId, draft: Workflow, now: DateTime<Utc>) -> Result<WorkflowRecord, StoreError> {
        self.gate()?;
        let result = self.inner.create_workflow(id, draft, now).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn get_workflow(&self, id: WorkflowId) -> Result<Option<WorkflowRecord>, StoreError> {
        self.gate()?;
        self.inner.get_workflow(id).await
    }
    async fn list_workflows(&self, filter: &WorkflowFilter) -> Result<WorkflowPage, StoreError> {
        self.gate()?;
        self.inner.list_workflows(filter).await
    }
    async fn save_draft(&self, id: WorkflowId, expected_revision: u64, draft: Workflow, now: DateTime<Utc>) -> Result<WorkflowRecord, StoreError> {
        self.gate()?;
        let result = self.inner.save_draft(id, expected_revision, draft, now).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn set_archived(&self, id: WorkflowId, archived: bool, now: DateTime<Utc>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.set_archived(id, archived, now).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn publish(&self, publish: Publish) -> Result<WorkflowVersion, StoreError> {
        self.gate()?;
        let result = self.inner.publish(publish).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn unpublish(&self, id: WorkflowId, now: DateTime<Utc>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.unpublish(id, now).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn list_versions(&self, id: WorkflowId) -> Result<Vec<WorkflowVersion>, StoreError> {
        self.gate()?;
        self.inner.list_versions(id).await
    }
    async fn get_version(&self, id: VersionId) -> Result<Option<WorkflowVersion>, StoreError> {
        self.gate()?;
        self.inner.get_version(id).await
    }
    async fn restore_version(&self, id: WorkflowId, version_id: VersionId, expected_revision: u64, now: DateTime<Utc>) -> Result<WorkflowRecord, StoreError> {
        self.gate()?;
        let result = self.inner.restore_version(id, version_id, expected_revision, now).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn find_active_triggers(&self, filter: &TriggerFilter) -> Result<Vec<ActiveTrigger>, StoreError> {
        self.gate()?;
        self.inner.find_active_triggers(filter).await
    }
}

#[async_trait]
impl RunStore for CrashStore {
    async fn create_run(&self, run: NewRun) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.create_run(run).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn set_run_status(&self, id: RunId, status: RunStatus, error: Option<RunError>, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.set_run_status(id, status, error, at).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn save_step(&self, run: RunId, step: StepRecord) -> Result<(), StoreError> {
        self.gate()?;
        self.before_save_step(&step).await;
        let result = self.inner.save_step(run, step).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn load_run(&self, id: RunId) -> Result<Option<RunState>, StoreError> {
        self.gate()?;
        self.inner.load_run(id).await
    }
    async fn list_runs(&self, filter: &RunFilter) -> Result<RunPage, StoreError> {
        self.gate()?;
        self.inner.list_runs(filter).await
    }
    async fn delete_run(&self, id: RunId) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.delete_run(id).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn delete_runs_ended_before(&self, cutoff: DateTime<Utc>, limit: u32) -> Result<u64, StoreError> {
        self.gate()?;
        let result = self.inner.delete_runs_ended_before(cutoff, limit).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn find_interrupted(&self) -> Result<Vec<RunRecord>, StoreError> {
        self.gate()?;
        self.inner.find_interrupted().await
    }
}

#[async_trait]
impl SuspensionStore for CrashStore {
    async fn create_suspension(&self, suspension: Suspension, step: StepRecord) -> Result<(), StoreError> {
        self.gate()?;
        self.before_create_suspension(&suspension).await;
        let result = self.inner.create_suspension(suspension, step).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn find_suspension(&self, key: &ClaimKey) -> Result<Option<Suspension>, StoreError> {
        self.gate()?;
        self.inner.find_suspension(key).await
    }
    async fn claim(&self, key: &ClaimKey, data: ResumeData, at: DateTime<Utc>) -> Result<ClaimOutcome, StoreError> {
        self.gate()?;
        let result = self.inner.claim(key, data, at).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn list_suspensions(&self, run: RunId) -> Result<Vec<Suspension>, StoreError> {
        self.gate()?;
        self.inner.list_suspensions(run).await
    }
    async fn find_by_child(&self, child: RunId) -> Result<Vec<Suspension>, StoreError> {
        self.gate()?;
        self.inner.find_by_child(child).await
    }
    async fn list_due(&self, now: DateTime<Utc>, limit: u32) -> Result<Vec<Suspension>, StoreError> {
        self.gate()?;
        self.inner.list_due(now, limit).await
    }
    async fn next_wake_at(&self) -> Result<Option<DateTime<Utc>>, StoreError> {
        self.gate()?;
        self.inner.next_wake_at().await
    }
    async fn claimed_pending(&self) -> Result<Vec<Suspension>, StoreError> {
        self.gate()?;
        self.inner.claimed_pending().await
    }
    async fn cancel_suspensions(&self, run: RunId, at: DateTime<Utc>) -> Result<u64, StoreError> {
        self.gate()?;
        let result = self.inner.cancel_suspensions(run, at).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
}

#[async_trait]
impl AuthStore for CrashStore {
    async fn create_owner(&self, owner: Owner) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.create_owner(owner).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn owner(&self) -> Result<Option<Owner>, StoreError> {
        self.gate()?;
        self.inner.owner().await
    }
    async fn set_profile(&self, full_name: String, email: String) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.set_profile(full_name, email).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn set_password_hash(&self, hash: String) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.set_password_hash(hash).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn create_session(&self, session: Session) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.create_session(session).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn find_session(&self, hash: &TokenHash) -> Result<Option<Session>, StoreError> {
        self.gate()?;
        self.inner.find_session(hash).await
    }
    async fn list_sessions(&self) -> Result<Vec<Session>, StoreError> {
        self.gate()?;
        self.inner.list_sessions().await
    }
    async fn touch_session(&self, id: SessionId, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.touch_session(id, at).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn delete_session(&self, id: SessionId) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.delete_session(id).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn delete_sessions_except(&self, keep: Option<SessionId>) -> Result<u64, StoreError> {
        self.gate()?;
        let result = self.inner.delete_sessions_except(keep).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn delete_expired_sessions(&self, now: DateTime<Utc>) -> Result<u64, StoreError> {
        self.gate()?;
        let result = self.inner.delete_expired_sessions(now).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn create_token(&self, token: ApiToken) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.create_token(token).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn find_token(&self, hash: &TokenHash) -> Result<Option<ApiToken>, StoreError> {
        self.gate()?;
        self.inner.find_token(hash).await
    }
    async fn list_tokens(&self) -> Result<Vec<ApiToken>, StoreError> {
        self.gate()?;
        self.inner.list_tokens().await
    }
    async fn touch_token(&self, id: TokenId, at: DateTime<Utc>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.touch_token(id, at).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn delete_token(&self, id: TokenId) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.delete_token(id).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
}

#[async_trait]
impl CredentialStore for CrashStore {
    async fn create_credential(&self, credential: StoredCredential) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.create_credential(credential).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn get_credential(&self, id: CredentialId) -> Result<Option<StoredCredential>, StoreError> {
        self.gate()?;
        self.inner.get_credential(id).await
    }
    async fn list_credentials(&self) -> Result<Vec<CredentialMeta>, StoreError> {
        self.gate()?;
        self.inner.list_credentials().await
    }
    async fn update_credential(&self, credential: StoredCredential) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.update_credential(credential).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn replace_blobs(&self, blobs: Vec<(CredentialId, EncryptedBlob)>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.replace_blobs(blobs).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn delete_credential(&self, id: CredentialId) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.delete_credential(id).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
}

#[async_trait]
impl VariableStore for CrashStore {
    async fn list_variables(&self) -> Result<BTreeMap<String, Value>, StoreError> {
        self.gate()?;
        self.inner.list_variables().await
    }
    async fn get_variable(&self, key: &str) -> Result<Option<Value>, StoreError> {
        self.gate()?;
        self.inner.get_variable(key).await
    }
    async fn set_variable(&self, key: &str, value: Value) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.set_variable(key, value).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn delete_variable(&self, key: &str) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.delete_variable(key).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn replace_variables(&self, variables: BTreeMap<String, Value>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.replace_variables(variables).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
}

#[async_trait]
impl ChatStore for CrashStore {
    async fn append_messages(&self, workflow: WorkflowId, session: &str, messages: Vec<ChatMessage>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.append_messages(workflow, session, messages).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
    async fn last_messages(&self, workflow: WorkflowId, session: &str, limit: u32) -> Result<Vec<ChatMessage>, StoreError> {
        self.gate()?;
        self.inner.last_messages(workflow, session, limit).await
    }
}

#[async_trait]
impl ScheduleStore for CrashStore {
    async fn last_fired(&self, workflow: WorkflowId, node_id: &str) -> Result<Option<DateTime<Utc>>, StoreError> {
        self.gate()?;
        self.inner.last_fired(workflow, node_id).await
    }
    async fn fire(&self, workflow: WorkflowId, node_id: &str, fired_at: DateTime<Utc>, run: Option<NewRun>) -> Result<bool, StoreError> {
        self.gate()?;
        let result = self.inner.fire(workflow, node_id, fired_at, run).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
}

#[async_trait]
impl SettingsStore for CrashStore {
    async fn get_setting(&self, key: &str) -> Result<Option<Value>, StoreError> {
        self.gate()?;
        self.inner.get_setting(key).await
    }
    async fn set_settings(&self, values: BTreeMap<String, Value>) -> Result<(), StoreError> {
        self.gate()?;
        let result = self.inner.set_settings(values).await;
        if result.is_ok() { self.writes.fetch_add(1, Ordering::SeqCst); }
        result
    }
}