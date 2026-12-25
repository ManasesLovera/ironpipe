use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use chrono::{DateTime, TimeDelta, Utc};
use ironpipe_core::{Clock, Secret, async_trait};
use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};
use tokio_util::sync::CancellationToken;
use wiremock::{
    Mock, MockServer, Request, Respond, ResponseTemplate,
    matchers::{method, path},
};

use super::*;

const TOKEN: &str = "123456:SECRET-test_token";
const BASE: &str = "http://telegram.test";

fn api(server: &MockServer) -> BotApi {
    BotApi::new(&server.uri(), Secret::new(TOKEN), reqwest::Client::new()).unwrap()
}

fn ok_updates(updates: Vec<Value>) -> Value {
    json!({ "ok": true, "result": updates })
}

fn update(id: i64) -> Value {
    json!({
        "update_id": id,
        "message": {
            "message_id": id,
            "chat": { "id": 10, "type": "private" },
            "text": "hello"
        }
    })
}

struct Scripted {
    replies: Vec<(u16, Value)>,
    index: AtomicUsize,
}

impl Scripted {
    fn new(replies: Vec<(u16, Value)>) -> Self {
        Self {
            replies,
            index: AtomicUsize::new(0),
        }
    }
}

impl Respond for Scripted {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let index = self.index.fetch_add(1, Ordering::SeqCst);
        match self.replies.get(index) {
            Some((status, body)) => ResponseTemplate::new(*status).set_body_json(body.clone()),
            None => ResponseTemplate::new(200).set_body_json(ok_updates(Vec::new())),
        }
    }
}

async fn mock_updates(server: &MockServer, replies: Vec<(u16, Value)>) {
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/getUpdates")))
        .respond_with(Scripted::new(replies))
        .mount(server)
        .await;
}

/// A clock moved by the test. Records every `sleep_until` deadline.
#[derive(Debug, Default)]
struct TestClock {
    now: Mutex<Option<DateTime<Utc>>>,
    waiters: Mutex<Vec<(DateTime<Utc>, oneshot::Sender<()>)>>,
    sleeps: Mutex<Vec<DateTime<Utc>>>,
    notify: Notify,
}

impl TestClock {
    fn new() -> Self {
        let clock = Self::default();
        *clock.now.lock().unwrap() = Some(DateTime::from_timestamp(1_767_225_600, 0).unwrap());
        clock
    }

    fn set(&self, time: DateTime<Utc>) {
        *self.now.lock().unwrap() = Some(time);
        let mut waiters = self.waiters.lock().unwrap();
        let mut keep = Vec::new();
        for (deadline, sender) in waiters.drain(..) {
            if deadline <= time {
                let _ = sender.send(());
            } else {
                keep.push((deadline, sender));
            }
        }
        *waiters = keep;
    }

    fn advance(&self, by: Duration) {
        let delta = TimeDelta::from_std(by).unwrap();
        self.set(self.now_inner() + delta);
    }

    fn now_inner(&self) -> DateTime<Utc> {
        self.now.lock().unwrap().unwrap()
    }

    async fn sleep_deadline(&self, index: usize) -> DateTime<Utc> {
        loop {
            let notified = self.notify.notified();
            if let Some(deadline) = self.sleeps.lock().unwrap().get(index).copied() {
                return deadline;
            }
            notified.await;
        }
    }

    fn sleeps(&self) -> Vec<DateTime<Utc>> {
        self.sleeps.lock().unwrap().clone()
    }
}

#[async_trait]
impl Clock for TestClock {
    fn now(&self) -> DateTime<Utc> {
        self.now_inner()
    }

    async fn sleep_until(&self, deadline: DateTime<Utc>) {
        if deadline <= self.now_inner() {
            return;
        }
        let (sender, receiver) = oneshot::channel();
        self.waiters.lock().unwrap().push((deadline, sender));
        self.sleeps.lock().unwrap().push(deadline);
        self.notify.notify_waiters();
        let _ = receiver.await;
    }
}

