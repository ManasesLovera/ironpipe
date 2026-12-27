//! WhatsApp Web channels: the transport, one task per channel, and replies.
//!
//! A supervisor keeps one actor for every `whatsapp_web` channel. The actor is the
//! only owner of the channel's connection and session files, so two clients never
//! open the same session. Message contents, QR codes, and phone numbers are never
//! logged.

use std::{
    collections::{HashMap, VecDeque},
    future::pending,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
    time::Duration,
};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_ai::agent::TurnRequest;
use ironpipe_core::{
    AgentChannelId, AgentChannelKind, AgentId, CancellationToken, store::StoreError,
};
use serde::Serialize;
use tokio::{
    sync::{broadcast, mpsc, oneshot, watch},
    task::{Id as TaskId, JoinSet},
};
use whatsapp_rust::{
    Client, Jid, Server, StoreRelease,
    prelude::{Bot, BotHandle, Event, SqliteStore},
    types::{
        events::EventHandler,
        message::{EditAttribute, MessageInfo},
    },
    wacore::proto_helpers::MessageExt as _,
    wacore_binary::jid::JidExt as _,
    waproto::whatsapp as wa,
};

use super::{AgentChange, Turn, TurnItem};
use crate::{secrets, state::AppState};

const CHANNEL_NAME: &str = "whatsapp_web";
const SESSION_FILE: &str = "session.db";
const CHUNK_CHARS: usize = 4_000;
/// Messages that may wait for one chat before new ones are dropped.
const QUEUE_LIMIT: usize = 32;
const FIRST_DELAY: TimeDelta = TimeDelta::seconds(2);
const MAX_DELAY: TimeDelta = TimeDelta::seconds(300);
const STORE_RETRY: TimeDelta = TimeDelta::seconds(1);
const SEND_TIMEOUT: Duration = Duration::from_secs(30);
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(10);

const SEND_FAILED: &str = "The reply could not be sent.";
const LOST: &str = "The connection to WhatsApp was lost. Trying again.";
const NO_CONNECTION: &str = "Could not connect to WhatsApp. Trying again.";
const QR_EXPIRED: &str = "The QR code expired. Start pairing again.";
const LOGGED_OUT: &str = "WhatsApp logged this device out. Pair it again.";

/// Whether a connection may show a new QR code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhatsAppWebMode {
    /// Use the saved session only. Fails with [`WhatsAppWebError::NotPaired`].
    Resume,
    /// Use the saved session, or show QR codes when there is none.
    Pair,
}

/// Why WhatsApp ended a session for good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhatsAppWebFault {
    /// The account is temporarily banned.
    Banned,
    /// WhatsApp no longer accepts this client version.
    Outdated,
    /// Another connection took over the session.
    Replaced,
}

impl WhatsAppWebFault {
    fn message(self) -> &'static str {
        match self {
            Self::Banned => "WhatsApp has temporarily blocked this account.",
            Self::Outdated => "This version of ironpipe is too old for WhatsApp. Update it.",
            Self::Replaced => "Another connection took over this session. Start pairing again.",
        }
    }
}

/// A received message, before the service decides whether to answer it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhatsAppWebMessage {
    /// The message ID.
    pub id: String,
    /// The chat address, without a device part, such as `15550001@s.whatsapp.net`.
    pub chat: String,
    /// Whether this account sent it.
    pub from_me: bool,
    /// The text, or `None` for other content.
    pub text: Option<String>,
}

/// What a connection reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WhatsAppWebEvent {
    /// A QR code to scan. A later one replaces it.
    Qr(String),
    /// No QR code was scanned in time.
    QrExpired,
    /// A QR code was scanned. The server may now close the connection once.
    Paired,
    /// Signed in.
    Connected {
        /// The address of this account.
        me: String,
    },
    /// A message arrived.
    Message(WhatsAppWebMessage),
    /// The device was unlinked. The session is useless now.
    LoggedOut,
    /// The session ended and must not be retried.
    Stopped(WhatsAppWebFault),
    /// The connection closed and can be retried.
    Closed,
}

/// Why a transport operation failed. It never carries library text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum WhatsAppWebError {
    /// There is no paired session to resume.
    #[error("the session is not paired")]
    NotPaired,
    /// The connection could not be started.
    #[error("the connection could not be started")]
    Connect,
    /// The request did not reach WhatsApp.
    #[error("the request failed")]
    Request,
}

/// Opens WhatsApp Web connections.
#[async_trait]
pub trait WhatsAppWebTransport: Send + Sync {
    /// Opens the session stored in the file at `session`, which exists already.
    async fn connect(
        &self,
        session: &Path,
        mode: WhatsAppWebMode,
    ) -> Result<
        (
            Arc<dyn WhatsAppWebConnection>,
            mpsc::UnboundedReceiver<WhatsAppWebEvent>,
        ),
        WhatsAppWebError,
    >;
}

