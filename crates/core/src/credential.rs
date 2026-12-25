use std::{collections::BTreeMap, fmt};

use async_trait::async_trait;

use crate::{CredentialError, CredentialId};

/// A secret text value. It cannot be printed or serialized; call [`Secret::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps a secret value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Returns the value. Never log, store, or return it.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// A decrypted credential. `Debug` shows field names, never values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credential {
    /// The credential's ID.
    pub id: CredentialId,
    /// The name the owner gave it.
    pub name: String,
    /// The credential type, such as `bearer`.
    pub credential_type: String,
    /// All fields by key. Every field is treated as secret.
    pub fields: BTreeMap<String, Secret>,
}

impl Credential {
    /// The value of a field, if it is set.
    #[must_use]
    pub fn field(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(Secret::expose)
    }
}

/// Decrypts credentials. The server and the offline command line each provide one.
#[async_trait]
pub trait CredentialResolver: Send + Sync {
    /// Returns the credential with this ID (the text form of a [`CredentialId`], or a
    /// name the offline command line understands).
    async fn get(&self, id: &str) -> Result<Credential, CredentialError>;
}
