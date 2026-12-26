use std::path::{Path, PathBuf};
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
use ironpipe_server::{AppState, Config, ConfigOverrides, OpenOptions, StartupError, app};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

pub const TEST_KEY: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

pub struct TestApp {
    _dir: TempDir,
    pub state: AppState,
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
        let config = config_from(dir.path(), overrides);
        let clock = Arc::new(FakeClock::default());
        let store = Arc::new(MemoryStore::new());
        let state = AppState::open_with(
            config.clone(),
            OpenOptions {
                clock: Some(clock.clone()),
                env_key: Some(TEST_KEY.to_owned()),
                store: Some(store),
            },
        )
        .await
        .unwrap();
        Self {
            _dir: dir,
            state,
            clock,
            config,
        }
    }

    pub async fn sqlite(
        mut overrides: ConfigOverrides,
        env_key: Option<&str>,
    ) -> Result<Self, StartupError> {
        let dir = tempfile::tempdir().unwrap();
        if overrides.data_dir.is_none() {
            overrides.data_dir = Some(dir.path().to_path_buf());
        }
        let config = config_from(dir.path(), overrides);
        let clock = Arc::new(FakeClock::default());
        let state = AppState::open_with(
            config.clone(),
            OpenOptions {
                clock: Some(clock.clone()),
                env_key: env_key.map(str::to_owned),
                store: None,
            },
        )
        .await?;
        Ok(Self {
            _dir: dir,
            state,
            clock,
            config,
        })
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

    /// Logs in and returns the session cookie.
    pub async fn login(&self, password: &str) -> String {
        let response = self
            .call(Method::POST, "/api/login")
            .json(serde_json::json!({ "password": password }))
            .send()
            .await;
        assert_eq!(
            response.status,
            StatusCode::OK,
            "login failed: {}",
            response.text
        );
        response.set_cookie_cookie().expect("session cookie")
    }
}

pub fn config_from(dir: &Path, mut overrides: ConfigOverrides) -> Config {
    if overrides.data_dir.is_none() {
        overrides.data_dir = Some(dir.to_path_buf());
    }
    let missing = dir.join("ironpipe.toml");
    Config::load_sources(overrides, &|_| None, &missing, false).unwrap()
}

pub fn expect_file_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt as _;
    let actual = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(actual, mode, "mode of {}", path.display());
}

pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ironpipe.db")
}

pub fn key_path(data_dir: &Path) -> PathBuf {
    data_dir.join("key")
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

    pub fn raw_body(mut self, body: impl Into<Vec<u8>>, content_type: &'static str) -> Self {
        self.body = Some(body.into());
        self.content_type = Some(content_type);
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

    pub fn bearer(self, token: &str) -> Self {
        self.header(
            HeaderName::from_static("authorization"),
            &format!("Bearer {token}"),
        )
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

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn raw_set_cookies(&self) -> Vec<String> {
        self.headers
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .map(str::to_owned)
            .collect()
    }

    /// The `name=value` part of the session cookie set by the response.
    pub fn set_cookie_cookie(&self) -> Option<String> {
        self.raw_set_cookies().into_iter().find_map(|cookie| {
            let pair = cookie.split(';').next()?.trim();
            let (name, value) = pair.split_once('=')?;
            if name == "ironpipe_session" && !value.is_empty() {
                Some(value.to_owned())
            } else {
                None
            }
        })
    }
}