struct RecordingHandler {
    events: Arc<Mutex<Vec<String>>>,
    fail_next: Mutex<bool>,
    delivery: tokio::sync::mpsc::UnboundedSender<(i64, u64)>,
    delivered: AtomicUsize,
}

impl RecordingHandler {
    fn new(
        events: Arc<Mutex<Vec<String>>>,
    ) -> (Self, tokio::sync::mpsc::UnboundedReceiver<(i64, u64)>) {
        let (delivery, receiver) = tokio::sync::mpsc::unbounded_channel();
        (
            Self {
                events,
                fail_next: Mutex::new(false),
                delivery,
                delivered: AtomicUsize::new(0),
            },
            receiver,
        )
    }

    fn fail_next(&self) {
        *self.fail_next.lock().unwrap() = true;
    }
}

#[async_trait]
impl UpdateHandler for RecordingHandler {
    async fn handle(&self, update: &Value) -> Result<(), HandlerError> {
        let id = update
            .get("update_id")
            .and_then(Value::as_i64)
            .unwrap_or(-1);
        self.events.lock().unwrap().push(format!("handle:{id}"));
        if std::mem::take(&mut *self.fail_next.lock().unwrap()) {
            return Err(HandlerError::new("could not store the run"));
        }
        let count = self.delivered.fetch_add(1, Ordering::SeqCst) as u64 + 1;
        let _ = self.delivery.send((id, count));
        Ok(())
    }
}

#[derive(Default)]
struct RecordingOffsets {
    events: Arc<Mutex<Vec<String>>>,
    initial: Mutex<Option<i64>>,
    saves: AtomicUsize,
}

#[async_trait]
impl OffsetStore for RecordingOffsets {
    async fn load(&self, _credential_id: &str, _bot_id: &str) -> Result<Option<i64>, String> {
        Ok(*self.initial.lock().unwrap())
    }

    async fn save(&self, _credential_id: &str, bot_id: &str, offset: i64) -> Result<(), String> {
        self.events
            .lock()
            .unwrap()
            .push(format!("save:{bot_id}:{offset}"));
        self.saves.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn body(call: &Request) -> Value {
    serde_json::from_slice(&call.body).unwrap()
}

#[tokio::test]
async fn get_updates_sends_offset_and_reads_result() {
    let server = MockServer::start().await;
    mock_updates(&server, vec![(200, ok_updates(vec![update(7)]))]).await;
    let api = api(&server);
    let cancel = CancellationToken::new();
    let updates = api
        .get_updates(Some(5), Duration::from_secs(25), &cancel)
        .await
        .unwrap();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0]["update_id"], 7);
    let calls = server.received_requests().await.unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].url.path(), format!("/bot{TOKEN}/getUpdates"));
    let sent = body(&calls[0]);
    assert_eq!(sent["offset"], 5);
    assert_eq!(sent["timeout"], 25);
    assert_eq!(sent["allowed_updates"], json!(["message"]));
}

