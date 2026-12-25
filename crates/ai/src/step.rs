//! The `ai.generate` step.

use std::{collections::HashMap, sync::LazyLock};

use async_trait::async_trait;
use chrono::Utc;
use ironpipe_core::{
    Item, MAIN_PORT, Node, NodeContext, NodeDescriptor, NodeError, NodeGroup, NodeOutcome,
    ParamField, ParamIssue, ParamKind, PortMap, SelectOption,
    store::{ChatMessage, ChatRole},
};
use serde_json::{Map, Value, json};

use crate::{
    client::AiClient,
    error::truncate_chars,
    generate::{GenerateRequest, OutputFormat},
};

const INVALID_PARAMS: &str = "invalid_params";

static DESCRIPTOR: LazyLock<NodeDescriptor> = LazyLock::new(|| {
    NodeDescriptor {
    node_type: "ai.generate",
    version: 1,
    name: "AI",
    description: "Generate text or structured data with an AI model.",
    group: NodeGroup::Ai,
    icon: "sparkles",
    inputs: vec![MAIN_PORT],
    params: vec![
        ParamField::new("credential", "Credential", ParamKind::Credential("ai"))
            .required()
            .help("The AI credential with the base URL and optional API key."),
        ParamField::new("model", "Model", ParamKind::Text)
            .required()
            .expressions()
            .once()
            .help("The model name, such as gpt-4o-mini or llama3.2."),
        ParamField::new("system_prompt", "System prompt", ParamKind::LongText)
            .expressions()
            .help("Instructions for the model. Optional."),
        ParamField::new("message", "Message", ParamKind::LongText)
            .required()
            .expressions()
            .help("The message to send. Use {{ $json.message }} to pass input data."),
        ParamField::new("temperature", "Temperature", ParamKind::Number)
            .default_value(0.7)
            .help("Higher values give more varied replies; lower values give more predictable ones."),
        ParamField::new("max_output_tokens", "Maximum output", ParamKind::Number)
            .help("Most tokens to generate. Leave empty for the model's default."),
        ParamField::new("memory", "Use memory", ParamKind::Boolean)
            .default_value(false)
            .help("Remember earlier messages of the same session."),
        ParamField::new("memory_session", "Session key", ParamKind::Text)
            .required()
            .expressions()
            .show_when("memory", vec![Value::Bool(true)])
            .help("Messages are remembered per workflow and session key. Use {{ $json.session }} for one conversation per visitor."),
        ParamField::new("memory_limit", "Message limit", ParamKind::Number)
            .default_value(20)
            .show_when("memory", vec![Value::Bool(true)])
            .help("How many earlier messages to include."),
        ParamField::new(
            "output_format",
            "Output format",
            ParamKind::Select(vec![
                SelectOption {
                    value: "text",
                    label: "Text",
                },
                SelectOption {
                    value: "json_schema",
                    label: "JSON with schema",
                },
            ]),
        )
        .default_value("text")
        .help("Choose text or a parsed JSON value that follows a schema."),
        ParamField::new("output_schema", "Output schema", ParamKind::Json)
            .required()
            .show_when("output_format", vec![Value::from("json_schema")])
            .help("A JSON Schema the reply must match."),
    ],
    safe_to_repeat: false,
}
});

/// Adds the `ai.generate` step to the registry.
pub(crate) fn register(registry: &mut ironpipe_core::NodeRegistry) {
    registry.register(AiStep);
}

struct AiStep;

#[async_trait]
impl Node for AiStep {
    fn descriptor(&self) -> &NodeDescriptor {
        &DESCRIPTOR
    }

