use std::{collections::BTreeMap, fmt, marker::PhantomData};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{NewRun, StoreError};
use crate::{CredentialId, WorkflowId};

/// An encrypted credential value. `Debug` shows only its length.
#[derive(Clone, PartialEq, Eq)]
pub struct EncryptedBlob {
    /// Encryption nonce.
    pub nonce: Vec<u8>,
    /// Encrypted fields.
    pub ciphertext: Vec<u8>,
}

impl fmt::Debug for EncryptedBlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EncryptedBlob({} bytes)", self.ciphertext.len())
    }
}

/// A credential without its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CredentialMeta {
    /// ID.
    pub id: CredentialId,
    /// Name.
    pub name: String,
    /// Type, such as `bearer`.
    #[serde(rename = "type")]
    pub credential_type: String,
    /// Creation time.
    pub created_at: DateTime<Utc>,
    /// Time of the last change.
    pub updated_at: DateTime<Utc>,
}

/// A stored credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCredential {
    /// Metadata.
    pub meta: CredentialMeta,
    /// Encrypted value.
    pub blob: EncryptedBlob,
}

/// Encrypted credentials. Plaintext never crosses this trait.
#[async_trait]
pub trait CredentialStore: Send + Sync {
    /// Adds a credential; [`StoreError::AlreadyExists`] for a used ID.
    async fn create_credential(&self, credential: StoredCredential) -> Result<(), StoreError>;

    /// Reads a credential.
    async fn get_credential(
        &self,
        id: CredentialId,
    ) -> Result<Option<StoredCredential>, StoreError>;

    /// All metadata, ordered by ID, which is creation order.
    async fn list_credentials(&self) -> Result<Vec<CredentialMeta>, StoreError>;

    /// Replaces a credential.
    async fn update_credential(&self, credential: StoredCredential) -> Result<(), StoreError>;

    /// Replaces many encrypted values at once, for key rotation. All or none change.
    async fn replace_blobs(
        &self,
        blobs: Vec<(CredentialId, EncryptedBlob)>,
    ) -> Result<(), StoreError>;

    /// Removes a credential.
    async fn delete_credential(&self, id: CredentialId) -> Result<(), StoreError>;
}

/// Workspace variables, available as `$vars`.
#[async_trait]
pub trait VariableStore: Send + Sync {
    /// All variables.
    async fn list_variables(&self) -> Result<BTreeMap<String, Value>, StoreError>;

    /// One variable.
    async fn get_variable(&self, key: &str) -> Result<Option<Value>, StoreError>;

    /// Creates or replaces a variable.
    async fn set_variable(&self, key: &str, value: Value) -> Result<(), StoreError>;

    /// Removes a variable.
    async fn delete_variable(&self, key: &str) -> Result<(), StoreError>;

    /// Replaces the whole set.
    async fn replace_variables(&self, variables: BTreeMap<String, Value>)
    -> Result<(), StoreError>;
}

/// Who wrote a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    /// Instructions.
    System,
    /// The visitor.
    User,
    /// The model.
    Assistant,
}

/// One message of a conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    /// Author.
    pub role: ChatRole,
    /// Text.
    pub content: String,
    /// Time.
    pub created_at: DateTime<Utc>,
}

/// Conversation memory, separated by workflow and session.
#[async_trait]
pub trait ChatStore: Send + Sync {
    /// Appends the messages together, in order.
    async fn append_messages(
        &self,
        workflow: WorkflowId,
        session: &str,
        messages: Vec<ChatMessage>,
    ) -> Result<(), StoreError>;

    /// The last `limit` messages of one session, oldest first, in append order.
    async fn last_messages(
        &self,
        workflow: WorkflowId,
        session: &str,
        limit: u32,
    ) -> Result<Vec<ChatMessage>, StoreError>;
}

/// The last fire time of each schedule trigger.
#[async_trait]
pub trait ScheduleStore: Send + Sync {
    /// The last fire time of a trigger.
    async fn last_fired(
        &self,
        workflow: WorkflowId,
        node_id: &str,
    ) -> Result<Option<DateTime<Utc>>, StoreError>;

    /// In one transaction, saves the fire time and creates the queued run. Returns
    /// `false` and does nothing if the saved time is already `fired_at` or later. With
    /// `run` as `None`, only the time is saved, for skipped runs. Errors of
    /// [`super::RunStore::create_run`] leave the time unchanged.
    async fn fire(
        &self,
        workflow: WorkflowId,
        node_id: &str,
        fired_at: DateTime<Utc>,
        run: Option<NewRun>,
    ) -> Result<bool, StoreError>;
}

/// The name and type of a setting.
#[derive(Debug)]
pub struct SettingKey<T> {
    /// Stored name.
    pub name: &'static str,
    value: PhantomData<fn() -> T>,
}

impl<T> SettingKey<T> {
    /// Declares a setting.
    #[must_use]
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            value: PhantomData,
        }
    }
}

/// Settings and small server state.
#[async_trait]
pub trait SettingsStore: Send + Sync {
    /// The stored value.
    async fn get_setting(&self, key: &str) -> Result<Option<Value>, StoreError>;

    /// Saves several settings together. `null` removes one.
    async fn set_settings(&self, values: BTreeMap<String, Value>) -> Result<(), StoreError>;
}

/// Typed access to [`SettingsStore`].
#[async_trait]
pub trait SettingsStoreExt: SettingsStore {
    /// Reads a setting; [`StoreError::Backend`] if the stored value has another type.
    async fn get_typed<T: DeserializeOwned>(
        &self,
        key: &SettingKey<T>,
    ) -> Result<Option<T>, StoreError> {
        self.get_setting(key.name)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|_| StoreError::Backend(format!("setting {} has a wrong type", key.name)))
    }

    /// Saves a setting.
    async fn set_typed<T: Serialize + Sync>(
        &self,
        key: &SettingKey<T>,
        value: &T,
    ) -> Result<(), StoreError> {
        let value =
            serde_json::to_value(value).map_err(|error| StoreError::Backend(error.to_string()))?;
        self.set_settings(BTreeMap::from([(key.name.to_owned(), value)]))
            .await
    }
}

impl<S: SettingsStore + ?Sized> SettingsStoreExt for S {}
