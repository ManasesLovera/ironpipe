use std::time::Duration;

use ironpipe_server::ConfigOverrides;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::support::TestApp;

#[tokio::test]
async fn serve_answers_health_and_shuts_down_gracefully() {
    let app = TestApp::new().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let shutdown = CancellationToken::new();
    let handle = tokio::spawn(ironpipe_server::run(
        app.state.clone(),
        listener,
        shutdown.clone(),
    ));

    let response = tokio::time::timeout(Duration::from_secs(5), async {
        let client = reqwest::Client::new();
        loop {
            if let Ok(response) = client.get(format!("http://{addr}/healthz")).send().await {
                break response;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the server starts answering");
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["status"], "ok");

    shutdown.cancel();
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("shutdown finishes")
        .unwrap()
        .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if TcpListener::bind(addr).await.is_ok() {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the listener is released");
}

#[tokio::test]
async fn serve_returns_when_shutdown_is_already_cancelled() {
    let app = TestApp::sqlite(ConfigOverrides::default(), None)
        .await
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let shutdown = CancellationToken::new();
    shutdown.cancel();
    tokio::time::timeout(
        Duration::from_secs(5),
        ironpipe_server::run(app.state.clone(), listener, shutdown),
    )
    .await
    .expect("run returns")
    .unwrap();
}
