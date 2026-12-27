//! WhatsApp Cloud and Instagram: Meta payloads, queued turns, and replies.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use hmac::{Hmac, KeyInit, Mac};
use ironpipe_ai::agent::TurnRequest;
use ironpipe_core::{
    AgentChannel, AgentChannelId, AgentChannelKind, AgentId, CancellationToken, Credential,
    CredentialError, CredentialResolver, store::StoreError,
};
use serde_json::{Value, json};
use sha2::Sha256;

use super::{Turn, TurnItem};
use crate::state::AppState;

const DEFAULT_BASE: &str = "https://graph.facebook.com/v23.0";
const BASE_SETTING: &str = "meta.api_base";
const BASE_ENV: &str = "IRONPIPE_META_API_BASE";
const SEND_TIMEOUT: Duration = Duration::from_secs(30);
const SEND_FAILED: &str = "The reply could not be sent.";
const CHUNK_CHARS: usize = 1_000;
const MAX_CHUNKS: usize = 8;
/// Instagram also limits the text of one message in UTF-8 bytes.
const INSTAGRAM_BYTES: usize = 1_000;

/// A text message from another person.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Inbound {
    /// The provider's message ID.
    pub(crate) id: String,
    sender: String,
    text: String,
}

struct Job {
    agent_id: AgentId,
    channel_id: AgentChannelId,
    message: Inbound,
}

type SessionKey = (AgentChannelId, String);

/// Messages waiting for their session, so that one session runs one turn at a time,
/// in arrival order. A session has an entry only while its worker runs.
#[derive(Clone, Default)]
pub(crate) struct Queues(Arc<Mutex<HashMap<SessionKey, VecDeque<Job>>>>);

impl Queues {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionKey, VecDeque<Job>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The next job of a session, or `None` after forgetting the idle session.
    fn next(&self, key: &SessionKey) -> Option<Job> {
        let mut sessions = self.lock();
        let job = sessions.get_mut(key).and_then(VecDeque::pop_front);
        if job.is_none() {
            sessions.remove(key);
        }
        job
    }
}

/// Queues a turn for a message and returns at once.
pub(crate) fn schedule(
    state: &AppState,
    agent_id: AgentId,
    channel_id: AgentChannelId,
    message: Inbound,
) {
    let key = (channel_id, message.sender.clone());
    let mut job = Job {
        agent_id,
        channel_id,
        message,
    };
    let queues = state.agents().meta().clone();
    {
        let mut sessions = queues.lock();
        if let Some(waiting) = sessions.get_mut(&key) {
            waiting.push_back(job);
            return;
        }
        sessions.insert(key.clone(), VecDeque::new());
    }
    let state = state.clone();
    tokio::spawn(async move {
        let shutdown = state.shutdown_signal();
        loop {
            // Its own task, so a panic cannot leave the session stuck.
            let turn = tokio::spawn(deliver(state.clone(), job, shutdown.clone()));
            if let Err(error) = turn.await {
                tracing::error!(%error, "a Meta channel turn stopped unexpectedly");
            }
            job = match queues.next(&key) {
                Some(next) => next,
                None => break,
            };
        }
    });
}

/// The channel, if it is an enabled WhatsApp Cloud or Instagram channel.
pub(crate) async fn find_channel(
    state: &AppState,
    id: AgentChannelId,
) -> Result<Option<(AgentId, AgentChannel)>, StoreError> {
    Ok(state
        .store()
        .get_agent_channel(id)
        .await?
        .filter(|(_, channel)| {
            channel.enabled
                && matches!(
                    channel.kind,
                    AgentChannelKind::WhatsappCloud | AgentChannelKind::Instagram
                )
        }))
}

/// The channel's credential, which must have the channel's type.
pub(crate) async fn credential(
    state: &AppState,
    channel: &AgentChannel,
) -> Result<Credential, CredentialError> {
    let id = channel
        .config
        .get("credential_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let credential = state.secrets().get(id).await?;
    if credential.credential_type != channel.kind.as_str() {
        return Err(CredentialError::NotFound(id.to_owned()));
    }
    Ok(credential)
}

/// Whether `header` is `sha256=<hex>` of the body under the app secret.
pub(crate) fn signature_matches(secret: &str, body: &[u8], header: &str) -> bool {
    let Some(signature) = header
        .strip_prefix("sha256=")
        .and_then(|text| hex::decode(text).ok())
    else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&signature).is_ok()
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn text_at<'a>(value: &'a Value, path: &str) -> Option<&'a str> {
    value
        .pointer(path)?
        .as_str()
        .filter(|text| !text.is_empty())
}

fn inbound(id: Option<&str>, sender: Option<&str>, text: Option<&str>) -> Option<Inbound> {
    Some(Inbound {
        id: id?.to_owned(),
        sender: sender?.to_owned(),
        text: text.filter(|text| !text.trim().is_empty())?.to_owned(),
    })
}

