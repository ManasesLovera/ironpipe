//! Run events.
//!
//! Every run has one [`RunChannel`]. It numbers events and sends them to subscribers.
//! The engine saves state first and sends the matching event afterwards, so a client
//! that reads the store after an event sees at least the state the event describes.
//! Log lines and streamed text are the exception: they are live-only and reach the
//! store when their attempt ends.

use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicBool, Ordering},
};

use chrono::{DateTime, Utc};
use ironpipe_core::{RunEvent, RunEventKind, RunId, broadcast};

/// Events a slow subscriber may fall behind by before it loses the oldest ones.
const EVENT_BUFFER: usize = 1024;

/// The ordered event stream of one run.
#[derive(Debug)]
pub(crate) struct RunChannel {
    run_id: RunId,
    sender: broadcast::Sender<RunEvent>,
    /// Held while sending, so IDs leave in the order they were taken.
    next_id: Mutex<u64>,
    live: AtomicBool,
}

impl RunChannel {
    /// A channel without subscribers.
    pub(crate) fn new(run_id: RunId) -> Self {
        let (sender, _) = broadcast::channel(EVENT_BUFFER);
        Self {
            run_id,
            sender,
            next_id: Mutex::new(1),
            live: AtomicBool::new(false),
        }
    }

    /// Events sent after this call.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<RunEvent> {
        self.sender.subscribe()
    }

    /// Numbers and sends an event. Nobody listening is not an error.
    pub(crate) fn emit(&self, at: DateTime<Utc>, kind: RunEventKind) {
        let mut next = self.next_id.lock().unwrap_or_else(PoisonError::into_inner);
        let event = RunEvent {
            id: *next,
            run_id: self.run_id,
            at,
            kind,
        };
        *next += 1;
        // A send fails only when there are no receivers, which is fine.
        let _ = self.sender.send(event);
    }

    /// Marks whether the engine is still executing the run.
    pub(crate) fn set_live(&self, live: bool) {
        self.live.store(live, Ordering::SeqCst);
    }

    /// Whether the channel is worth keeping: the run is active or someone listens.
    pub(crate) fn in_use(&self) -> bool {
        self.live.load(Ordering::SeqCst) || self.sender.receiver_count() > 0
    }
}
