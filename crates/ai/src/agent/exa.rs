//! Web search through Exa.

use ironpipe_core::Agent;
use reqwest::header::HeaderValue;
use serde_json::{Value, json};

use super::AgentRuntime;
use crate::error::truncate_chars;

const DEFAULT_BASE: &str = "https://api.exa.ai";
const BASE_ENV: &str = "IRONPIPE_EXA_API_BASE";
const BASE_SETTING: &str = "exa.api_base";
/// Most characters of one result.
const RESULT_CHARS: usize = 4_000;
/// Most bytes read from a reply.
const REPLY_BYTES: usize = 4 * 1024 * 1024;

fn api_base(environment: Option<String>, setting: Option<Value>) -> String {
    let set = |text: &String| !text.trim().is_empty();
    environment
        .filter(set)
        .or_else(|| setting?.as_str().map(str::to_owned).filter(set))
        .unwrap_or_else(|| DEFAULT_BASE.to_owned())
        .trim()
        .trim_end_matches('/')
        .to_owned()
}

/// The results as the model reads them, each under [`RESULT_CHARS`] characters.
fn results(reply: &Value, max: usize) -> Option<Value> {
    let entries = reply.get("results")?.as_array()?;
    Some(
        entries
            .iter()
            .take(max)
            .map(|entry| {
                let field = |key: &str, max: usize| {
                    truncate_chars(entry.get(key).and_then(Value::as_str).unwrap_or(""), max)
                };
                let title = field("title", 300);
                let url = field("url", 1_000);
                let left = RESULT_CHARS - title.chars().count() - url.chars().count();
                json!({ "title": title, "url": url, "text": field("text", left) })
            })
            .collect(),
    )
}

impl AgentRuntime {
    /// Runs one search. It is never retried. Errors are short and free of secrets.
    pub(crate) async fn web_search(&self, agent: &Agent, query: &str) -> Result<String, String> {
        let no_credential = || "Web search has no usable Exa credential.".to_owned();
        let id = agent.web_search.credential_id.ok_or_else(no_credential)?;
        let credential = self
            .credentials
            .get(&id.to_string())
            .await
            .map_err(|_| no_credential())?;
        let key = credential
            .field("api_key")
            .filter(|key| credential.credential_type == "exa" && !key.is_empty())
            .ok_or_else(no_credential)?;
        let mut header = HeaderValue::from_str(key).map_err(|_| no_credential())?;
        header.set_sensitive(true);

        let setting = self
            .store
            .get_setting(BASE_SETTING)
            .await
            .map_err(|_| "Web search settings could not be read.".to_owned())?;
        let base = api_base(std::env::var(BASE_ENV).ok(), setting);
        let max = agent.web_search.max_results.clamp(1, 10);
        let failed = |_| "The search service could not be reached.".to_owned();
        let mut response = self
            .http
            .post(format!("{base}/search"))
            .header("x-api-key", header)
            .json(&json!({
                "query": query,
                "numResults": max,
                // Without this, Exa returns no page text.
                "contents": { "text": { "maxCharacters": RESULT_CHARS } },
            }))
            .send()
            .await
            .map_err(failed)?;
        let status = response.status();
        if !status.is_success() {
            return Err(format!(
                "The search service returned HTTP {}.",
                status.as_u16()
            ));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            body.extend_from_slice(&chunk);
            if body.len() > REPLY_BYTES {
                return Err("The search reply was too large.".into());
            }
        }
        serde_json::from_slice(&body)
            .ok()
            .and_then(|reply| results(&reply, max as usize))
            .map(|results| results.to_string().replace(key, "[redacted]"))
            .ok_or_else(|| "The search service sent an unexpected reply.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_overrides_the_setting_and_the_default() {
        let setting = || Some(json!("http://setting/"));
        assert_eq!(api_base(Some("http://env".into()), setting()), "http://env");
        assert_eq!(api_base(Some(String::new()), setting()), "http://setting");
        assert_eq!(api_base(None, None), DEFAULT_BASE);
        assert_eq!(api_base(None, Some(json!(1))), DEFAULT_BASE);
    }
}