/// One open connection.
#[async_trait]
pub trait WhatsAppWebConnection: Send + Sync {
    /// Sends a text message to a chat.
    async fn send_text(&self, chat: &str, text: &str) -> Result<(), WhatsAppWebError>;

    /// Unlinks this device from the account.
    async fn logout(&self) -> Result<(), WhatsAppWebError>;

    /// Disconnects. Returns after the session file is no longer in use.
    async fn close(&self);
}

/// The connection state shown to the owner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    #[default]
    Disconnected,
    Pairing,
    Connected,
}

/// The body of the status endpoint.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Status {
    pub(crate) state: State,
    qr: Option<String>,
    me: Option<String>,
    error: Option<String>,
}

impl Status {
    fn pairing(qr: Option<String>) -> Self {
        Self {
            state: State::Pairing,
            qr,
            ..Self::default()
        }
    }

    fn failed(error: &str) -> Self {
        Self {
            error: Some(error.to_owned()),
            ..Self::default()
        }
    }
}

/// What the owner asks of a channel.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Action {
    Pair,
    Logout,
}

struct Request {
    agent_id: AgentId,
    channel_id: AgentChannelId,
    action: Action,
    reply: oneshot::Sender<Status>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type Statuses = Arc<Mutex<HashMap<AgentChannelId, Status>>>;

/// The handle routes use. Clones share everything.
#[derive(Clone)]
pub(crate) struct WhatsAppWebService {
    transport: Arc<dyn WhatsAppWebTransport>,
    statuses: Statuses,
    requests: mpsc::UnboundedSender<Request>,
    /// Taken by the supervisor when the services start.
    inbox: Arc<Mutex<Option<mpsc::UnboundedReceiver<Request>>>>,
}

impl WhatsAppWebService {
    /// A service over `transport`, or over WhatsApp itself.
    pub(crate) fn new(transport: Option<Arc<dyn WhatsAppWebTransport>>) -> Self {
        let (requests, inbox) = mpsc::unbounded_channel();
        Self {
            transport: transport.unwrap_or_else(|| Arc::new(LibraryTransport)),
            statuses: Arc::default(),
            requests,
            inbox: Arc::new(Mutex::new(Some(inbox))),
        }
    }

    pub(crate) fn status(&self, channel_id: AgentChannelId) -> Status {
        lock(&self.statuses)
            .get(&channel_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Runs `action` and returns the new status, or `None` when the service cannot.
    pub(crate) async fn request(
        &self,
        agent_id: AgentId,
        channel_id: AgentChannelId,
        action: Action,
    ) -> Option<Status> {
        if lock(&self.inbox).is_some() {
            return None;
        }
        let (reply, answer) = oneshot::channel();
        self.requests
            .send(Request {
                agent_id,
                channel_id,
                action,
                reply,
            })
            .ok()?;
        answer.await.ok()
    }
}

/// Spawns the supervisor. It ends, with every channel, when `shutdown` is cancelled.
pub(crate) fn start(state: &AppState, tasks: &mut JoinSet<()>, shutdown: &CancellationToken) {
    let Some(requests) = lock(&state.whatsapp_web().inbox).take() else {
        return;
    };
    // Subscribe before the first load, so no early change is lost.
    let changes = state.subscribe_agent_changes();
    let supervisor = Supervisor {
        state: state.clone(),
        shutdown: shutdown.child_token(),
        channels: HashMap::new(),
        actors: JoinSet::new(),
        swept: false,
    };
    tasks.spawn(supervisor.run(changes, requests));
}

fn sessions_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("agents").join("whatsapp-web")
}

enum Command {
    Enable,
    Disable,
    Remove,
    Request(Action, oneshot::Sender<Status>),
}

struct Handle {
    agent_id: AgentId,
    enabled: bool,
    commands: mpsc::UnboundedSender<Command>,
}

struct Supervisor {
    state: AppState,
    shutdown: CancellationToken,
    channels: HashMap<AgentChannelId, Handle>,
    actors: JoinSet<()>,
    /// Whether session files of deleted channels were removed.
    swept: bool,
}

impl Supervisor {
    async fn run(
        mut self,
        mut changes: broadcast::Receiver<AgentChange>,
        mut requests: mpsc::UnboundedReceiver<Request>,
    ) {
        let mut synced = self.sync().await;
        loop {
            let clock = self.state.clock().clone();
            let retry = async move {
                if synced {
                    pending().await
                } else {
                    clock.sleep_until(clock.now() + STORE_RETRY).await;
                }
            };
            tokio::select! {
                biased;
                () = self.shutdown.cancelled() => break,
                // A lagged receiver is handled like any change: a sync reads all agents.
                received = changes.recv() => {
                    if matches!(received, Err(broadcast::error::RecvError::Closed)) {
                        break;
                    }
                    synced = self.sync().await;
                }
                Some(request) = requests.recv() => {
                    // The request may be newer than the last change notice.
                    synced = self.sync().await;
                    self.forward(request);
                }
                Some(ended) = self.actors.join_next() => if let Err(error) = ended {
                    tracing::error!(panicked = error.is_panic(), "a WhatsApp Web channel stopped");
                },
                () = retry => synced = self.sync().await,
            }
        }
        // Each actor sees the shutdown, closes its connection, and ends.
        self.shutdown.cancel();
        while self.actors.join_next().await.is_some() {}
    }

