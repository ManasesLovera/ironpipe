//! Credential types and their form fields.

use serde::Serialize;

/// One field of a credential form.
///
/// Every value is stored encrypted and never returned, so the `secret` flag only
/// tells the editor whether to mask the input.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CredentialField {
    /// Key inside the credential's data object.
    pub key: &'static str,
    /// Display label.
    pub label: &'static str,
    /// Whether the editor masks the input.
    pub secret: bool,
    /// Whether a value must be supplied.
    pub required: bool,
    /// Help text shown under the input.
    pub help: Option<&'static str>,
}

/// A credential type with its form fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CredentialType {
    /// Stored type name, such as `bearer`.
    #[serde(rename = "type")]
    pub credential_type: &'static str,
    /// Display name.
    pub name: &'static str,
    /// Form fields in display order.
    pub fields: &'static [CredentialField],
    /// Whether the credential has a connection test.
    pub testable: bool,
}

const BASIC_FIELDS: &[CredentialField] = &[
    CredentialField {
        key: "username",
        label: "Username",
        secret: false,
        required: true,
        help: None,
    },
    CredentialField {
        key: "password",
        label: "Password",
        secret: true,
        required: true,
        help: None,
    },
];

const BEARER_FIELDS: &[CredentialField] = &[CredentialField {
    key: "token",
    label: "Token",
    secret: true,
    required: true,
    help: None,
}];

const HEADER_FIELDS: &[CredentialField] = &[
    CredentialField {
        key: "name",
        label: "Header name",
        secret: false,
        required: true,
        help: None,
    },
    CredentialField {
        key: "value",
        label: "Value",
        secret: true,
        required: true,
        help: None,
    },
];

const AI_FIELDS: &[CredentialField] = &[
    CredentialField {
        key: "base_url",
        label: "Base URL",
        secret: false,
        required: true,
        help: Some("For example, http://localhost:11434/v1"),
    },
    CredentialField {
        key: "api_key",
        label: "API key",
        secret: true,
        required: false,
        help: None,
    },
];

const TELEGRAM_FIELDS: &[CredentialField] = &[CredentialField {
    key: "token",
    label: "Bot token",
    secret: true,
    required: true,
    help: None,
}];

/// Every credential type, in the order forms and pickers show them.
pub(crate) const CREDENTIAL_TYPES: &[CredentialType] = &[
    CredentialType {
        credential_type: "basic",
        name: "Basic sign-in",
        fields: BASIC_FIELDS,
        testable: false,
    },
    CredentialType {
        credential_type: "bearer",
        name: "Bearer token",
        fields: BEARER_FIELDS,
        testable: false,
    },
    CredentialType {
        credential_type: "header",
        name: "Header",
        fields: HEADER_FIELDS,
        testable: false,
    },
    CredentialType {
        credential_type: "ai",
        name: "AI provider",
        fields: AI_FIELDS,
        testable: true,
    },
    CredentialType {
        credential_type: "telegram",
        name: "Telegram bot",
        fields: TELEGRAM_FIELDS,
        testable: true,
    },
];

impl CredentialType {
    /// The field with this key, if the type has it.
    pub(crate) fn field(&self, key: &str) -> Option<&'static CredentialField> {
        self.fields.iter().find(|field| field.key == key)
    }
}

/// Finds a credential type by its stored name.
pub(crate) fn find(type_name: &str) -> Option<&'static CredentialType> {
    CREDENTIAL_TYPES
        .iter()
        .find(|credential_type| credential_type.credential_type == type_name)
}

/// Lowercases the first character of a label for use inside a sentence.
pub(crate) fn lowercase_first(label: &str) -> String {
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}
