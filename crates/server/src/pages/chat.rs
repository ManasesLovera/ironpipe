//! Configuration parsing and server rendering for public chat pages.

use std::collections::HashSet;
use std::fmt::Write as _;

use ironpipe_core::store::{ChatMessage, ChatRole};
use serde_json::Value;

use super::form::HONEYPOT_FIELD;
use super::html::escape;
use super::layout::Branding;

/// Most deploy origins accepted from the trigger settings.
const MAX_ORIGINS: usize = 50;

/// How visitors reach a chat page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ChatAccess {
    /// Anyone with the link.
    Public,
    /// A shared password stored in a credential.
    Password {
        /// Credential ID holding the bearer token.
        credential_id: String,
    },
}

/// A parsed chat trigger configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ChatConfig {
    /// First message shown in a new conversation.
    pub(crate) welcome_message: String,
    /// Public access or shared password.
    pub(crate) access: ChatAccess,
    /// Normalized origins allowed to embed the chat widget.
    pub(crate) allowed_origins: Vec<String>,
}

impl ChatConfig {
    /// Reads the trigger parameters, applying the descriptor defaults.
    #[must_use]
    pub(crate) fn parse(params: &Value) -> Self {
        let welcome_message = params
            .get("welcome_message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let access = match params.get("access").and_then(Value::as_str) {
            Some("password") => ChatAccess::Password {
                credential_id: params
                    .get("password_credential")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim()
                    .to_owned(),
            },
            _ => ChatAccess::Public,
        };
        let allowed_origins = params
            .get("allowed_origins")
            .and_then(Value::as_str)
            .map(parse_origins)
            .unwrap_or_default();
        Self {
            welcome_message,
            access,
            allowed_origins,
        }
    }

    /// The heading used for the chat and password pages.
    #[must_use]
    pub(crate) fn heading(&self, branding: &Branding, workflow_name: &str) -> String {
        if let Some(title) = &branding.title {
            title.clone()
        } else if !workflow_name.trim().is_empty() {
            workflow_name.trim().to_owned()
        } else {
            "Chat".to_owned()
        }
    }

    /// The CSP `frame-ancestors` value: this origin plus the allowed embed origins.
    #[must_use]
    pub(crate) fn frame_ancestors(&self) -> String {
        let mut value = String::from("'self'");
        for origin in &self.allowed_origins {
            value.push(' ');
            value.push_str(origin);
        }
        value
    }

    /// Whether `origin` may embed the chat page or call its widget endpoint.
    #[must_use]
    pub(crate) fn allows_origin(&self, origin: &str) -> bool {
        normalize_origin(origin).is_some_and(|origin| self.allowed_origins.contains(&origin))
    }
}

/// Parses a comma-separated allowed origin list, keeping valid normalized origins.
#[must_use]
pub(crate) fn parse_origins(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut origins = Vec::new();
    for part in raw.split(',') {
        if origins.len() >= MAX_ORIGINS {
            break;
        }
        let Some(origin) = normalize_origin(part) else {
            continue;
        };
        if seen.insert(origin.clone()) {
            origins.push(origin);
        }
    }
    origins
}

