//! `RunStore` implementation for SQLite.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use ironpipe_core::store::{
    NewRun, RunFilter, RunPage, RunRecord, RunState, RunStore, RunSummary, StepRecord, StoreError,
};
use ironpipe_core::{ParentRun, RunError, RunId, RunStatus, VersionId};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Sqlite, Transaction};

use crate::SqliteStore;
use crate::util::{
    from_json, from_ms, from_ms_opt, int, int_opt, is_foreign_key, is_unique, map_sqlx, parse_enum,
    parse_id, text, text_opt, to_json, to_ms, truncate,
};

pub(crate) fn decode_run_record(row: &SqliteRow) -> Result<RunRecord, StoreError> {
    let version_id = text_opt(row, "version_id")?
        .map(|s| parse_id::<VersionId>(&s))
        .transpose()?;
    let parent_run_id = text_opt(row, "parent_run_id")?
        .map(|s| parse_id::<RunId>(&s))
        .transpose()?;
    let parent = match parent_run_id {
        Some(run_id) => {
            let node_id = text_opt(row, "parent_node_id")?.ok_or_else(|| {
                StoreError::Backend("the database contains an incomplete parent run".into())
            })?;
            let depth = int_opt(row, "parent_depth")?
                .and_then(|d| u32::try_from(d).ok())
                .ok_or_else(|| {
                    StoreError::Backend("the database contains an invalid parent depth".into())
                })?;
            Some(ParentRun {
                run_id,
                node_id,
                depth,
            })
        }
        None => None,
    };
    let error = text_opt(row, "error")?
        .map(|s| from_json::<RunError>(&s))
        .transpose()?;

    Ok(RunRecord {
        run: NewRun {
            id: parse_id(&text(row, "id")?)?,
            workflow_id: parse_id(&text(row, "workflow_id")?)?,
            version_id,
            definition: from_json(&text(row, "definition")?)?,
            trigger_node: text(row, "trigger_node")?,
            mode: parse_enum(&text(row, "mode")?, "run mode")?,
            input: from_json(&text(row, "input")?)?,
            target_node: text_opt(row, "target_node")?,
            reuse: from_json(&text(row, "reuse")?)?,
            parent,
            dedupe_key: text_opt(row, "dedupe_key")?,
            created_at: from_ms(int(row, "created_at")?)?,
        },
        status: parse_enum(&text(row, "status")?, "run status")?,
        error,
        started_at: from_ms_opt(int_opt(row, "started_at")?)?,
        ended_at: from_ms_opt(int_opt(row, "ended_at")?)?,
    })
}

fn decode_run_summary(row: &SqliteRow) -> Result<RunSummary, StoreError> {
    let version_id = text_opt(row, "version_id")?
        .map(|s| parse_id::<VersionId>(&s))
        .transpose()?;
    let parent_run_id = text_opt(row, "parent_run_id")?
        .map(|s| parse_id::<RunId>(&s))
        .transpose()?;
    let error = text_opt(row, "error")?
        .map(|s| from_json::<RunError>(&s))
        .transpose()?;

    Ok(RunSummary {
        id: parse_id(&text(row, "id")?)?,
        workflow_id: parse_id(&text(row, "workflow_id")?)?,
        workflow_name: text(row, "workflow_name")?,
        version_id,
        trigger_node: text(row, "trigger_node")?,
        mode: parse_enum(&text(row, "mode")?, "run mode")?,
        status: parse_enum(&text(row, "status")?, "run status")?,
        parent_run_id,
        error,
        created_at: from_ms(int(row, "created_at")?)?,
        started_at: from_ms_opt(int_opt(row, "started_at")?)?,
        ended_at: from_ms_opt(int_opt(row, "ended_at")?)?,
    })
}