#[tokio::test]
async fn errors_never_include_the_token_or_request_url() {
    type ErrorCheck = fn(&TelegramError) -> bool;
    let cases: Vec<(u16, Value, ErrorCheck)> = vec![
        (
            401,
            json!({ "ok": false, "error_code": 401, "description": "Unauthorized" }),
            |error| matches!(error, TelegramError::Unauthorized),
        ),
        (
            429,
            json!({
                "ok": false,
                "error_code": 429,
                "description": "Too Many Requests: retry after 9",
                "parameters": { "retry_after": 9 }
            }),
            |error| matches!(error, TelegramError::RateLimited { retry_after: Some(wait) } if *wait == Duration::from_secs(9)),
        ),
        (
            409,
            json!({
                "ok": false,
                "error_code": 409,
                "description": "Conflict: can't use getUpdates method while webhook is active; use deleteWebhook to remove it"
            }),
            |error| matches!(error, TelegramError::WebhookActive),
        ),
        (
            409,
            json!({
                "ok": false,
                "error_code": 409,
                "description": "Conflict: terminated by other getUpdates request; make sure that only one bot instance is running"
            }),
            |error| matches!(error, TelegramError::OtherPoller),
        ),
        (
            409,
            json!({ "ok": false, "error_code": 409, "description": "Conflict: something else" }),
            |error| matches!(error, TelegramError::Conflict(message) if message.contains("something else")),
        ),
        (
            500,
            json!({ "ok": false, "error_code": 500, "description": format!("echo {TOKEN}") }),
            |error| matches!(error, TelegramError::Unavailable { status: 500 }),
        ),
        (
            200,
            json!({ "ok": false, "error_code": 400, "description": format!("bad {TOKEN}") }),
            |error| matches!(error, TelegramError::Api { status: 400, .. }),
        ),
        (
            200,
            json!({ "ok": true, "result": "not an array" }),
            |error| matches!(error, TelegramError::InvalidResponse),
        ),
        (200, json!({ "ok": true }), |error| {
            matches!(error, TelegramError::InvalidResponse)
        }),
    ];
    for (status, reply, kind) in cases {
        let server = MockServer::start().await;
        mock_updates(&server, vec![(status, reply)]).await;
        let api = api(&server);
        let error = api
            .get_updates(None, Duration::from_secs(1), &CancellationToken::new())
            .await
            .unwrap_err();
        assert!(kind(&error), "unexpected error: {error:?}");
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains(TOKEN), "token leaked: {text}");
            assert!(!text.contains("bot123456"), "url leaked: {text}");
            assert!(!text.contains(&server.uri()), "url leaked: {text}");
        }
    }
    let api = BotApi::new(BASE, Secret::new(TOKEN), reqwest::Client::new()).unwrap();
    let debug = format!("{api:?}");
    assert!(!debug.contains(TOKEN), "token leaked: {debug}");
    let redacted = api.redact(&format!(
        "failed at {BASE}/bot{TOKEN}/getUpdates with {TOKEN}"
    ));
    assert!(!redacted.contains(TOKEN));
    assert!(redacted.contains("[redacted]"));
}

#[tokio::test]
async fn unreachable_errors_are_safe() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let api = BotApi::new(
        &format!("http://127.0.0.1:{port}"),
        Secret::new(TOKEN),
        reqwest::Client::new(),
    )
    .unwrap();
    let error = api
        .get_updates(None, Duration::from_secs(1), &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(matches!(error, TelegramError::Unreachable(_)), "{error:?}");
    let text = format!("{error} {error:?}");
    assert!(!text.contains(TOKEN), "token leaked: {text}");
    assert!(!text.contains("getUpdates"), "url leaked: {text}");
}

#[test]
fn rejects_bad_configuration_without_echoing_it() {
    let http = reqwest::Client::new();
    for base in [
        "",
        "ftp://telegram.test",
        "http://user:pass@telegram.test",
        "http://telegram.test/?x=1",
        "not a url",
    ] {
        let error = BotApi::new(base, Secret::new(TOKEN), http.clone()).unwrap_err();
        assert!(matches!(error, TelegramError::InvalidConfig(_)), "{base}");
        assert!(!error.to_string().contains(TOKEN));
    }
    for token in ["", "has space", "slash/token", "new\nline"] {
        let error = BotApi::new(BASE, Secret::new(token), http.clone()).unwrap_err();
        assert!(
            matches!(error, TelegramError::InvalidConfig(_)),
            "{token:?}"
        );
        if !token.is_empty() {
            assert!(!error.to_string().contains(token), "{token:?}");
        }
    }
}