/// Normalizes an origin value, refusing paths, queries, and user information.
#[must_use]
pub(crate) fn normalize_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    if parsed.path() != "/" || parsed.query().is_some() || parsed.fragment().is_some() {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

/// Renders the shared-password prompt body.
#[must_use]
pub(crate) fn render_unlock(heading: &str, action: &str, error: Option<&str>) -> String {
    let mut html = String::new();
    let _ = writeln!(
        html,
        "<section class=\"card\"><h1>{}</h1>\n<p class=\"description\">Enter the shared password to start the chat.</p>",
        escape(heading)
    );
    if let Some(error) = error {
        let _ = writeln!(
            html,
            "<div class=\"alert\" role=\"alert\"><p>{}</p></div>",
            escape(error)
        );
    }
    let _ = write!(
        html,
        "<form method=\"post\" action=\"{}\">\n\
         <div class=\"field\"><label for=\"chat-password\">Password</label>\
         <input type=\"password\" id=\"chat-password\" name=\"password\" autocomplete=\"current-password\" required></div>\n\
         <div class=\"actions\"><button type=\"submit\">Continue</button></div>\n</form>\n</section>",
        escape(action)
    );
    html
}

/// Renders the chat page body, including server-side history.
#[must_use]
pub(crate) fn render_chat(
    heading: &str,
    base: &str,
    config: &ChatConfig,
    history: &[ChatMessage],
    error: Option<&str>,
) -> String {
    let mut html = String::new();
    let _ = writeln!(
        html,
        "<section id=\"chat\" class=\"card\" data-base=\"{}\">",
        escape(base)
    );
    let _ = writeln!(
        html,
        "<div class=\"chat-header\"><h1>{}</h1><button type=\"button\" id=\"chat-new\" class=\"secondary\">New conversation</button></div>",
        escape(heading)
    );
    if let Some(error) = error {
        let _ = writeln!(
            html,
            "<div id=\"chat-error\" class=\"alert\" role=\"alert\"><p>{}</p></div>",
            escape(error)
        );
    } else {
        html.push_str("<div id=\"chat-error\" class=\"alert\" role=\"alert\" hidden></div>\n");
    }
    html.push_str(
        "<div id=\"chat-messages\" class=\"messages\" role=\"log\" aria-label=\"Conversation\" tabindex=\"0\">\n",
    );
    if !config.welcome_message.trim().is_empty() {
        let _ = writeln!(
            html,
            "<div class=\"bubble assistant\"><div class=\"bubble-content\">{}</div></div>",
            escape(&config.welcome_message)
        );
    }
    for message in history {
        let class = match message.role {
            ChatRole::User => "user",
            ChatRole::Assistant => "assistant",
            ChatRole::System => continue,
        };
        let _ = writeln!(
            html,
            "<div class=\"bubble {class}\"><div class=\"bubble-content\">{}</div></div>",
            escape(&message.content)
        );
    }
    html.push_str("</div>\n");
    html.push_str(
        "<p id=\"chat-status\" class=\"sr-only\" role=\"status\" aria-live=\"polite\"></p>\n",
    );
    let _ = writeln!(
        html,
        "<form id=\"chat-form\" class=\"chat-form\" method=\"post\" action=\"{}/message\">",
        escape(base)
    );
    html.push_str("<label for=\"chat-message\">Message</label>\n");
    html.push_str(
        "<div class=\"chat-composer\"><textarea id=\"chat-message\" name=\"message\" rows=\"2\" maxlength=\"4000\" required></textarea>",
    );
    html.push_str("<button type=\"submit\" id=\"chat-send\">Send</button></div>\n");
    let _ = writeln!(
        html,
        "<div class=\"hp\" aria-hidden=\"true\"><label for=\"hp-honeypot\">Leave this empty</label><input type=\"text\" id=\"hp-honeypot\" name=\"{HONEYPOT_FIELD}\" tabindex=\"-1\" autocomplete=\"off\"></div>"
    );
    html.push_str("</form>\n</section>");
    html
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes_allowed_origins() {
        assert_eq!(
            parse_origins(
                "https://Example.com:443, http://localhost:7878/, bad, https://a.example/path"
            ),
            vec![
                "https://example.com".to_owned(),
                "http://localhost:7878".to_owned()
            ]
        );
        let config = ChatConfig {
            welcome_message: String::new(),
            access: ChatAccess::Public,
            allowed_origins: parse_origins("https://embed.example"),
        };
        assert!(config.allows_origin("https://embed.example"));
        assert!(config.allows_origin("https://embed.example:443"));
        assert!(!config.allows_origin("http://embed.example"));
        assert!(!config.allows_origin("https://evil.example"));
        assert_eq!(config.frame_ancestors(), "'self' https://embed.example");
    }
}