fn decode_step(row: &SqliteRow) -> Result<StepRecord, StoreError> {
    let output = text_opt(row, "output")?
        .map(|s| from_json(&s))
        .transpose()?;
    let error = text_opt(row, "error")?.map(|s| from_json(&s)).transpose()?;

    Ok(StepRecord {
        node_id: text(row, "node_id")?,
        seq: u64::try_from(int(row, "seq")?)
            .map_err(|_| StoreError::Backend("the database contains an invalid step seq".into()))?,
        status: parse_enum(&text(row, "status")?, "step status")?,
        attempts: u32::try_from(int(row, "attempts")?)
            .map_err(|_| StoreError::Backend("the database contains an invalid attempts".into()))?,
        input: from_json(&text(row, "input")?)?,
        output,
        error,
        logs: from_json(&text(row, "logs")?)?,
        started_at: from_ms_opt(int_opt(row, "started_at")?)?,
        ended_at: from_ms_opt(int_opt(row, "ended_at")?)?,
    })
}

pub(crate) async fn insert_run_tx(
    tx: &mut Transaction<'_, Sqlite>,
    run: NewRun,
) -> Result<(), StoreError> {
    let definition_json = to_json(&run.definition)?;
    let input_json = to_json(&run.input)?;
    let reuse_json = to_json(&run.reuse)?;
    let created_ms = to_ms(truncate(run.created_at));
    let (parent_run_id, parent_node_id, parent_depth) = match &run.parent {
        Some(p) => (
            Some(p.run_id.to_string()),
            Some(p.node_id.as_str()),
            Some(i64::from(p.depth)),
        ),
        None => (None, None, None),
    };

    let res = sqlx::query(
        "INSERT INTO runs ( \
             id, workflow_id, version_id, definition, workflow_name, trigger_node, mode, status, \
             parent_run_id, parent_node_id, parent_depth, error, input, target_node, reuse, \
             dedupe_key, created_at, started_at, ended_at \
         ) VALUES (?, ?, ?, ?, ?, ?, ?, 'queued', ?, ?, ?, NULL, ?, ?, ?, ?, ?, NULL, NULL)",
    )
    .bind(run.id.to_string())
    .bind(run.workflow_id.to_string())
    .bind(run.version_id.map(|v| v.to_string()))
    .bind(&definition_json)
    .bind(&run.definition.name)
    .bind(&run.trigger_node)
    .bind(run.mode.as_str())
    .bind(parent_run_id)
    .bind(parent_node_id)
    .bind(parent_depth)
    .bind(&input_json)
    .bind(run.target_node.as_deref())
    .bind(&reuse_json)
    .bind(run.dedupe_key.as_deref())
    .bind(created_ms)
    .execute(&mut **tx)
    .await;

    match res {
        Ok(_) => Ok(()),
        Err(err) if is_foreign_key(&err) => {
            let workflow_exists: Option<i64> =
                sqlx::query_scalar("SELECT 1 FROM workflows WHERE id = ?")
                    .bind(run.workflow_id.to_string())
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(map_sqlx)?;
            if workflow_exists.is_some() {
                match run.version_id {
                    Some(version_id) => Err(StoreError::not_found("version", version_id)),
                    None => Err(StoreError::not_found("workflow", run.workflow_id)),
                }
            } else {
                Err(StoreError::not_found("workflow", run.workflow_id))
            }
        }
        Err(err) if is_unique(&err) => Err(StoreError::AlreadyExists("run")),
        Err(err) => Err(map_sqlx(err)),
    }
}

pub(crate) async fn save_step_tx(
    tx: &mut Transaction<'_, Sqlite>,
    run_id: RunId,
    step: StepRecord,
) -> Result<(), StoreError> {
    let input_json = to_json(&step.input)?;
    let output_json = step.output.as_ref().map(to_json).transpose()?;
    let error_json = step.error.as_ref().map(to_json).transpose()?;
    let logs_json = to_json(&step.logs)?;
    let seq = i64::try_from(step.seq)
        .map_err(|_| StoreError::Backend("step seq exceeded the maximum value".into()))?;
    let started_ms = step.started_at.map(|t| to_ms(truncate(t)));
    let ended_ms = step.ended_at.map(|t| to_ms(truncate(t)));

    let res = sqlx::query(
        "INSERT INTO run_steps (run_id, node_id, seq, status, attempts, input, output, error, logs, started_at, ended_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT (run_id, node_id) DO UPDATE SET \
             seq = excluded.seq, \
             status = excluded.status, \
             attempts = excluded.attempts, \
             input = excluded.input, \
             output = excluded.output, \
             error = excluded.error, \
             logs = excluded.logs, \
             started_at = excluded.started_at, \
             ended_at = excluded.ended_at",
    )
    .bind(run_id.to_string())
    .bind(&step.node_id)
    .bind(seq)
    .bind(step.status.as_str())
    .bind(i64::from(step.attempts))
    .bind(&input_json)
    .bind(output_json.as_deref())
    .bind(error_json.as_deref())
    .bind(&logs_json)
    .bind(started_ms)
    .bind(ended_ms)
    .execute(&mut **tx)
    .await;

    match res {
        Ok(_) => Ok(()),
        Err(err) if is_foreign_key(&err) => Err(StoreError::not_found("run", run_id)),
        Err(err) => Err(map_sqlx(err)),
    }
}