#[tokio::test]
async fn poller_saves_offset_after_handler_and_dedupes_redelivery() {
    let server = MockServer::start().await;
    mock_updates(
        &server,
        vec![
            (200, ok_updates(vec![update(10), update(10)])),
            (200, ok_updates(vec![update(10)])),
            (200, ok_updates(Vec::new())),
        ],
    )
    .await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let (handler, mut delivery) = RecordingHandler::new(Arc::clone(&events));
    let offsets = Arc::new(RecordingOffsets {
        events: Arc::clone(&events),
        initial: Mutex::new(None),
        saves: AtomicUsize::new(0),
    });
    let clock = Arc::new(TestClock::new());
    let cancel = CancellationToken::new();
    let poller = Poller::new(
        api(&server),
        "cred-1",
        Arc::new(handler),
        Arc::clone(&offsets) as Arc<dyn OffsetStore>,
        Arc::clone(&clock) as Arc<dyn Clock>,
        cancel.clone(),
    );
    let task = tokio::spawn(poller.run());
    let (id, count) = delivery.recv().await.unwrap();
    assert_eq!((id, count), (10, 1));
    let (id, count) = delivery.recv().await.unwrap();
    assert_eq!((id, count), (10, 2));
    let deadline = clock.sleep_deadline(0).await;
    assert_eq!(deadline, clock.now() + TimeDelta::milliseconds(100));
    clock.advance(Duration::from_millis(100));
    let _ = clock.sleep_deadline(1).await;
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    let events = events.lock().unwrap().clone();
    assert_eq!(events[0], "handle:10");
    assert_eq!(events[1], "save:123456:11");
    // The duplicate update with ID 10 never moves the saved position backwards.
    assert_eq!(offsets.saves.load(Ordering::SeqCst), 1, "{events:?}");
    let calls = server.received_requests().await.unwrap();
    let offsets_sent: Vec<Option<i64>> = calls
        .iter()
        .map(|call| body(call).get("offset").and_then(Value::as_i64))
        .collect();
    assert_eq!(offsets_sent[0], None);
    assert_eq!(offsets_sent[1], Some(11));
    assert_eq!(offsets_sent[2], Some(11));
}

#[tokio::test]
async fn poller_does_not_save_offset_when_handler_fails() {
    let server = MockServer::start().await;
    mock_updates(
        &server,
        vec![
            (200, ok_updates(vec![update(20)])),
            (200, ok_updates(vec![update(20)])),
            (200, ok_updates(Vec::new())),
        ],
    )
    .await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let (handler, mut delivery) = RecordingHandler::new(Arc::clone(&events));
    handler.fail_next();
    let offsets = Arc::new(RecordingOffsets {
        events: Arc::clone(&events),
        initial: Mutex::new(None),
        saves: AtomicUsize::new(0),
    });
    let clock = Arc::new(TestClock::new());
    let cancel = CancellationToken::new();
    let poller = Poller::new(
        api(&server),
        "cred-1",
        Arc::new(handler),
        offsets.clone(),
        Arc::clone(&clock) as Arc<dyn Clock>,
        cancel.clone(),
    );
    let task = tokio::spawn(poller.run());
    let deadline = clock.sleep_deadline(0).await;
    assert_eq!(deadline, clock.now() + TimeDelta::seconds(1));
    assert_eq!(offsets.saves.load(Ordering::SeqCst), 0);
    assert_eq!(events.lock().unwrap().clone(), vec!["handle:20".to_owned()]);
    clock.advance(Duration::from_secs(1));
    let (id, count) = delivery.recv().await.unwrap();
    assert_eq!((id, count), (20, 1));
    timer_wait_for(|| offsets.saves.load(Ordering::SeqCst) == 1).await;
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    let events = events.lock().unwrap().clone();
    assert_eq!(
        events,
        vec![
            "handle:20".to_owned(),
            "handle:20".to_owned(),
            "save:123456:21".to_owned()
        ]
    );
    let calls = server.received_requests().await.unwrap();
    assert!(body(&calls[0]).get("offset").is_none());
    assert!(body(&calls[1]).get("offset").is_none());
}