    fn forward(&self, request: Request) {
        if let Some(handle) = self.channels.get(&request.channel_id)
            && handle.agent_id == request.agent_id
        {
            // A closed channel drops the reply, which the route reports.
            let _ = handle
                .commands
                .send(Command::Request(request.action, request.reply));
        }
    }

    /// Matches the actors to the stored channels. Returns `false` if they could not
    /// be read, and then changes nothing.
    async fn sync(&mut self) -> bool {
        let agents = match self.state.store().list_agents().await {
            Ok(agents) => agents,
            Err(error) => {
                tracing::warn!(%error, "could not load WhatsApp Web channels; retrying");
                return false;
            }
        };
        let wanted: HashMap<AgentChannelId, (AgentId, bool)> = agents
            .iter()
            .flat_map(|agent| {
                agent
                    .channels
                    .iter()
                    .filter(|channel| channel.kind == AgentChannelKind::WhatsappWeb)
                    .map(|channel| (channel.id, (agent.id, channel.enabled)))
            })
            .collect();

        self.channels.retain(|id, handle| {
            let keep = wanted.contains_key(id);
            if !keep {
                let _ = handle.commands.send(Command::Remove);
            }
            keep
        });
        for (&channel_id, &(agent_id, enabled)) in &wanted {
            if self
                .channels
                .get(&channel_id)
                .is_none_or(|handle| handle.commands.is_closed())
            {
                let handle = self.spawn(agent_id, channel_id);
                self.channels.insert(channel_id, handle);
            }
            if let Some(handle) = self.channels.get_mut(&channel_id)
                && handle.enabled != enabled
            {
                handle.enabled = enabled;
                let _ = handle.commands.send(if enabled {
                    Command::Enable
                } else {
                    Command::Disable
                });
            }
        }
        if !self.swept {
            self.swept = true;
            sweep(&sessions_dir(&self.state.config().data_dir), &wanted).await;
        }
        true
    }

    fn spawn(&mut self, agent_id: AgentId, channel_id: AgentChannelId) -> Handle {
        let (commands, inbox) = mpsc::unbounded_channel();
        let actor = Actor {
            state: self.state.clone(),
            agent_id,
            channel_id,
            dir: sessions_dir(&self.state.config().data_dir).join(channel_id.to_string()),
            turns_cancel: self.shutdown.child_token(),
            shutdown: self.shutdown.clone(),
            enabled: false,
            mode: WhatsAppWebMode::Resume,
            connection: watch::Sender::new(None),
            events: None,
            paired: false,
            retry_at: None,
            delay: FIRST_DELAY,
            turns: JoinSet::new(),
            running: HashMap::new(),
            queues: HashMap::new(),
        };
        self.actors.spawn(actor.run(inbox));
        Handle {
            agent_id,
            enabled: false,
            commands,
        }
    }
}

/// Removes the sessions of channels that no longer exist.
async fn sweep(root: &Path, wanted: &HashMap<AgentChannelId, (AgentId, bool)>) {
    let mut entries = match tokio::fs::read_dir(root).await {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            tracing::warn!(%error, "could not list WhatsApp Web sessions");
            return;
        }
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let orphan = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<AgentChannelId>().ok())
            .is_some_and(|id| !wanted.contains_key(&id));
        if orphan {
            remove_dir(&entry.path()).await;
        }
    }
}

async fn remove_dir(dir: &Path) {
    match tokio::fs::remove_dir_all(dir).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::error!(%error, "could not remove a WhatsApp Web session"),
    }
}

/// Creates the session file and its directories, readable by the owner only.
fn prepare_session(dir: &Path) -> std::io::Result<PathBuf> {
    // `agents` and `whatsapp-web`, then the channel.
    for parent in dir
        .ancestors()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        secrets::ensure_private_dir(parent)?;
    }
    let file = dir.join(SESSION_FILE);
    secrets::create_private_file(&file)?;
    secrets::restrict_file(&file)?;
    Ok(file)
}

