//! Slugs and the checks of an agent that need stored records.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use ironpipe_ai::agent::select_trigger;
use ironpipe_core::{
    AgentChannelKind, AgentUpdate, CredentialId, Issue,
    store::{Store, StoreError},
};
use ironpipe_triggers::schedule::preview_cron;

const MAX_SLUG: usize = 64;

/// A slug made from a name: lowercase ASCII letters and digits joined by hyphens.
fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(MAX_SLUG);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() {
        "agent".to_owned()
    } else {
        slug.to_owned()
    }
}

/// The slug of `name`, with `-2`, `-3`, and so on when it is taken.
pub(crate) async fn unique_slug(store: &dyn Store, name: &str) -> Result<String, StoreError> {
    let base = slugify(name);
    let mut slug = base.clone();
    let mut number = 1_u32;
    while store.find_agent_by_slug(&slug).await?.is_some() {
        number += 1;
        let suffix = format!("-{number}");
        // The base is ASCII, so any byte index is a character boundary.
        let keep = base.len().min(MAX_SLUG - suffix.len());
        slug = format!("{}{suffix}", base[..keep].trim_end_matches('-'));
    }
    Ok(slug)
}

fn issue(path: String, message: &str) -> Issue {
    Issue {
        path,
        node_id: None,
        message: message.to_owned(),
    }
}

/// Checks that referenced records exist and fit, and the cron syntax. Run after
/// [`ironpipe_core::validate_agent`], which checks everything local.
pub(crate) async fn check_references(
    store: &dyn Store,
    agent: &AgentUpdate,
    timezone: &str,
    now: DateTime<Utc>,
) -> Result<Vec<Issue>, StoreError> {
    let credentials: HashMap<CredentialId, String> = store
        .list_credentials()
        .await?
        .into_iter()
        .map(|meta| (meta.id, meta.credential_type))
        .collect();
    let mut issues = Vec::new();
    let mut require = |path: String, id: Option<CredentialId>, kind: &str| {
        let Some(id) = id else { return };
        match credentials.get(&id) {
            None => issues.push(issue(path, "This credential does not exist.")),
            Some(found) if found != kind => {
                issues.push(issue(path, &format!("Choose a credential of type {kind}.")))
            }
            Some(_) => {}
        }
    };

    if let Some(primary) = &agent.model.primary {
        require(
            "model.primary.credential_id".into(),
            primary.credential_id,
            "ai",
        );
    }
    for (i, choice) in agent.model.fallbacks.iter().enumerate() {
        require(
            format!("model.fallbacks[{i}].credential_id"),
            choice.credential_id,
            "ai",
        );
    }
    require(
        "web_search.credential_id".into(),
        agent.web_search.credential_id,
        "exa",
    );
    for (i, channel) in agent.channels.iter().enumerate() {
        let (key, kind) = match channel.kind {
            AgentChannelKind::Web => ("password_credential", "bearer"),
            AgentChannelKind::WhatsappCloud => ("credential_id", "whatsapp_cloud"),
            AgentChannelKind::Instagram => ("credential_id", "instagram"),
            AgentChannelKind::Api | AgentChannelKind::WhatsappWeb => continue,
        };
        // A missing or malformed ID is reported by the local checks.
        let id = channel
            .config
            .get(key)
            .and_then(|value| value.as_str())
            .and_then(|text| text.parse().ok());
        require(format!("channels[{i}].config.{key}"), id, kind);
    }

    for (i, tool) in agent.tools.iter().enumerate() {
        let workflow = store
            .get_workflow(tool.workflow_id)
            .await?
            .filter(|record| !record.archived);
        let Some(workflow) = workflow else {
            issues.push(issue(
                format!("tools[{i}].workflow_id"),
                "This workflow does not exist.",
            ));
            continue;
        };
        let Some(trigger) = tool.trigger_node.as_deref() else {
            continue;
        };
        let version = match workflow.published_version_id {
            Some(id) => store.get_version(id).await?,
            None => None,
        };
        if version.is_none_or(|v| select_trigger(&v.definition, Some(trigger)).is_none()) {
            issues.push(issue(
                format!("tools[{i}].trigger_node"),
                "Choose a trigger of the published version.",
            ));
        }
    }

    let schedule = &agent.schedule;
    if schedule.enabled
        && let Err(error) = preview_cron(&schedule.cron, timezone, now, 1)
    {
        issues.push(issue("schedule.cron".into(), &error.to_string()));
    }
    Ok(issues)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_ascii_hyphenated_and_bounded() {
        assert_eq!(slugify("  Support Bot (EU)!  "), "support-bot-eu");
        assert_eq!(slugify("¿¡"), "agent");
        assert_eq!(slugify("Café"), "caf");
        assert_eq!(slugify(&"a".repeat(100)).len(), MAX_SLUG);
        assert_eq!(slugify(&format!("{} b", "a".repeat(63))), "a".repeat(63));
    }
}
