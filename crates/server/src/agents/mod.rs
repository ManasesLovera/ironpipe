//! The agent services: the runtime, change notices, and what the agent routes share.

mod knowledge;
pub(crate) mod meta;
mod runner;
mod turn;
mod validate;
pub(crate) mod whatsapp_web;

use std::sync::Arc;

use ironpipe_ai::agent::AgentRuntime;
use ironpipe_core::{AgentId, AgentWorkflowRunner, Clock, CredentialResolver, store::Store};
use tokio::sync::{Mutex, broadcast};

pub(crate) use knowledge::{UploadError, add_file};
pub(crate) use runner::EngineWorkflowRunner;
pub(crate) use turn::{Turn, TurnItem};
pub(crate) use validate::{check_references, unique_slug};
pub(crate) use whatsapp_web::{
    Action as WhatsAppWebAction, Status as WhatsAppWebStatus, WhatsAppWebService,
};
pub use whatsapp_web::{
    WhatsAppWebConnection, WhatsAppWebError, WhatsAppWebEvent, WhatsAppWebFault,
    WhatsAppWebMessage, WhatsAppWebMode, WhatsAppWebTransport,
};

/// Notices kept for a subscriber that falls behind.
const CHANGE_CAPACITY: usize = 64;

/// What happened to an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentChangeKind {
    /// It was created.
    Created,
    /// Its settings changed.
    Updated,
    /// It was deleted.
    Deleted,
}

/// A notice that an agent changed, so channel and schedule services reload.
///
/// A subscriber that lags behind should reload every agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentChange {
    /// The agent.
    pub agent_id: AgentId,
    /// What happened.
    pub kind: AgentChangeKind,
}

/// Runs agent turns and announces changes. Clones share everything.
#[derive(Clone)]
pub(crate) struct AgentService {
    runtime: AgentRuntime,
    changes: broadcast::Sender<AgentChange>,
    /// Makes the knowledge limit check and the insert one step.
    uploads: Arc<Mutex<()>>,
    meta: meta::Queues,
}

impl AgentService {
    pub(crate) fn new(
        store: Arc<dyn Store>,
        credentials: Arc<dyn CredentialResolver>,
        http: reqwest::Client,
        workflows: Arc<dyn AgentWorkflowRunner>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            runtime: AgentRuntime::new(store, credentials, http, workflows, clock),
            changes: broadcast::channel(CHANGE_CAPACITY).0,
            uploads: Arc::default(),
            meta: meta::Queues::default(),
        }
    }

    /// The same service with another workflow runner.
    pub(crate) fn with_runner(
        self,
        store: Arc<dyn Store>,
        credentials: Arc<dyn CredentialResolver>,
        http: reqwest::Client,
        workflows: Arc<dyn AgentWorkflowRunner>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            runtime: AgentRuntime::new(store, credentials, http, workflows, clock),
            ..self
        }
    }

    pub(crate) fn runtime(&self) -> &AgentRuntime {
        &self.runtime
    }

    fn meta(&self) -> &meta::Queues {
        &self.meta
    }

    pub(crate) fn uploads(&self) -> &Mutex<()> {
        &self.uploads
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<AgentChange> {
        self.changes.subscribe()
    }

    pub(crate) fn notify(&self, agent_id: AgentId, kind: AgentChangeKind) {
        // No subscriber is not a failure.
        let _ = self.changes.send(AgentChange { agent_id, kind });
    }
}