struct Inbound {
    chat: String,
    text: String,
}

/// The owner of one channel's connection.
struct Actor {
    state: AppState,
    agent_id: AgentId,
    channel_id: AgentChannelId,
    dir: PathBuf,
    shutdown: CancellationToken,
    enabled: bool,
    mode: WhatsAppWebMode,
    /// The open connection, which running turns send through.
    connection: watch::Sender<Option<Arc<dyn WhatsAppWebConnection>>>,
    events: Option<mpsc::UnboundedReceiver<WhatsAppWebEvent>>,
    /// A QR code was scanned and the session has not signed in yet.
    paired: bool,
    retry_at: Option<DateTime<Utc>>,
    delay: TimeDelta,
    turns_cancel: CancellationToken,
    turns: JoinSet<()>,
    /// The chat of each running turn.
    running: HashMap<TaskId, String>,
    /// Messages waiting per chat. A chat has an entry only while its turn runs.
    queues: HashMap<String, VecDeque<Inbound>>,
}

impl Actor {
    async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let shutdown = self.shutdown.clone();
        loop {
            let clock = self.state.clock().clone();
            let retry_at = self.retry_at;
            let retry = async move {
                match retry_at {
                    Some(deadline) => clock.sleep_until(deadline).await,
                    None => pending().await,
                }
            };
            let events = &mut self.events;
            let event = async move {
                match events {
                    Some(events) => events.recv().await,
                    None => pending().await,
                }
            };
            tokio::select! {
                biased;
                () = shutdown.cancelled() => break,
                command = commands.recv() => match command {
                    Some(Command::Enable) => self.enable().await,
                    Some(Command::Disable) => self.disable().await,
                    Some(Command::Request(action, reply)) => {
                        match action {
                            Action::Pair => self.pair().await,
                            Action::Logout => self.logout().await,
                        }
                        // The caller may have gone away.
                        let _ = reply.send(self.status());
                    }
                    Some(Command::Remove) => {
                        self.stop().await;
                        remove_dir(&self.dir).await;
                        lock(&self.state.whatsapp_web().statuses).remove(&self.channel_id);
                        return;
                    }
                    None => break,
                },
                Some(ended) = self.turns.join_next_with_id() => self.finished(ended),
                // A closed event channel is a closed connection.
                event = event => self.event(event.unwrap_or(WhatsAppWebEvent::Closed)).await,
                () = retry => self.connect().await,
            }
        }
        // Shutdown cancels the turns; wait so that each one stores how it ended.
        self.stop().await;
    }

    fn status(&self) -> Status {
        self.state.whatsapp_web().status(self.channel_id)
    }

    fn set_status(&self, status: Status) {
        let previous = lock(&self.state.whatsapp_web().statuses)
            .insert(self.channel_id, status.clone())
            .unwrap_or_default();
        if previous.state != status.state {
            tracing::info!(
                channel = %self.channel_id,
                state = ?status.state,
                "WhatsApp Web connection changed"
            );
        }
    }

    fn has_session(&self) -> bool {
        self.dir.join(SESSION_FILE).is_file()
    }

    async fn enable(&mut self) {
        self.enabled = true;
        if self.has_session() {
            self.mode = WhatsAppWebMode::Resume;
            self.connect().await;
        }
    }

    async fn disable(&mut self) {
        self.enabled = false;
        self.stop().await;
        self.set_status(Status::default());
    }

    async fn pair(&mut self) {
        if !self.enabled || self.status().state == State::Connected {
            return;
        }
        self.close().await;
        self.delay = FIRST_DELAY;
        self.mode = WhatsAppWebMode::Pair;
        self.set_status(Status::pairing(None));
        self.connect().await;
    }

    async fn logout(&mut self) {
        let connection = self.connection.borrow().clone();
        if let Some(connection) = connection
            && self.status().state == State::Connected
            && !matches!(
                tokio::time::timeout(LOGOUT_TIMEOUT, connection.logout()).await,
                Ok(Ok(()))
            )
        {
            tracing::warn!(
                channel = %self.channel_id,
                "WhatsApp did not confirm the logout; removing the session anyway"
            );
        }
        self.stop().await;
        remove_dir(&self.dir).await;
        self.set_status(Status::default());
    }

    /// Cancels the turns, closes the connection, and forgets retries.
    async fn stop(&mut self) {
        self.turns_cancel.cancel();
        self.queues.clear();
        while self.turns.join_next().await.is_some() {}
        self.running.clear();
        self.turns_cancel = self.shutdown.child_token();
        self.close().await;
        self.delay = FIRST_DELAY;
    }

    async fn close(&mut self) {
        self.retry_at = None;
        self.paired = false;
        self.events = None;
        if let Some(connection) = self.connection.send_replace(None)
            && tokio::time::timeout(CLOSE_TIMEOUT * 3, connection.close())
                .await
                .is_err()
        {
            tracing::warn!(channel = %self.channel_id, "a WhatsApp Web connection did not close");
        }
    }

    async fn connect(&mut self) {
        self.retry_at = None;
        if self.mode == WhatsAppWebMode::Pair {
            self.set_status(Status::pairing(None));
        }
        let session = match prepare_session(&self.dir) {
            Ok(session) => session,
            Err(error) => {
                tracing::error!(channel = %self.channel_id, %error, "could not create a session file");
                self.retry("Could not save the session. Trying again.");
                return;
            }
        };
        let transport = Arc::clone(&self.state.whatsapp_web().transport);
        let connected = tokio::select! {
            () = self.shutdown.cancelled() => return,
            connected = transport.connect(&session, self.mode) => connected,
        };
        match connected {
            Ok((connection, events)) => {
                self.connection.send_replace(Some(connection));
                self.events = Some(events);
            }
            Err(WhatsAppWebError::NotPaired) => {
                remove_dir(&self.dir).await;
                self.set_status(Status::default());
            }
            Err(error) => {
                tracing::warn!(channel = %self.channel_id, %error, "could not connect to WhatsApp");
                self.retry(NO_CONNECTION);
            }
        }
    }

    /// Connects again later, waiting twice as long each time.
    fn retry(&mut self, reason: &str) {
        self.retry_at = Some(self.state.clock().now() + self.delay);
        self.delay = (self.delay * 2).min(MAX_DELAY);
        self.set_status(Status::failed(reason));
    }

    async fn event(&mut self, event: WhatsAppWebEvent) {
        match event {
            WhatsAppWebEvent::Qr(code) => self.set_status(Status::pairing(Some(code))),
            WhatsAppWebEvent::QrExpired => {
                self.close().await;
                self.set_status(Status::failed(QR_EXPIRED));
            }
            WhatsAppWebEvent::Paired => {
                self.paired = true;
                self.mode = WhatsAppWebMode::Resume;
                self.set_status(Status::pairing(None));
            }
            WhatsAppWebEvent::Connected { me } => {
                self.paired = false;
                self.mode = WhatsAppWebMode::Resume;
                self.delay = FIRST_DELAY;
                self.set_status(Status {
                    state: State::Connected,
                    me: Some(me),
                    ..Status::default()
                });
            }
            WhatsAppWebEvent::Message(message) => self.receive(message).await,
            WhatsAppWebEvent::LoggedOut => {
                self.stop().await;
                remove_dir(&self.dir).await;
                self.set_status(Status::failed(LOGGED_OUT));
            }
            WhatsAppWebEvent::Stopped(fault) => {
                self.close().await;
                self.set_status(Status::failed(fault.message()));
            }
            WhatsAppWebEvent::Closed => {
                // WhatsApp closes the first connection after a scan.
                let just_paired = self.paired;
                self.close().await;
                if just_paired {
                    self.connect().await;
                } else {
                    self.retry(LOST);
                }
            }
        }
    }

    /// Queues a direct text message from someone else.
    async fn receive(&mut self, message: WhatsAppWebMessage) {
        let WhatsAppWebMessage {
            id,
            chat,
            from_me,
            text,
        } = message;
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        if from_me || id.is_empty() || !is_direct_chat(&chat) {
            return;
        }
        let now = self.state.clock().now();
        match self
            .state
            .store()
            .record_channel_event(self.channel_id, &format!("{chat}:{id}"), now)
            .await
        {
            Ok(true) => {}
            Ok(false) => return,
            // The channel was deleted a moment ago.
            Err(StoreError::NotFound { .. }) => return,
            Err(error) => {
                tracing::error!(channel = %self.channel_id, %error, "could not record a message");
                return;
            }
        }
        let message = Inbound { chat, text };
        match self.queues.get_mut(&message.chat) {
            Some(queue) if queue.len() >= QUEUE_LIMIT => {
                tracing::warn!(channel = %self.channel_id, "dropped a message: the chat is busy");
            }
            Some(queue) => queue.push_back(message),
            None => {
                self.queues.insert(message.chat.clone(), VecDeque::new());
                self.start_turn(message);
            }
        }
    }

    fn start_turn(&mut self, message: Inbound) {
        let chat = message.chat.clone();
        let task = self.turns.spawn(deliver(
            self.state.clone(),
            self.connection.subscribe(),
            self.agent_id,
            self.channel_id,
            message,
            self.turns_cancel.clone(),
        ));
        self.running.insert(task.id(), chat);
    }

    fn finished(&mut self, ended: Result<(TaskId, ()), tokio::task::JoinError>) {
        let id = match ended {
            Ok((id, ())) => id,
            Err(error) => {
                tracing::error!(panicked = error.is_panic(), "a WhatsApp Web turn stopped");
                error.id()
            }
        };
        let Some(chat) = self.running.remove(&id) else {
            return;
        };
        match self.queues.get_mut(&chat).and_then(VecDeque::pop_front) {
            Some(next) => self.start_turn(next),
            None => {
                self.queues.remove(&chat);
            }
        }
    }
}

