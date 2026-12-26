//! Support for the config API tests: a server over an in-memory store whose handle
//! the tests keep, so they can inspect and seed records directly.

use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    http::{
        HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode,
        header::{CONTENT_TYPE, ORIGIN, SET_COOKIE},
    },
};
use http_body_util::BodyExt;
use ironpipe_core::testkit::{FakeClock, MemoryStore};
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, app};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

/// A valid 32-byte encryption key for tests.
pub const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

/// A server under test.
pub struct TestApp {
    _dir: TempDir,
    pub state: AppState,
    pub store: Arc<MemoryStore>,
    pub clock: Arc<FakeClock>,
    pub config: Config,
}

impl TestApp {
    pub async fn new() -> Self {
        Self::with_overrides(ConfigOverrides::default()).await
    }

    pub async fn with_overrides(mut overrides: ConfigOverrides) -> Self {
        let dir = tempfile::tempdir().unwrap();
        if overrides.data_dir.is_none() {
            overrides.data_dir = Some(dir.path().to_path_buf());
        }
        let mut overrides = overrides;
        let config = Config::load_sources(
            std::mem::take(&mut overrides),
            &|_| None,
            &dir.path().join("ironpipe.toml"),
            false,
        )
        .unwrap();
        let clock = Arc::new(FakeClock::default());
        let store = Arc::new(MemoryStore::new());
        let state = AppState::open_with(
            config.clone(),
            OpenOptions {
                clock: Some(clock.clone()),
                env_key: Some(TEST_KEY.to_owned()),
                store: Some(store.clone()),
            },
        )
        .await
        .unwrap();
        Self {
            _dir: dir,
            state,
            store,
            clock,
            config,
        }
    }

    pub fn app(&self) -> Router {
        app(self.state.clone())
    }

    pub fn origin(&self) -> String {
        self.config
            .public_url
            .as_str()
            .trim_end_matches('/')
            .to_owned()
    }

    pub fn call(&self, method: Method, path: &str) -> Call<'_> {
        Call {
            app: self,
            method,
            path: path.to_owned(),
            body: None,
            content_type: None,
            headers: Vec::new(),
        }
    }

    pub async fn get(&self, path: &str) -> TestResponse {
        self.call(Method::GET, path).send().await
    }

    /// Signs the owner up and returns the session cookie.
    pub async fn setup(&self) -> String {
        let response = self
            .call(Method::POST, "/api/setup")
            .json(serde_json::json!({
                "full_name": "Ada Lovelace", "email": "ada@example.com", "password": "correct horse battery",
                "timezone": "UTC",
            }))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "setup failed: {}",
            response.text
        );
        response.set_cookie_cookie().expect("session cookie")
    }
}

pub struct Call<'a> {
    app: &'a TestApp,
    method: Method,
    path: String,
    body: Option<Vec<u8>>,
    content_type: Option<&'static str>,
    headers: Vec<(HeaderName, HeaderValue)>,
}

impl Call<'_> {
    pub fn json(mut self, body: Value) -> Self {
        self.body = Some(serde_json::to_vec(&body).unwrap());
        self.content_type = Some("application/json");
        self
    }

    pub fn cookie(self, cookie: &str) -> Self {
        self.header(
            HeaderName::from_static("cookie"),
            &format!("ironpipe_session={cookie}"),
        )
    }

    /// Sets the session cookie and the matching Origin header.
    pub fn session(self, cookie: &str) -> Self {
        let origin = self.app.origin();
        self.cookie(cookie).origin(&origin)
    }

    pub fn origin(self, origin: &str) -> Self {
        self.header(ORIGIN, origin)
    }

    pub fn header(mut self, name: HeaderName, value: &str) -> Self {
        self.headers
            .push((name, HeaderValue::from_str(value).unwrap()));
        self
    }

    pub async fn send(self) -> TestResponse {
        let mut builder = Request::builder().method(self.method).uri(&self.path);
        if let Some(content_type) = self.content_type {
            builder = builder.header(CONTENT_TYPE, content_type);
        }
        for (name, value) in &self.headers {
            builder = builder.header(name.clone(), value.clone());
        }
        let request = builder
            .body(self.body.map(Body::from).unwrap_or_else(Body::empty))
            .unwrap();
        let response = self
            .app
            .app()
            .oneshot(request)
            .await
            .expect("the router responds");
        TestResponse::from_axum(response).await
    }
}

pub struct TestResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub text: String,
    pub json: Value,
}

impl TestResponse {
    async fn from_axum(response: axum::response::Response) -> Self {
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body collects")
            .to_bytes();
        let text = String::from_utf8_lossy(&bytes).into_owned();
        let json = serde_json::from_str(&text).unwrap_or(Value::Null);
        Self {
            status,
            headers,
            text,
            json,
        }
    }

    pub fn error_code(&self) -> &str {
        self.json["error"]["code"].as_str().unwrap_or("")
    }

    pub fn issue_paths(&self) -> Vec<String> {
        self.json["error"]["issues"]
            .as_array()
            .map(|issues| {
                issues
                    .iter()
                    .filter_map(|issue| issue["path"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn set_cookie_cookie(&self) -> Option<String> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|cookie| {
                let pair = cookie.split(';').next()?.trim();
                let (name, value) = pair.split_once('=')?;
                if name == "ironpipe_session" && !value.is_empty() {
                    Some(value.to_owned())
                } else {
                    None
                }
            })
    }

    /// Fails with the response text when any of `secrets` appears in the response.
    pub fn assert_no_secrets(&self, secrets: &[&str], context: &str) {
        for secret in secrets {
            assert!(
                !secret.is_empty(),
                "every test secret must be non-empty ({context})"
            );
            assert!(
                !self.text.contains(secret),
                "{context}: the response leaked a secret: {}",
                self.text
            );
        }
    }
}
