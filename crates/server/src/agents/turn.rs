//! A turn run in its own task, so a disconnect cancels it without losing its end.

use ironpipe_ai::agent::{AgentRuntime, TurnError, TurnEvent, TurnOutcome, TurnRequest};
use ironpipe_core::CancellationToken;
use tokio::sync::mpsc;
use tokio_util::sync::DropGuard;

/// What a running turn reports.
pub(crate) enum TurnItem {
    /// Progress. Never [`TurnEvent::Error`], which [`TurnItem::End`] carries.
    Event(TurnEvent),
    /// The last item.
    End(Box<Result<TurnOutcome, TurnError>>),
}

/// A running turn. Dropping it cancels the turn.
pub(crate) struct Turn {
    items: mpsc::UnboundedReceiver<TurnItem>,
    _cancel: DropGuard,
}

impl Turn {
    /// Starts the turn. `request.cancel` is replaced by a child of `shutdown`.
    pub(crate) fn start(
        runtime: AgentRuntime,
        mut request: TurnRequest,
        shutdown: &CancellationToken,
    ) -> Self {
        let cancel = shutdown.child_token();
        request.cancel = cancel.clone();
        let (sender, items) = mpsc::unbounded_channel();
        // Never aborted: the runtime stores the end of a cancelled turn.
        tokio::spawn(async move {
            let events = sender.clone();
            let mut sink = move |event: TurnEvent| {
                if !matches!(event, TurnEvent::Error { .. }) {
                    // The receiver is gone after a disconnect.
                    let _ = events.send(TurnItem::Event(event));
                }
            };
            let result = runtime.run_turn(request, &mut sink).await;
            let _ = sender.send(TurnItem::End(Box::new(result)));
        });
        Self {
            items,
            _cancel: cancel.drop_guard(),
        }
    }

    /// The next item, or `None` after the end.
    pub(crate) async fn next(&mut self) -> Option<TurnItem> {
        self.items.recv().await
    }
}