/// Whether the address is a one-to-one chat with a person.
fn is_direct_chat(chat: &str) -> bool {
    chat.split_once('@').is_some_and(|(user, server)| {
        !user.is_empty() && user != "0" && matches!(server, "s.whatsapp.net" | "lid")
    })
}

/// Runs the turn of one message and sends the reply.
async fn deliver(
    state: AppState,
    connection: watch::Receiver<Option<Arc<dyn WhatsAppWebConnection>>>,
    agent_id: AgentId,
    channel_id: AgentChannelId,
    message: Inbound,
    cancel: CancellationToken,
) {
    if cancel.is_cancelled() {
        return;
    }
    // Read now, so that a change made while the message waited applies.
    let agent = match state.store().get_agent(agent_id).await {
        Ok(Some(agent)) => agent,
        Ok(None) => return,
        Err(error) => {
            tracing::error!(%error, "a WhatsApp Web turn could not read its agent");
            return;
        }
    };
    if !agent
        .channels
        .iter()
        .any(|channel| channel.id == channel_id && channel.enabled)
    {
        return;
    }
    let chat = message.chat;
    let request = TurnRequest {
        agent,
        channel: CHANNEL_NAME.to_owned(),
        session_key: format!("waweb:{chat}"),
        external_user: Some(chat.clone()),
        input: message.text,
        history: None,
        extra_instructions: None,
        // Replaced by the turn.
        cancel: CancellationToken::new(),
    };
    let mut turn = Turn::start(state.agents().runtime().clone(), request, &cancel);
    while let Some(item) = turn.next().await {
        let TurnItem::End(result) = item else {
            continue;
        };
        let outcome = match *result {
            Ok(outcome) => outcome,
            Err(error) => {
                tracing::warn!(channel = %channel_id, %error, "a WhatsApp Web turn failed");
                continue;
            }
        };
        if cancel.is_cancelled() {
            continue;
        }
        let sent = tokio::select! {
            () = cancel.cancelled() => Err("the channel stopped"),
            sent = send(&connection, &chat, &outcome.text) => sent,
        };
        if let Err(reason) = sent {
            tracing::warn!(channel = %channel_id, %reason, "a reply could not be sent");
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
}

/// Sends the chunks in order and stops at the first failure. The reason is safe to log.
async fn send(
    connection: &watch::Receiver<Option<Arc<dyn WhatsAppWebConnection>>>,
    chat: &str,
    text: &str,
) -> Result<(), &'static str> {
    for chunk in split(text) {
        // Read for every chunk, so that a reply survives a reconnect.
        let current = connection.borrow().clone();
        let current = current.ok_or("there is no connection")?;
        match tokio::time::timeout(SEND_TIMEOUT, current.send_text(chat, chunk)).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) => return Err("WhatsApp did not accept the message"),
            Err(_) => return Err("sending took too long"),
        }
    }
    Ok(())
}