/// The text messages of a webhook body that are for this credential. Everything else,
/// such as statuses, echoes, reactions, and media, is left out.
pub(crate) fn parse(kind: AgentChannelKind, credential: &Credential, body: &Value) -> Vec<Inbound> {
    let object = body.get("object").and_then(Value::as_str);
    let entries = list(body, "entry");
    match (kind, object) {
        (AgentChannelKind::WhatsappCloud, Some("whatsapp_business_account")) => {
            let number = credential.field("phone_number_id").map(str::trim);
            entries
                .flat_map(|entry| list(entry, "changes"))
                .filter_map(|change| change.get("value"))
                // Another number of the same app must not be answered from this one.
                .filter(|value| {
                    text_at(value, "/metadata/phone_number_id").is_none_or(|id| Some(id) == number)
                })
                .flat_map(|value| {
                    let own = text_at(value, "/metadata/display_phone_number");
                    list(value, "messages").filter_map(move |message| {
                        if text_at(message, "/type") != Some("text") {
                            return None;
                        }
                        let sender = text_at(message, "/from");
                        if sender.is_none() {
                            tracing::warn!(
                                "skipped a WhatsApp message without a sender phone number"
                            );
                        }
                        inbound(
                            text_at(message, "/id"),
                            sender.filter(|from| Some(*from) != own),
                            text_at(message, "/text/body"),
                        )
                    })
                })
                .collect()
        }
        (AgentChannelKind::Instagram, Some("instagram")) => {
            let account = credential.field("ig_user_id").map(str::trim);
            entries
                // Another account of the same app must not be answered from this one.
                .filter(|entry| {
                    let ours = account.is_some() && text_at(entry, "/id") == account;
                    if !ours {
                        tracing::warn!("skipped an Instagram entry for another account");
                    }
                    ours
                })
                .flat_map(|entry| {
                    list(entry, "messaging").filter_map(move |event| {
                        let message = event.get("message")?;
                        let flagged = ["is_echo", "is_self", "is_deleted", "is_unsupported"]
                            .iter()
                            .any(|flag| message.get(*flag).and_then(Value::as_bool) == Some(true));
                        if flagged || message.get("attachments").is_some() {
                            return None;
                        }
                        let sender = text_at(event, "/sender/id").filter(|id| Some(*id) != account);
                        inbound(text_at(message, "/mid"), sender, text_at(message, "/text"))
                    })
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Where to cut a text that is over the limits of one message.
fn cut(text: &str, max_bytes: usize) -> usize {
    let Some((end, _)) = text
        .char_indices()
        .enumerate()
        .find(|(count, (at, c))| *count >= CHUNK_CHARS || at + c.len_utf8() > max_bytes)
        .map(|(_, found)| found)
    else {
        return text.len();
    };
    let window = &text[..end];
    let paragraph = window.rfind("\n\n").filter(|at| *at > 0);
    if let Some(at) = paragraph.filter(|at| *at >= end / 2) {
        return at;
    }
    let sentence = window
        .char_indices()
        .rev()
        .map(|(at, c)| (at + c.len_utf8(), c))
        .find(|(after, c)| {
            matches!(c, '.' | '!' | '?' | '…') && text[*after..].starts_with(char::is_whitespace)
        })
        .map(|(after, _)| after);
    sentence.max(paragraph).unwrap_or(end)
}

/// At most [`MAX_CHUNKS`] messages; text beyond them is dropped.
fn split(text: &str, max_bytes: usize) -> Vec<&str> {
    let mut rest = text.trim();
    let mut chunks = Vec::new();
    while !rest.is_empty() && chunks.len() < MAX_CHUNKS {
        let at = cut(rest, max_bytes);
        chunks.push(rest[..at].trim_end());
        rest = rest[at..].trim_start();
    }
    chunks
}

/// Runs the turn of one message and sends the reply.
async fn deliver(state: AppState, job: Job, shutdown: CancellationToken) {
    if shutdown.is_cancelled() {
        return;
    }
    // Read now, so that a change made while the message waited applies.
    let agent = match state.store().get_agent(job.agent_id).await {
        Ok(Some(agent)) => agent,
        Ok(None) => return,
        Err(error) => {
            tracing::error!(%error, "a Meta channel turn could not read its agent");
            return;
        }
    };
    let Some(channel) = agent
        .channels
        .iter()
        .find(|channel| channel.id == job.channel_id && channel.enabled)
        .cloned()
    else {
        return;
    };
    let prefix = match channel.kind {
        AgentChannelKind::Instagram => "ig",
        _ => "wa",
    };
    let request = TurnRequest {
        agent,
        channel: channel.kind.as_str().to_owned(),
        session_key: format!("{prefix}:{}", job.message.sender),
        external_user: Some(job.message.sender.clone()),
        input: job.message.text,
        history: None,
        extra_instructions: None,
        cancel: CancellationToken::new(),
    };
    let mut turn = Turn::start(state.agents().runtime().clone(), request, &shutdown);
    while let Some(item) = turn.next().await {
        let TurnItem::End(result) = item else {
            continue;
        };
        match *result {
            Ok(outcome) => {
                if outcome.text.trim().is_empty() {
                    return;
                }
                if let Err(reason) =
                    send(&state, &channel, &job.message.sender, &outcome.text).await
                {
                    tracing::warn!(channel = %channel.id, %reason, "a reply could not be sent");
                    // An error already stored keeps its exact text: history depends on it.
                    if outcome.message.error.is_none()
                        && let Err(error) = state
                            .store()
                            .set_agent_message_error(outcome.message.id, SEND_FAILED)
                            .await
                    {
                        tracing::error!(%error, "a send failure could not be stored");
                    }
                }
            }
            Err(error) => {
                tracing::warn!(channel = %channel.id, %error, "a Meta channel turn failed");
            }
        }
    }
}

async fn api_base(state: &AppState) -> Result<String, StoreError> {
    let set = |text: &String| !text.trim().is_empty();
    let base = state
        .store()
        .get_setting(BASE_SETTING)
        .await?
        .and_then(|value| value.as_str().map(str::to_owned))
        .filter(set)
        .or_else(|| std::env::var(BASE_ENV).ok().filter(set))
        .unwrap_or_else(|| DEFAULT_BASE.to_owned());
    Ok(base.trim().trim_end_matches('/').to_owned())
}

/// Sends the chunks in order and stops at the first failure. The reason is safe to log.
async fn send(
    state: &AppState,
    channel: &AgentChannel,
    recipient: &str,
    text: &str,
) -> Result<(), String> {
    let credential = credential(state, channel)
        .await
        .map_err(|_| "the credential could not be read")?;
    let field = |key: &str| {
        credential
            .field(key)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("the credential has no {key}"))
    };
    let token = field("access_token")?;
    let instagram = channel.kind == AgentChannelKind::Instagram;
    let account = field(if instagram {
        "ig_user_id"
    } else {
        "phone_number_id"
    })?;
    let base = api_base(state)
        .await
        .map_err(|_| "the settings could not be read")?;
    let url = format!("{base}/{account}/messages");
    let max_bytes = if instagram {
        INSTAGRAM_BYTES
    } else {
        usize::MAX
    };
    for chunk in split(text, max_bytes) {
        let body = if instagram {
            json!({ "recipient": { "id": recipient }, "message": { "text": chunk } })
        } else {
            json!({
                "messaging_product": "whatsapp",
                "recipient_type": "individual",
                "to": recipient,
                "type": "text",
                "text": { "body": chunk },
            })
        };
        let response = state
            .http()
            .post(&url)
            .bearer_auth(token)
            .timeout(SEND_TIMEOUT)
            .json(&body)
            .send()
            .await
            // The error is not shown: it can quote the request.
            .map_err(|_| "the Graph API could not be reached")?;
        if !response.status().is_success() {
            return Err(format!("the Graph API answered {}", response.status()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_at_paragraphs_then_sentences_then_the_limit() {
        let first = "a".repeat(600);
        let second = "b".repeat(600);
        let text = format!("{first}\n\n{second}");
        assert_eq!(split(&text, usize::MAX), [first.as_str(), second.as_str()]);

        let sentence = format!("{first}. {second}");
        assert_eq!(
            split(&sentence, usize::MAX),
            [format!("{first}."), second.clone()]
        );

        let solid = "c".repeat(2_500);
        let lengths: Vec<usize> = split(&solid, usize::MAX).iter().map(|c| c.len()).collect();
        assert_eq!(lengths, [1_000, 1_000, 500]);
        assert_eq!(split(&"d".repeat(20_000), usize::MAX).len(), MAX_CHUNKS);
        assert!(split("  \n ", usize::MAX).is_empty());
    }

    #[test]
    fn splits_by_characters_and_by_bytes() {
        let text = "é".repeat(1_500);
        let chars: Vec<usize> = split(&text, usize::MAX)
            .iter()
            .map(|c| c.chars().count())
            .collect();
        assert_eq!(chars, [1_000, 500]);
        let bytes: Vec<usize> = split(&text, INSTAGRAM_BYTES)
            .iter()
            .map(|c| c.len())
            .collect();
        assert_eq!(bytes, [1_000, 1_000, 1_000]);
    }

    #[test]
    fn an_early_boundary_does_not_beat_a_later_sentence() {
        let text = format!("Hi.\n\n{}. {}", "a".repeat(800), "b".repeat(800));
        assert_eq!(split(&text, usize::MAX)[0].len(), 806);
    }
}