    fn validate(&self, params: &Value) -> Vec<ParamIssue> {
        let Some(object) = params.as_object() else {
            return Vec::new();
        };
        let mut issues = Vec::new();
        let format = match object.get("output_format") {
            None | Some(Value::Null) => "text",
            Some(Value::String(format)) => format.as_str(),
            Some(_) => {
                issues.push(ParamIssue::new(
                    "output_format",
                    "Choose Text or JSON with schema.",
                ));
                ""
            }
        };
        match format {
            "text" => {}
            "json_schema" => {
                if let Some(schema) = object.get("output_schema").filter(|value| !value.is_null())
                    && let Err(error) = jsonschema::validator_for(schema)
                {
                    issues.push(ParamIssue::new(
                        "output_schema",
                        format!(
                            "The output schema is not valid JSON Schema: {}",
                            truncate_chars(&error.to_string(), 300)
                        ),
                    ));
                }
            }
            "" => {}
            other => issues.push(ParamIssue::new(
                "output_format",
                format!("Output format {other:?} is not valid. Choose Text or JSON with schema."),
            )),
        }
        if let Some(memory) = object.get("memory")
            && !memory.is_null()
            && !memory.is_boolean()
        {
            issues.push(ParamIssue::new(
                "memory",
                "Use true or false for Use memory.",
            ));
        }
        if let Some(limit) = object.get("memory_limit")
            && !limit.is_null()
            && !limit.as_u64().is_some_and(|value| value > 0)
        {
            issues.push(ParamIssue::new(
                "memory_limit",
                "Use a whole number greater than 0 for the message limit.",
            ));
        }
        if let Some(max) = object.get("max_output_tokens")
            && !max.is_null()
            && !max
                .as_u64()
                .is_some_and(|value| value > 0 && value <= u64::from(u32::MAX))
        {
            issues.push(ParamIssue::new(
                "max_output_tokens",
                "Use a whole number greater than 0 for the maximum output.",
            ));
        }
        if let Some(temperature) = object.get("temperature")
            && !temperature.is_null()
            && !temperature.as_f64().is_some_and(f64::is_finite)
        {
            issues.push(ParamIssue::new(
                "temperature",
                "Use a number for the temperature.",
            ));
        }
        issues
    }

    fn outputs(&self, _params: &Value) -> Vec<String> {
        vec![MAIN_PORT.to_owned()]
    }

    async fn execute(
        &self,
        ctx: &dyn NodeContext,
        input: PortMap,
    ) -> Result<NodeOutcome, NodeError> {
        let items: Vec<Item> = input.into_values().flatten().collect();
        let mut output_items = Vec::with_capacity(items.len());
        let mut clients: HashMap<String, AiClient> = HashMap::new();
        for index in 0..items.len() {
            if ctx.cancelled().is_cancelled() {
                return Err(NodeError::new("cancelled", "The AI request was cancelled."));
            }
            let params = ctx.params(index).await?;
            let parsed = parse_params(&params)?;
            let client = if let Some(client) = clients.get(&parsed.credential_id) {
                client.clone()
            } else {
                let credential = ctx.credential(&parsed.credential_id).await?;
                let client = AiClient::from_credential(&credential, ctx.http().clone())?
                    .with_cancel(ctx.cancelled().clone());
                clients.insert(parsed.credential_id.clone(), client.clone());
                client
            };
            let history = if parsed.memory {
                let session = parsed.memory_session.as_deref().unwrap_or_default();
                ctx.chat_store()
                    .last_messages(ctx.run().workflow_id, session, parsed.memory_limit)
                    .await?
            } else {
                Vec::new()
            };
            let request = GenerateRequest {
                model: parsed.model.clone(),
                system: parsed.system_prompt.clone(),
                history,
                message: parsed.message.clone(),
                temperature: parsed.temperature,
                max_output_tokens: parsed.max_output_tokens,
                output: parsed.output.clone(),
            };
            let mut on_text = |text: &str| ctx.stream_text(text);
            let result = client.generate(&request, &mut on_text).await?;
            if ctx.cancelled().is_cancelled() {
                return Err(NodeError::new("cancelled", "The AI request was cancelled."));
            }
            if parsed.memory {
                let session = parsed.memory_session.as_deref().unwrap_or_default();
                let now = Utc::now();
                ctx.chat_store()
                    .append_messages(
                        ctx.run().workflow_id,
                        session,
                        vec![
                            ChatMessage {
                                role: ChatRole::User,
                                content: parsed.message.clone(),
                                created_at: now,
                            },
                            ChatMessage {
                                role: ChatRole::Assistant,
                                content: result.text.clone(),
                                created_at: now,
                            },
                        ],
                    )
                    .await?;
            }
            let mut json = Map::new();
            json.insert("text".into(), Value::String(result.text));
            if let Some(data) = result.data {
                json.insert("data".into(), data);
            }
            json.insert("model".into(), Value::String(result.model));
            json.insert(
                "finish_reason".into(),
                result.finish_reason.map_or(Value::Null, Value::String),
            );
            if let Some(usage) = result.usage.filter(|usage| !usage.is_empty()) {
                let mut usage_json = Map::new();
                if let Some(tokens) = usage.prompt_tokens {
                    usage_json.insert("prompt_tokens".into(), json!(tokens));
                }
                if let Some(tokens) = usage.completion_tokens {
                    usage_json.insert("completion_tokens".into(), json!(tokens));
                }
                if let Some(tokens) = usage.total_tokens {
                    usage_json.insert("total_tokens".into(), json!(tokens));
                }
                json.insert("usage".into(), Value::Object(usage_json));
            }
            output_items.push(Item::new(json));
        }
        let mut output = PortMap::new();
        output.insert(MAIN_PORT.to_owned(), output_items);
        Ok(NodeOutcome::Output(output))
    }
}

