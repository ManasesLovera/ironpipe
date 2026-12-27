//! `WorkflowStore` implementation for SQLite.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use ironpipe_core::store::{
    ActiveTrigger, Publish, StoreError, TriggerFilter, TriggerSpec, VersionSummary, WorkflowFilter,
    WorkflowLastRun, WorkflowPage, WorkflowRecord, WorkflowSort, WorkflowStore, WorkflowSummary,
    WorkflowVersion,
};
use ironpipe_core::{VersionId, Workflow, WorkflowId};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Sqlite, Transaction};

use crate::SqliteStore;
use crate::util::{
    from_json, from_ms, from_ms_opt, int, int_opt, is_unique, map_sqlx, map_unique, parse_enum,
    parse_id, parse_trigger_kind, text, text_opt, to_json, to_ms, trigger_kind_text, truncate,
};

fn decode_workflow(row: &SqliteRow) -> Result<WorkflowRecord, StoreError> {
    let draft_text = text(row, "draft")?;
    let published = text_opt(row, "published_version_id")?
        .map(|s| parse_id::<VersionId>(&s))
        .transpose()?;
    Ok(WorkflowRecord {
        id: parse_id(&text(row, "id")?)?,
        draft: from_json(&draft_text)?,
        revision: u64::try_from(int(row, "revision")?)
            .map_err(|_| StoreError::Backend("the database contains an invalid revision".into()))?,
        published_version_id: published,
        archived: int(row, "archived")? != 0,
        created_at: from_ms(int(row, "created_at")?)?,
        updated_at: from_ms(int(row, "updated_at")?)?,
    })
}

fn decode_workflow_summary(row: &SqliteRow) -> Result<WorkflowSummary, StoreError> {
    let published = text_opt(row, "published_version_id")?
        .map(|s| parse_id::<VersionId>(&s))
        .transpose()?;
    let last_run = text_opt(row, "last_run_id")?
        .map(|id| {
            Ok::<_, StoreError>(WorkflowLastRun {
                id: parse_id(&id)?,
                status: parse_enum(&text(row, "last_run_status")?, "run status")?,
                started_at: from_ms_opt(int_opt(row, "last_run_started_at")?)?,
            })
        })
        .transpose()?;
    Ok(WorkflowSummary {
        id: parse_id(&text(row, "id")?)?,
        name: text(row, "name")?,
        revision: u64::try_from(int(row, "revision")?)
            .map_err(|_| StoreError::Backend("the database contains an invalid revision".into()))?,
        published_version_id: published,
        archived: int(row, "archived")? != 0,
        created_at: from_ms(int(row, "created_at")?)?,
        updated_at: from_ms(int(row, "updated_at")?)?,
        last_run,
    })
}

fn decode_version_summary(row: &SqliteRow) -> Result<VersionSummary, StoreError> {
    Ok(VersionSummary {
        id: parse_id(&text(row, "id")?)?,
        workflow_id: parse_id(&text(row, "workflow_id")?)?,
        number: u64::try_from(int(row, "number")?).map_err(|_| {
            StoreError::Backend("the database contains an invalid version number".into())
        })?,
        name: text(row, "name")?,
        description: text(row, "description")?,
        created_at: from_ms(int(row, "created_at")?)?,
    })
}

fn decode_version(row: &SqliteRow) -> Result<WorkflowVersion, StoreError> {
    let summary = decode_version_summary(row)?;
    let definition: Workflow = from_json(&text(row, "definition")?)?;
    Ok(WorkflowVersion {
        summary,
        definition,
    })
}

fn decode_active_trigger(row: &SqliteRow) -> Result<ActiveTrigger, StoreError> {
    Ok(ActiveTrigger {
        workflow_id: parse_id(&text(row, "workflow_id")?)?,
        version_id: parse_id(&text(row, "version_id")?)?,
        trigger: TriggerSpec {
            node_id: text(row, "node_id")?,
            kind: parse_trigger_kind(&text(row, "kind")?)?,
            method: text_opt(row, "method")?,
            path: text_opt(row, "path")?,
        },
    })
}