/// Where to cut a text that is over the limit of one message. These are the
/// boundary rules of the Meta channels.
fn cut(text: &str) -> usize {
    let Some((end, _)) = text.char_indices().nth(CHUNK_CHARS) else {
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

fn split(text: &str) -> impl Iterator<Item = &str> {
    let mut rest = text.trim();
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let at = cut(rest);
        let chunk = rest[..at].trim_end();
        rest = rest[at..].trim_start();
        Some(chunk)
    })
}

/// The transport over the `whatsapp-rust` library.
struct LibraryTransport;

struct LibraryConnection {
    /// `None` once closed. The client keeps the session file open.
    client: Mutex<Option<Arc<Client>>>,
    released: StoreRelease,
    /// Owns the running bot; aborting it drops the bot.
    watcher: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl LibraryConnection {
    fn client(&self) -> Result<Arc<Client>, WhatsAppWebError> {
        lock(&self.client).clone().ok_or(WhatsAppWebError::Request)
    }
}

#[async_trait]
impl WhatsAppWebConnection for LibraryConnection {
    async fn send_text(&self, chat: &str, text: &str) -> Result<(), WhatsAppWebError> {
        let to: Jid = chat.parse().map_err(|_| WhatsAppWebError::Request)?;
        self.client()?
            .send_text(to, text)
            .await
            .map(|_| ())
            .map_err(|_| WhatsAppWebError::Request)
    }