#[tokio::test]
async fn poller_respects_retry_after_and_backoff_grows() {
    let server = MockServer::start().await;
    mock_updates(
        &server,
        vec![
            (
                429,
                json!({
                    "ok": false,
                    "error_code": 429,
                    "description": "Too Many Requests: retry after 3",
                    "parameters": { "retry_after": 3 }
                }),
            ),
            (
                500,
                json!({ "ok": false, "error_code": 500, "description": "boom" }),
            ),
            (
                500,
                json!({ "ok": false, "error_code": 500, "description": "boom" }),
            ),
            (200, ok_updates(vec![update(30)])),
        ],
    )
    .await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let (handler, mut delivery) = RecordingHandler::new(Arc::clone(&events));
    let offsets = Arc::new(RecordingOffsets {
        events: Arc::clone(&events),
        initial: Mutex::new(Some(30)),
        saves: AtomicUsize::new(0),
    });
    let clock = Arc::new(TestClock::new());
    let cancel = CancellationToken::new();
    let poller = Poller::new(
        api(&server),
        "cred-1",
        Arc::new(handler),
        offsets.clone(),
        Arc::clone(&clock) as Arc<dyn Clock>,
        cancel.clone(),
    );
    let task = tokio::spawn(poller.run());

    let start = clock.now();
    let first = clock.sleep_deadline(0).await;
    assert_eq!(first, start + TimeDelta::seconds(3));
    let calls = server.received_requests().await.unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(body(&calls[0])["offset"], 30);
    clock.set(first);

    let second = clock.sleep_deadline(1).await;
    assert_eq!(second, first + TimeDelta::seconds(1));
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
    clock.set(second);

    let third = clock.sleep_deadline(2).await;
    assert_eq!(third, second + TimeDelta::seconds(2));
    assert_eq!(server.received_requests().await.unwrap().len(), 3);
    clock.set(third);

    let (id, _) = delivery.recv().await.unwrap();
    assert_eq!(id, 30);
    timer_wait_for(|| offsets.saves.load(Ordering::SeqCst) == 1).await;
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
    assert!(clock.sleeps().len() >= 3);
}

#[tokio::test]
async fn poller_waits_after_an_empty_answer_and_stops_when_cancelled() {
    let server = MockServer::start().await;
    mock_updates(
        &server,
        vec![
            (200, ok_updates(Vec::new())),
            (200, ok_updates(vec![update(40)])),
        ],
    )
    .await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let (handler, mut delivery) = RecordingHandler::new(Arc::clone(&events));
    let offsets = Arc::new(RecordingOffsets {
        events: Arc::clone(&events),
        initial: Mutex::new(None),
        saves: AtomicUsize::new(0),
    });
    let clock = Arc::new(TestClock::new());
    let cancel = CancellationToken::new();
    let poller = Poller::new(
        api(&server),
        "cred-1",
        Arc::new(handler),
        offsets.clone(),
        Arc::clone(&clock) as Arc<dyn Clock>,
        cancel.clone(),
    );
    let task = tokio::spawn(poller.run());
    let idle = clock.sleep_deadline(0).await;
    assert_eq!(idle, clock.now() + TimeDelta::milliseconds(100));
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
    clock.set(idle);
    let (id, _) = delivery.recv().await.unwrap();
    assert_eq!(id, 40);
    timer_wait_for(|| offsets.saves.load(Ordering::SeqCst) == 1).await;
    // Cancel while the poller is waiting between requests.
    let _ = clock.sleep_deadline(1).await;
    cancel.cancel();
    tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn poller_cancels_an_in_flight_request() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/bot{TOKEN}/getUpdates")))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
        .mount(&server)
        .await;
    let events = Arc::new(Mutex::new(Vec::new()));
    let (handler, _delivery) = RecordingHandler::new(events);
    let offsets = Arc::new(RecordingOffsets::default());
    let clock = Arc::new(TestClock::new());
    let cancel = CancellationToken::new();
    let poller = Poller::new(
        api(&server),
        "cred-1",
        Arc::new(handler),
        offsets,
        clock as Arc<dyn Clock>,
        cancel.clone(),
    );
    let task = tokio::spawn(poller.run());
    for _ in 0..10_000 {
        if !server.received_requests().await.unwrap().is_empty() {
            break;
        }
        tokio::task::yield_now().await;
    }
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("the poller stops promptly");
    result.unwrap();
}

async fn timer_wait_for(mut condition: impl FnMut() -> bool) {
    for _ in 0..10_000 {
        if condition() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("condition did not become true");
}