async fn check_revision(
    tx: &mut Transaction<'_, Sqlite>,
    id: WorkflowId,
    expected: u64,
) -> Result<SqliteRow, StoreError> {
    let row = sqlx::query(
        "SELECT id, name, draft, revision, published_version_id, archived, created_at, updated_at \
         FROM workflows WHERE id = ?",
    )
    .bind(id.to_string())
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_sqlx)?
    .ok_or_else(|| StoreError::not_found("workflow", id))?;

    let current = u64::try_from(int(&row, "revision")?)
        .map_err(|_| StoreError::Backend("the database contains an invalid revision".into()))?;
    if current != expected {
        return Err(StoreError::RevisionConflict { current });
    }
    Ok(row)
}

async fn replace_draft(
    tx: &mut Transaction<'_, Sqlite>,
    id: WorkflowId,
    expected: u64,
    draft: Workflow,
    now: DateTime<Utc>,
) -> Result<WorkflowRecord, StoreError> {
    let row = check_revision(tx, id, expected).await?;
    let published = text_opt(&row, "published_version_id")?
        .map(|s| parse_id::<VersionId>(&s))
        .transpose()?;
    let archived = int(&row, "archived")? != 0;
    let created_at = from_ms(int(&row, "created_at")?)?;
    let updated_at = truncate(now);
    let new_revision = expected.checked_add(1).ok_or_else(|| {
        StoreError::Backend("the workflow revision exceeded the maximum value".into())
    })?;
    let draft_json = to_json(&draft)?;

    sqlx::query(
        "UPDATE workflows SET name = ?, draft = ?, revision = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&draft.name)
    .bind(&draft_json)
    .bind(i64::try_from(new_revision).map_err(|_| {
        StoreError::Backend("the workflow revision exceeded the maximum value".into())
    })?)
    .bind(to_ms(updated_at))
    .bind(id.to_string())
    .execute(&mut **tx)
    .await
    .map_err(map_sqlx)?;

    Ok(WorkflowRecord {
        id,
        draft,
        revision: new_revision,
        published_version_id: published,
        archived,
        created_at,
        updated_at,
    })
}

async fn unpublish_tx(
    tx: &mut Transaction<'_, Sqlite>,
    id: WorkflowId,
    now: DateTime<Utc>,
) -> Result<(), StoreError> {
    let result = sqlx::query(
        "UPDATE workflows SET published_version_id = NULL, updated_at = ? WHERE id = ?",
    )
    .bind(to_ms(now))
    .bind(id.to_string())
    .execute(&mut **tx)
    .await
    .map_err(map_sqlx)?;

    if result.rows_affected() == 0 {
        return Err(StoreError::not_found("workflow", id));
    }

    sqlx::query("DELETE FROM active_triggers WHERE workflow_id = ?")
        .bind(id.to_string())
        .execute(&mut **tx)
        .await
        .map_err(map_sqlx)?;

    Ok(())
}

async fn find_path_owner(
    tx: &mut Transaction<'_, Sqlite>,
    kind: &str,
    method: Option<&str>,
    path: &str,
) -> Result<Option<(WorkflowId, String)>, StoreError> {
    let row = sqlx::query(
        "SELECT w.id, w.name FROM active_triggers t \
         JOIN workflows w ON w.id = t.workflow_id \
         WHERE t.kind = ? AND COALESCE(t.method, '') = COALESCE(?, '') AND t.path = ?",
    )
    .bind(kind)
    .bind(method)
    .bind(path)
    .fetch_optional(&mut **tx)
    .await
    .map_err(map_sqlx)?;

    match row {
        Some(row) => Ok(Some((parse_id(&text(&row, "id")?)?, text(&row, "name")?))),
        None => Ok(None),
    }
}

#[async_trait]
impl WorkflowStore for SqliteStore {
    async fn create_workflow(
        &self,
        id: WorkflowId,
        draft: Workflow,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError> {
        let now = truncate(now);
        let now_ms = to_ms(now);
        let draft_json = to_json(&draft)?;

        sqlx::query(
            "INSERT INTO workflows (id, name, draft, revision, published_version_id, archived, created_at, updated_at) \
             VALUES (?, ?, ?, 1, NULL, 0, ?, ?)",
        )
        .bind(id.to_string())
        .bind(&draft.name)
        .bind(&draft_json)
        .bind(now_ms)
        .bind(now_ms)
        .execute(self.writer())
        .await
        .map_err(|e| map_unique(e, "workflow"))?;

        Ok(WorkflowRecord {
            id,
            draft,
            revision: 1,
            published_version_id: None,
            archived: false,
            created_at: now,
            updated_at: now,
        })
    }

    async fn get_workflow(&self, id: WorkflowId) -> Result<Option<WorkflowRecord>, StoreError> {
        let row = sqlx::query(
            "SELECT id, name, draft, revision, published_version_id, archived, created_at, updated_at \
             FROM workflows WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(self.reader())
        .await
        .map_err(map_sqlx)?;

        row.as_ref().map(decode_workflow).transpose()
    }

    async fn list_workflows(&self, filter: &WorkflowFilter) -> Result<WorkflowPage, StoreError> {
        let archived = i64::from(filter.archived);
        let search_pattern = filter
            .search
            .as_ref()
            .map(|s| format!("%{}%", escape_like(&s.to_ascii_lowercase())));

        let mut count_qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT COUNT(*) FROM workflows WHERE archived = ");
        count_qb.push_bind(archived);
        if let Some(ref pattern) = search_pattern {
            count_qb.push(" AND lower(name) LIKE ");
            count_qb.push_bind(pattern);
            count_qb.push(" ESCAPE '\\'");
        }
        let mut tx = self.reader().begin().await.map_err(map_sqlx)?;
        let total: i64 = count_qb
            .build_query_scalar()
            .fetch_one(&mut *tx)
            .await
            .map_err(map_sqlx)?;

        let order = match filter.sort {
            WorkflowSort::Updated => " ORDER BY updated_at DESC, id DESC",
            WorkflowSort::Created => " ORDER BY created_at DESC, id DESC",
            WorkflowSort::Name => " ORDER BY lower(name) ASC, id ASC",
        };
        // Cut the page first, so the latest run is looked up only for its rows.
        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            "WITH page AS (SELECT id, name, revision, published_version_id, archived, created_at, updated_at \
             FROM workflows WHERE archived = ",
        );
        qb.push_bind(archived);
        if let Some(ref pattern) = search_pattern {
            qb.push(" AND lower(name) LIKE ");
            qb.push_bind(pattern);
            qb.push(" ESCAPE '\\'");
        }
        qb.push(order);
        qb.push(" LIMIT ");
        qb.push_bind(i64::from(filter.limit));
        qb.push(" OFFSET ");
        qb.push_bind(i64::try_from(filter.offset).unwrap_or(i64::MAX));
        // `last` renames every run column, so the shared order can only mean the page's.
        qb.push(
            ") SELECT page.*, last.last_run_id, last.last_run_status, last.last_run_started_at \
             FROM page LEFT JOIN (SELECT id AS last_run_id, status AS last_run_status, \
             started_at AS last_run_started_at FROM runs) AS last \
             ON last.last_run_id = (SELECT r.id FROM runs r WHERE r.workflow_id = page.id \
             ORDER BY r.created_at DESC, r.id DESC LIMIT 1)",
        );
        qb.push(order);

        let rows = qb.build().fetch_all(&mut *tx).await.map_err(map_sqlx)?;
        tx.commit().await.map_err(map_sqlx)?;

        let workflows = rows
            .iter()
            .map(decode_workflow_summary)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(WorkflowPage {
            workflows,
            total: u64::try_from(total).unwrap_or(0),
        })
    }

    async fn save_draft(
        &self,
        id: WorkflowId,
        expected_revision: u64,
        draft: Workflow,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        let record = replace_draft(&mut tx, id, expected_revision, draft, now).await?;
        tx.commit().await.map_err(map_sqlx)?;
        Ok(record)
    }

    async fn set_archived(
        &self,
        id: WorkflowId,
        archived: bool,
        now: DateTime<Utc>,
    ) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        if archived {
            unpublish_tx(&mut tx, id, now).await?;
        }
        let result = sqlx::query("UPDATE workflows SET archived = ?, updated_at = ? WHERE id = ?")
            .bind(i64::from(archived))
            .bind(to_ms(now))
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx)?;

        if result.rows_affected() == 0 {
            return Err(StoreError::not_found("workflow", id));
        }

        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn publish(&self, publish: Publish) -> Result<WorkflowVersion, StoreError> {
        let mut tx = self.begin_write().await?;
        let id = publish.workflow_id;
        let row = check_revision(&mut tx, id, publish.expected_revision).await?;

        if int(&row, "archived")? != 0 {
            return Err(StoreError::Conflict(
                "an archived workflow cannot be published",
            ));
        }

        let wf_name = text(&row, "name")?;
        let draft_json = text(&row, "draft")?;
        let definition: Workflow = from_json(&draft_json)?;

        // Check for duplicate trigger paths within the request itself or owned by
        // another workflow.
        for (i, spec) in publish.triggers.iter().enumerate() {
            let Some(ref path) = spec.path else {
                continue;
            };
            let dup_in_request = publish.triggers[..i].iter().any(|other| {
                other.kind == spec.kind && other.method == spec.method && other.path == spec.path
            });
            if dup_in_request {
                return Err(StoreError::PathConflict {
                    workflow_id: id,
                    workflow_name: wf_name,
                    path: path.clone(),
                });
            }
            if let Some((owner_id, owner_name)) = find_path_owner(
                &mut tx,
                trigger_kind_text(spec.kind),
                spec.method.as_deref(),
                path,
            )
            .await?
                && owner_id != id
            {
                return Err(StoreError::PathConflict {
                    workflow_id: owner_id,
                    workflow_name: owner_name,
                    path: path.clone(),
                });
            }
        }

        let next_number: i64 = sqlx::query_scalar(
            "SELECT COALESCE(MAX(number), 0) + 1 FROM workflow_versions WHERE workflow_id = ?",
        )
        .bind(id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(map_sqlx)?;

        let created_at = truncate(publish.now);
        sqlx::query(
            "INSERT INTO workflow_versions (id, workflow_id, number, name, description, definition, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(publish.version_id.to_string())
        .bind(id.to_string())
        .bind(next_number)
        .bind(&publish.name)
        .bind(&publish.description)
        .bind(&draft_json)
        .bind(to_ms(created_at))
        .execute(&mut *tx)
        .await
        .map_err(|e| map_unique(e, "version"))?;

        sqlx::query("DELETE FROM active_triggers WHERE workflow_id = ?")
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx)?;

        for spec in &publish.triggers {
            let res = sqlx::query(
                "INSERT INTO active_triggers (workflow_id, node_id, version_id, kind, method, path) \
                 VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(id.to_string())
            .bind(&spec.node_id)
            .bind(publish.version_id.to_string())
            .bind(trigger_kind_text(spec.kind))
            .bind(spec.method.as_deref())
            .bind(spec.path.as_deref())
            .execute(&mut *tx)
            .await;

            if let Err(err) = res {
                if is_unique(&err)
                    && let Some(ref path) = spec.path
                {
                    if let Some((owner_id, owner_name)) = find_path_owner(
                        &mut tx,
                        trigger_kind_text(spec.kind),
                        spec.method.as_deref(),
                        path,
                    )
                    .await?
                    {
                        return Err(StoreError::PathConflict {
                            workflow_id: owner_id,
                            workflow_name: owner_name,
                            path: path.clone(),
                        });
                    }
                    return Err(StoreError::PathConflict {
                        workflow_id: id,
                        workflow_name: wf_name,
                        path: path.clone(),
                    });
                }
                return Err(map_sqlx(err));
            }
        }

        sqlx::query("UPDATE workflows SET published_version_id = ?, updated_at = ? WHERE id = ?")
            .bind(publish.version_id.to_string())
            .bind(to_ms(created_at))
            .bind(id.to_string())
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx)?;

        tx.commit().await.map_err(map_sqlx)?;

        Ok(WorkflowVersion {
            summary: VersionSummary {
                id: publish.version_id,
                workflow_id: id,
                number: u64::try_from(next_number).unwrap_or(1),
                name: publish.name,
                description: publish.description,
                created_at,
            },
            definition,
        })
    }

    async fn unpublish(&self, id: WorkflowId, now: DateTime<Utc>) -> Result<(), StoreError> {
        let mut tx = self.begin_write().await?;
        unpublish_tx(&mut tx, id, now).await?;
        tx.commit().await.map_err(map_sqlx)?;
        Ok(())
    }

    async fn list_versions(&self, id: WorkflowId) -> Result<Vec<WorkflowVersion>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, workflow_id, number, name, description, definition, created_at \
             FROM workflow_versions WHERE workflow_id = ? ORDER BY number DESC",
        )
        .bind(id.to_string())
        .fetch_all(self.reader())
        .await
        .map_err(map_sqlx)?;

        rows.iter().map(decode_version).collect()
    }

    async fn get_version(&self, id: VersionId) -> Result<Option<WorkflowVersion>, StoreError> {
        let row = sqlx::query(
            "SELECT id, workflow_id, number, name, description, definition, created_at \
             FROM workflow_versions WHERE id = ?",
        )
        .bind(id.to_string())
        .fetch_optional(self.reader())
        .await
        .map_err(map_sqlx)?;

        row.as_ref().map(decode_version).transpose()
    }

    async fn restore_version(
        &self,
        id: WorkflowId,
        version_id: VersionId,
        expected_revision: u64,
        now: DateTime<Utc>,
    ) -> Result<WorkflowRecord, StoreError> {
        let mut tx = self.begin_write().await?;
        let def_text: Option<String> = sqlx::query_scalar(
            "SELECT definition FROM workflow_versions WHERE id = ? AND workflow_id = ?",
        )
        .bind(version_id.to_string())
        .bind(id.to_string())
        .fetch_optional(&mut *tx)
        .await
        .map_err(map_sqlx)?;

        let def_text = def_text.ok_or_else(|| StoreError::not_found("version", version_id))?;
        let definition: Workflow = from_json(&def_text)?;
        let record = replace_draft(&mut tx, id, expected_revision, definition, now).await?;
        tx.commit().await.map_err(map_sqlx)?;
        Ok(record)
    }

    async fn find_active_triggers(
        &self,
        filter: &TriggerFilter,
    ) -> Result<Vec<ActiveTrigger>, StoreError> {
        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT workflow_id, node_id, version_id, kind, method, path \
             FROM active_triggers WHERE 1 = 1",
        );
        if let Some(kind) = filter.kind {
            qb.push(" AND kind = ");
            qb.push_bind(trigger_kind_text(kind));
        }
        if let Some(ref path) = filter.path {
            qb.push(" AND path = ");
            qb.push_bind(path);
        }
        if let Some(ref method) = filter.method {
            qb.push(" AND method = ");
            qb.push_bind(method);
        }
        if let Some(wf) = filter.workflow_id {
            qb.push(" AND workflow_id = ");
            qb.push_bind(wf.to_string());
        }
        qb.push(" ORDER BY workflow_id ASC, node_id ASC");

        let rows = qb
            .build()
            .fetch_all(self.reader())
            .await
            .map_err(map_sqlx)?;

        rows.iter().map(decode_active_trigger).collect()
    }
}

fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