#[async_trait]
impl RunStore for SqliteStore {
    async fn create_run(&self, run: NewRun) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        insert_run_tx(&mut tx, run).await?;
        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn set_run_status(
        &self,
        id: RunId,
        status: RunStatus,
        error: Option<RunError>,
        at: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let current_status: Option<String> =
            sqlx::query_scalar("SELECT status FROM runs WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&mut *tx)
                .await
                .map_err(map_sqlx)?;

        let current_status = current_status.ok_or_else(|| StoreError::not_found("run", id))?;
        let current: RunStatus = parse_enum(&current_status, "run status")?;
        if current.is_terminal() {
            return Err(StoreError::Conflict("the run has already ended"));
        }

        let at_ms = to_ms(truncate(at));
        let error_json = error.as_ref().map(to_json).transpose()?;
        let started_set = (status == RunStatus::Running).then_some(at_ms);
        let ended_set = status.is_terminal().then_some(at_ms);

        sqlx::query(
            "UPDATE runs SET \
                 status = ?, \
                 error = ?, \
                 started_at = CASE WHEN ? IS NOT NULL THEN COALESCE(started_at, ?) ELSE started_at END, \
                 ended_at = CASE WHEN ? IS NOT NULL THEN ? ELSE ended_at END \
             WHERE id = ?",
        )
        .bind(status.as_str())
        .bind(error_json.as_deref())
        .bind(started_set)
        .bind(started_set)
        .bind(ended_set)
        .bind(ended_set)
        .bind(id.to_string())
        .execute(&mut *tx)
        .await
        .map_err(map_sqlx)?;

        if status.is_terminal() {
            sqlx::query(
                "UPDATE suspensions SET cancelled_at = ? \
                 WHERE run_id = ? AND claimed_at IS NULL AND cancelled_at IS NULL",
            )
            .bind(at_ms)
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx)?;
        }

        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn save_step(&self, run: RunId, step: StepRecord) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        save_step_tx(&mut tx, run, step).await?;
        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn load_run(&self, id: RunId) -> Result<Option<RunState>, StoreError> {
        let mut tx = self.reader().begin().await.map_err(map_sqlx)?;
        let Some(run_row) = sqlx::query(
            "SELECT id, workflow_id, version_id, definition, workflow_name, \
             trigger_node, mode, status, parent_run_id, parent_node_id, parent_depth, error, \
             input, target_node, reuse, dedupe_key, created_at, started_at, ended_at \
             FROM runs WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx)?
        else {
            return Ok(None);
        };

        let run = decode_run_record(&run_row)?;
        let step_rows = sqlx::query(
            "SELECT run_id, node_id, seq, status, attempts, input, output, \
             error, logs, started_at, ended_at \
             FROM run_steps WHERE run_id = ? ORDER BY seq ASC, node_id ASC",
        )
        .bind(id.to_string())
        .fetch_all(&mut *tx)
        .await
        .map_err(map_sqlx)?;
        let steps = step_rows
            .iter()
            .map(decode_step)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Some(RunState { run, steps }))
    }

    async fn list_runs(&self, filter: &RunFilter) -> Result<RunPage, StoreError> {
        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT id, workflow_id, workflow_name, version_id, trigger_node, mode, status, \
             parent_run_id, error, created_at, started_at, ended_at FROM runs WHERE 1 = 1",
        );

        if let Some(wf) = filter.workflow_id {
            qb.push(" AND workflow_id = ");
            qb.push_bind(wf.to_string());
        }
        if let Some(ref trigger) = filter.trigger_node {
            qb.push(" AND trigger_node = ");
            qb.push_bind(trigger);
        }
        if !filter.statuses.is_empty() {
            qb.push(" AND status IN (");
            let mut sep = qb.separated(", ");
            for status in &filter.statuses {
                sep.push_bind(status.as_str());
            }
            sep.push_unseparated(")");
        }
        if let Some(mode) = filter.mode {
            qb.push(" AND mode = ");
            qb.push_bind(mode.as_str());
        }
        if let Some(parent) = filter.parent_run_id {
            qb.push(" AND parent_run_id = ");
            qb.push_bind(parent.to_string());
        }
        if let Some(from) = filter.created_from {
            qb.push(" AND created_at >= ");
            qb.push_bind(to_ms(truncate(from)));
        }
        if let Some(before) = filter.created_before {
            qb.push(" AND created_at < ");
            qb.push_bind(to_ms(truncate(before)));
        }
        if let Some(after) = filter.after {
            let after_ms = to_ms(truncate(after.created_at));
            qb.push(" AND (created_at < ");
            qb.push_bind(after_ms);
            qb.push(" OR (created_at = ");
            qb.push_bind(after_ms);
            qb.push(" AND id < ");
            qb.push_bind(after.id.to_string());
            qb.push("))");
        }

        qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
        let fetch_limit = i64::from(filter.limit).saturating_add(1);
        qb.push_bind(fetch_limit);

        let rows = qb
            .build()
            .fetch_all(self.reader())
            .await
            .map_err(map_sqlx)?;

        let limit = filter.limit as usize;
        let has_more = rows.len() > limit;
        let mut runs = rows
            .iter()
            .take(limit)
            .map(decode_run_summary)
            .collect::<Result<Vec<_>, _>>()?;

        let next = if has_more {
            runs.last().map(|last| ironpipe_core::store::RunCursor {
                created_at: last.created_at,
                id: last.id,
            })
        } else {
            None
        };
        runs.truncate(limit);

        Ok(RunPage { runs, next })
    }