    async fn logout(&self) -> Result<(), WhatsAppWebError> {
        use whatsapp_rust::prelude::DeregistrationOutcome;
        match self.client()?.logout().await.deregistration {
            DeregistrationOutcome::Confirmed => Ok(()),
            _ => Err(WhatsAppWebError::Request),
        }
    }

    async fn close(&self) {
        let Some(client) = lock(&self.client).take() else {
            return;
        };
        if tokio::time::timeout(CLOSE_TIMEOUT, client.shutdown())
            .await
            .is_err()
        {
            tracing::warn!("a WhatsApp Web client did not shut down in time");
        }
        drop(client);
        let watcher = lock(&self.watcher).take();
        if let Some(mut watcher) = watcher
            && tokio::time::timeout(CLOSE_TIMEOUT, &mut watcher)
                .await
                .is_err()
        {
            watcher.abort();
        }
        if tokio::time::timeout(CLOSE_TIMEOUT, self.released.wait())
            .await
            .is_err()
        {
            tracing::warn!("a WhatsApp Web session file is still in use");
        }
    }
}

#[async_trait]
impl WhatsAppWebTransport for LibraryTransport {
    async fn connect(
        &self,
        session: &Path,
        mode: WhatsAppWebMode,
    ) -> Result<
        (
            Arc<dyn WhatsAppWebConnection>,
            mpsc::UnboundedReceiver<WhatsAppWebEvent>,
        ),
        WhatsAppWebError,
    > {
        let path = session.to_str().ok_or(WhatsAppWebError::Connect)?;
        let store = SqliteStore::open(path)
            .await
            .map_err(|_| WhatsAppWebError::Connect)?;
        let (sender, events) = mpsc::unbounded_channel();
        let closed = sender.clone();
        let observed: Arc<OnceLock<Weak<Client>>> = Arc::default();
        let builder = Bot::builder().with_backend(store);
        let mut options = builder.client_options().clone();
        // Old messages are never answered.
        options.skip_history_sync = true;
        let bot = builder
            .with_client_options(options)
            // Not a builder callback: those are cancelled when the run ends, which
            // could lose the event that says why it ended.
            .with_event_handler(Forward {
                events: sender,
                client: Arc::clone(&observed),
            })
            .build()
            .await
            .map_err(|_| WhatsAppWebError::Connect)?;
        let client = bot.client();
        // Weak, so that the handler does not keep its own client alive.
        let _ = observed.set(Arc::downgrade(&client));
        let released = client.store_release();
        if mode == WhatsAppWebMode::Resume && client.pn().is_none() {
            drop((bot, client));
            // The service removes the files next.
            let _ = tokio::time::timeout(CLOSE_TIMEOUT, released.wait()).await;
            return Err(WhatsAppWebError::NotPaired);
        }
        // The service decides when to reconnect.
        client.set_auto_reconnect(false);
        let handle: BotHandle = bot.spawn();
        // A failed dial ends the run without any event.
        let watcher = tokio::spawn(async move {
            handle.await;
            // Nobody listens after a close.
            let _ = closed.send(WhatsAppWebEvent::Closed);
        });
        let connection = LibraryConnection {
            client: Mutex::new(Some(client)),
            released,
            watcher: Mutex::new(Some(watcher)),
        };
        Ok((Arc::new(connection), events))
    }
}

/// Passes library events on, in the order the client reports them.
struct Forward {
    events: mpsc::UnboundedSender<WhatsAppWebEvent>,
    client: Arc<OnceLock<Weak<Client>>>,
}

impl EventHandler for Forward {
    fn handle_event(&self, event: Arc<Event>) {
        let item = match &*event {
            Event::PairingQrCode(qr) => WhatsAppWebEvent::Qr(qr.code.clone()),
            Event::PairingQrCodesExhausted(_) => WhatsAppWebEvent::QrExpired,
            Event::PairSuccess(_) => WhatsAppWebEvent::Paired,
            Event::Connected(_) => WhatsAppWebEvent::Connected {
                me: self
                    .client
                    .get()
                    .and_then(Weak::upgrade)
                    .and_then(|client| client.pn())
                    .map(|jid| jid.to_non_ad_string())
                    .unwrap_or_default(),
            },
            Event::Messages(_) => {
                for inbound in event.messages() {
                    if let Some(message) = convert(&inbound.info, &inbound.message) {
                        // Nobody listens after a close.
                        let _ = self.events.send(WhatsAppWebEvent::Message(message));
                    }
                }
                return;
            }
            Event::LoggedOut(_) => WhatsAppWebEvent::LoggedOut,
            Event::TemporaryBan(_) => WhatsAppWebEvent::Stopped(WhatsAppWebFault::Banned),
            Event::ClientOutdated(_) => WhatsAppWebEvent::Stopped(WhatsAppWebFault::Outdated),
            Event::StreamReplaced(_) => WhatsAppWebEvent::Stopped(WhatsAppWebFault::Replaced),
            Event::Disconnected(_) => WhatsAppWebEvent::Closed,
            _ => return,
        };
        let _ = self.events.send(item);
    }
}

/// A received message, or `None` for stanzas that are never a chat message: status
/// updates, groups, broadcasts, newsletters, bots, and edits.
fn convert(info: &MessageInfo, message: &wa::Message) -> Option<WhatsAppWebMessage> {
    let chat = &info.source.chat;
    if info.is_status_stanza
        || info.source.is_group
        || !matches!(chat.server, Server::Pn | Server::Lid)
        || chat.is_bot()
        || info.edit != EditAttribute::Empty
    {
        return None;
    }
    Some(WhatsAppWebMessage {
        id: info.id.to_string(),
        chat: chat.to_non_ad_string(),
        from_me: info.source.is_from_me,
        text: message.text_content().map(str::to_owned),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(chat: &str) -> MessageInfo {
        let mut info = MessageInfo::default();
        info.source.chat = chat.parse().unwrap();
        info.id = "ABC".into();
        info
    }

    fn text(body: &str) -> wa::Message {
        let mut message = wa::Message::default();
        message.conversation = Some(body.to_owned());
        message
    }

    #[test]
    fn converts_direct_text_without_the_device_part() {
        let converted = convert(&info("15550001:3@s.whatsapp.net"), &text("hi"));
        assert_eq!(
            converted,
            Some(WhatsAppWebMessage {
                id: "ABC".into(),
                chat: "15550001@s.whatsapp.net".into(),
                from_me: false,
                text: Some("hi".into()),
            })
        );
        let other = convert(&info("99@lid"), &wa::Message::default()).unwrap();
        assert_eq!(other.text, None);
    }

    #[test]
    fn drops_everything_that_is_not_a_direct_chat_message() {
        for chat in [
            "123-456@g.us",
            "status@broadcast",
            "123@broadcast",
            "123@newsletter",
        ] {
            assert_eq!(convert(&info(chat), &text("hi")), None, "{chat}");
        }
        let mut edited = info("1@s.whatsapp.net");
        edited.edit = EditAttribute::MessageEdit;
        assert_eq!(convert(&edited, &text("hi")), None);
        let mut status = info("1@s.whatsapp.net");
        status.is_status_stanza = true;
        assert_eq!(convert(&status, &text("hi")), None);
    }

    #[test]
    fn splits_at_the_same_boundaries_as_meta_without_a_chunk_cap() {
        let first = "a".repeat(2_500);
        let second = "b".repeat(2_500);
        let paragraphs = format!("{first}\n\n{second}");
        assert_eq!(
            split(&paragraphs).collect::<Vec<_>>(),
            [first.as_str(), second.as_str()]
        );
        let sentences = format!("{first}. {second}");
        assert_eq!(
            split(&sentences).collect::<Vec<_>>(),
            [format!("{first}."), second.clone()]
        );
        let solid = "é".repeat(9_000);
        let lengths: Vec<usize> = split(&solid).map(|c| c.chars().count()).collect();
        assert_eq!(lengths, [4_000, 4_000, 1_000]);
        assert_eq!(split(&"c".repeat(80_000)).count(), 20);
        assert_eq!(split(" \n ").count(), 0);
    }

    /// Uses the real library, which does not dial before the bot runs.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_library_does_not_resume_an_unpaired_session_and_keeps_it_private() {
        let data = tempfile::tempdir().unwrap();
        let dir = sessions_dir(data.path()).join("channel");
        let session = prepare_session(&dir).unwrap();

        let resumed = LibraryTransport
            .connect(&session, WhatsAppWebMode::Resume)
            .await;

        assert!(matches!(resumed, Err(WhatsAppWebError::NotPaired)));
        assert!(std::fs::metadata(&session).unwrap().len() > 0);
        #[cfg(unix)]
        for entry in std::fs::read_dir(&dir).unwrap() {
            use std::os::unix::fs::PermissionsExt as _;
            let entry = entry.unwrap();
            let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{:?}", entry.file_name());
        }
    }

    #[test]
    fn only_people_are_direct_chats() {
        assert!(is_direct_chat("1@s.whatsapp.net"));
        assert!(is_direct_chat("1@lid"));
        for chat in [
            "1@g.us",
            "status@broadcast",
            "1@newsletter",
            "0@s.whatsapp.net",
            "@lid",
            "1",
        ] {
            assert!(!is_direct_chat(chat), "{chat}");
        }
    }
}