fn invalid(message: impl Into<String>) -> NodeError {
    NodeError::new(INVALID_PARAMS, message)
}

struct ParsedParams {
    credential_id: String,
    model: String,
    system_prompt: Option<String>,
    message: String,
    temperature: Option<f64>,
    max_output_tokens: Option<u32>,
    memory: bool,
    memory_session: Option<String>,
    memory_limit: u32,
    output: OutputFormat,
}

fn text_value(value: Option<&Value>) -> Result<Option<String>, ()> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(Value::Number(number)) => Ok(Some(number.to_string())),
        Some(Value::Bool(boolean)) => Ok(Some(boolean.to_string())),
        Some(_) => Err(()),
    }
}

fn parse_params(params: &Value) -> Result<ParsedParams, NodeError> {
    let object = params
        .as_object()
        .ok_or_else(|| invalid("The step parameters must be an object."))?;
    let credential_id = text_value(object.get("credential"))
        .map_err(|()| invalid("Choose an AI credential."))?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid("Choose an AI credential."))?;
    let model = text_value(object.get("model"))
        .map_err(|()| invalid("Use text for the model."))?
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("Enter a model."))?;
    let system_prompt = text_value(object.get("system_prompt"))
        .map_err(|()| invalid("Use text for the system prompt."))?
        .filter(|value| !value.trim().is_empty());
    let message = text_value(object.get("message"))
        .map_err(|()| invalid("Use text for the message."))?
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| invalid("Enter a message."))?;
    let temperature = match object.get("temperature") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_f64()
                .filter(|temperature| temperature.is_finite())
                .ok_or_else(|| invalid("Use a number for the temperature."))?,
        ),
    };
    let max_output_tokens = match object.get("max_output_tokens") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|tokens| u32::try_from(tokens).ok())
                .filter(|tokens| *tokens > 0)
                .ok_or_else(|| {
                    invalid("Use a whole number greater than 0 for the maximum output.")
                })?,
        ),
    };
    let memory = match object.get("memory") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(value)) => *value,
        Some(_) => return Err(invalid("Use true or false for Use memory.")),
    };
    let memory_session = text_value(object.get("memory_session"))
        .map_err(|()| invalid("Use text for the session key."))?;
    let memory_limit = match object.get("memory_limit") {
        None | Some(Value::Null) => 20,
        Some(value) => value
            .as_u64()
            .and_then(|limit| u32::try_from(limit).ok())
            .filter(|limit| *limit > 0)
            .ok_or_else(|| invalid("Use a whole number greater than 0 for the message limit."))?,
    };
    if memory
        && memory_session
            .as_deref()
            .is_none_or(|session| session.trim().is_empty())
    {
        return Err(invalid("Enter a session key or turn off memory."));
    }
    let output_format = match object.get("output_format") {
        None | Some(Value::Null) => "text".to_owned(),
        Some(Value::String(format)) => format.trim().to_owned(),
        Some(_) => return Err(invalid("Choose a valid output format.")),
    };
    let output = match output_format.as_str() {
        "text" => OutputFormat::Text,
        "json_schema" => {
            let schema = object
                .get("output_schema")
                .filter(|value| !value.is_null())
                .cloned()
                .ok_or_else(|| invalid("Enter a JSON Schema for the structured reply."))?;
            OutputFormat::JsonSchema(schema)
        }
        _ => return Err(invalid("Choose a valid output format.")),
    };
    Ok(ParsedParams {
        credential_id,
        model,
        system_prompt,
        message,
        temperature,
        max_output_tokens,
        memory,
        memory_session,
        memory_limit,
        output,
    })
}