    async fn delete_run(&self, id: RunId) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        let status: Option<String> = sqlx::query_scalar("SELECT status FROM runs WHERE id = ?")
            .bind(id.to_string())
            .fetch_optional(&mut *tx)
            .await
            .map_err(map_sqlx)?;

        let status = status.ok_or_else(|| StoreError::not_found("run", id))?;
        let parsed: RunStatus = parse_enum(&status, "run status")?;
        if !parsed.is_terminal() {
            return Err(StoreError::Conflict("an active run cannot be deleted"));
        }

        sqlx::query("DELETE FROM runs WHERE id = ?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx)?;

        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn delete_runs_ended_before(
        &self,
        cutoff: DateTime<Utc>,
        limit: u32,
    ) -> Result<u64, StoreError> {
        let cutoff_ms = to_ms(truncate(cutoff));
        let result = sqlx::query(
            "DELETE FROM runs WHERE id IN ( \
                 SELECT id FROM runs \
                 WHERE ended_at IS NOT NULL AND ended_at < ? \
                 ORDER BY ended_at ASC, id ASC \
                 LIMIT ? \
             )",
        )
        .bind(cutoff_ms)
        .bind(i64::from(limit))
        .execute(self.writer())
        .await
        .map_err(map_sqlx)?;

        Ok(result.rows_affected())
    }

    async fn find_interrupted(&self) -> Result<Vec<RunRecord>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, workflow_id, version_id, definition, workflow_name, \
             trigger_node, mode, status, parent_run_id, parent_node_id, parent_depth, error, \
             input, target_node, reuse, dedupe_key, created_at, started_at, ended_at \
             FROM runs WHERE status IN ('queued', 'running') \
             ORDER BY created_at ASC, id ASC",
        )
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_run_record).collect()
    }
}
