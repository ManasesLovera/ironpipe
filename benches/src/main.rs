//! Small end-to-end benchmark check for the ironpipe binary.
//!
//! It starts `target/release/ironpipe` on a temporary data directory and measures
//! startup, idle memory, a webhook with a JavaScript step, a 1,000-item run, and
//! the binary size. The limits are deliberately loose, calibrated for a shared
//! machine with slow storage, so that only large slowdowns fail the check. The
//! stricter product targets live in `docs/performance.md`.
//!
//! Run with:
//!
//! ```bash
//! cargo run --release --manifest-path benches/Cargo.toml
//! ```

use std::error::Error;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const PASSWORD: &str = "correct horse battery";
const STARTUP_LIMIT_MS: f64 = 1500.0;
const IDLE_RSS_LIMIT_MIB: f64 = 120.0;
const WEBHOOK_MEDIAN_LIMIT_MS: f64 = 500.0;
const ITEMS_1000_LIMIT_MS: f64 = 10_000.0;
const BINARY_LIMIT_MIB: f64 = 60.0;

struct Response {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

fn repo_root() -> Result<PathBuf> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "benches has no parent directory".into())
}

fn binary_path(root: &Path) -> PathBuf {
    match std::env::var_os("IRONPIPE_BIN") {
        Some(path) => PathBuf::from(path),
        None => root.join("target/release/ironpipe"),
    }
}

fn workspace_cache() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(".cache/ironpipe-orch")
}

fn free_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

fn decode_chunked(raw: &str) -> Result<String> {
    let mut out = String::new();
    let mut rest = raw;
    loop {
        let (size_line, after) = rest
            .split_once("\r\n")
            .ok_or("malformed chunked response")?;
        let size = usize::from_str_radix(size_line.trim(), 16)?;
        if size == 0 {
            return Ok(out);
        }
        if after.len() < size + 2 {
            return Err("truncated chunked response".into());
        }
        out.push_str(&after[..size]);
        rest = &after[size + 2..];
    }
}

fn request(
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    cookie: Option<&str>,
    origin: bool,
) -> Result<Response> {
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse()?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(10))?;
    stream.set_read_timeout(Some(Duration::from_secs(60)))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nAccept-Encoding: identity\r\n"
    );
    if let Some(cookie) = cookie {
        head.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if origin {
        head.push_str(&format!("Origin: http://127.0.0.1:{port}\r\n"));
    }
    if let Some(body) = body {
        head.push_str("Content-Type: application/json\r\n");
        head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if let Some(body) = body {
        stream.write_all(body.as_bytes())?;
    }
    stream.flush()?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or("HTTP response has no header separator")?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or("HTTP response has no status line")?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .ok_or("HTTP status line is malformed")?
        .parse::<u16>()?;
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let chunked = headers
        .iter()
        .any(|(name, value)| name == "transfer-encoding" && value.contains("chunked"));
    let body = if chunked {
        decode_chunked(body)?
    } else {
        body.to_owned()
    };
    Ok(Response {
        status,
        headers,
        body,
    })
}

fn session_cookie(response: &Response) -> Option<String> {
    response.headers.iter().find_map(|(name, value)| {
        if name != "set-cookie" {
            return None;
        }
        let pair = value.split(';').next()?.trim();
        pair.starts_with("ironpipe_session=")
            .then(|| pair.to_owned())
    })
}

struct TempRoot(PathBuf);

impl TempRoot {
    fn new() -> Result<Self> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let dir = workspace_cache().join(format!("32-bench-check-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Server {
    child: Option<Child>,
    port: u16,
}

impl Server {
    fn spawn(binary: &Path, root: &Path, label: &str) -> Result<(Self, f64)> {
        let dir = root.join(label);
        let data = dir.join("data");
        fs::create_dir_all(&data)?;
        let log_path = dir.join("server.log");
        let log_out = File::create(&log_path)?;
        let log_err = log_out.try_clone()?;
        let port = free_port()?;
        let started = Instant::now();
        let child = Command::new(binary)
            .args([
                "serve",
                "--data-dir",
                data.to_str().ok_or("data path is not UTF-8")?,
                "--listen",
                &format!("127.0.0.1:{port}"),
                "--public-url",
                &format!("http://127.0.0.1:{port}"),
            ])
            .current_dir(&dir)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_out))
            .stderr(Stdio::from(log_err))
            .spawn()?;
        let mut server = Self {
            child: Some(child),
            port,
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let exited = server
                .child
                .as_mut()
                .ok_or("server child was already stopped")?
                .try_wait()?;
            if let Some(status) = exited {
                let log = fs::read_to_string(&log_path).unwrap_or_default();
                return Err(format!("server exited during startup ({status}): {log}").into());
            }
            if let Ok(response) = request(port, "GET", "/healthz", None, None, false)
                && response.status == 200
            {
                return Ok((server, started.elapsed().as_secs_f64() * 1000.0));
            }
            if Instant::now() >= deadline {
                let log = fs::read_to_string(&log_path).unwrap_or_default();
                return Err(format!("server did not become healthy in 30s: {log}").into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn shutdown(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn stop(mut self) {
        self.shutdown();
    }

    fn rss_mib(&self) -> Option<f64> {
        let pid = self.child.as_ref()?.id();
        let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
        let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(kb / 1024.0)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Api {
    port: u16,
    cookie: String,
}

impl Api {
    fn setup(port: u16) -> Result<Self> {
        let state = request(port, "GET", "/api/setup", None, None, false)?;
        let value: Value = serde_json::from_str(&state.body)?;
        let body = json!({
            "full_name": "Bench Owner",
            "email": "bench@example.com",
            "password": PASSWORD,
            "timezone": "UTC",
        })
        .to_string();
        let response = if value["required"].as_bool() == Some(true) {
            request(port, "POST", "/api/setup", Some(&body), None, false)?
        } else {
            request(port, "POST", "/api/login", Some(&body), None, false)?
        };
        if response.status != 200 {
            return Err(
                format!("setup/login failed: {} {}", response.status, response.body).into(),
            );
        }
        let cookie = session_cookie(&response).ok_or("no session cookie in response")?;
        Ok(Self { port, cookie })
    }

    fn json(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        with_origin: bool,
    ) -> Result<(Response, Value)> {
        let text = body.map(Value::to_string);
        let response = request(
            self.port,
            method,
            path,
            text.as_deref(),
            Some(&self.cookie),
            with_origin,
        )?;
        let value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
        Ok((response, value))
    }

    fn create_workflow(&self, draft: &Value) -> Result<String> {
        let body = json!({ "draft": draft });
        let (response, value) = self.json("POST", "/api/workflows", Some(&body), true)?;
        if response.status != 201 {
            return Err(format!("create workflow: {} {}", response.status, response.body).into());
        }
        value["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "create workflow response has no id".into())
    }

    fn publish(&self, id: &str) -> Result<()> {
        let body = json!({ "name": "Benchmark check", "description": "" });
        let path = format!("/api/workflows/{id}/publish");
        let (response, _) = self.json("POST", &path, Some(&body), true)?;
        if response.status != 200 {
            return Err(format!("publish: {} {}", response.status, response.body).into());
        }
        Ok(())
    }
}

fn wait_run(api: &Api, run_id: &str, timeout: Duration) -> Result<(String, Duration)> {
    let started = Instant::now();
    let path = format!("/api/runs/{run_id}");
    loop {
        let (response, value) = api.json("GET", &path, None, false)?;
        if response.status != 200 {
            return Err(format!("run lookup: {} {}", response.status, response.body).into());
        }
        let status = value["status"].as_str().unwrap_or_default().to_owned();
        if !matches!(status.as_str(), "queued" | "running" | "waiting") {
            return Ok((status, started.elapsed()));
        }
        if started.elapsed() >= timeout {
            return Err(format!("run did not finish in {timeout:?}").into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len().is_multiple_of(2) {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    } else {
        sorted[mid]
    }
}

fn webhook_workflow(path: &str) -> Value {
    let code = "return [{ got: $json.body, keys: Object.keys($json) }];";
    json!({
        "format": 1,
        "name": "Benchmark webhook",
        "settings": {
            "timezone": "UTC",
            "timeout_ms": 30_000,
            "error_workflow": null,
            "save_runs": "all"
        },
        "nodes": [
            {
                "id": "hook",
                "type": "trigger.webhook",
                "type_version": 1,
                "name": "Hook",
                "position": { "x": 0, "y": 0 },
                "params": {
                    "path": path,
                    "method": "POST",
                    "authentication": "none",
                    "response_mode": "last_step"
                }
            },
            {
                "id": "js",
                "type": "action.script",
                "type_version": 1,
                "name": "JS",
                "position": { "x": 260, "y": 0 },
                "params": { "mode": "all", "code": code }
            }
        ],
        "edges": [{ "from": "hook", "output": "main", "to": "js", "input": "main" }]
    })
}

fn large_items_workflow() -> Value {
    let code = "return $items.filter((item) => item.active).map((item) => ({ id: item.id, label: item.name.toUpperCase(), total: item.amount * 1.1 }));";
    json!({
        "format": 1,
        "name": "Benchmark large items",
        "settings": {
            "timezone": "UTC",
            "timeout_ms": 30_000,
            "error_workflow": null,
            "save_runs": "all"
        },
        "nodes": [
            {
                "id": "start",
                "type": "trigger.manual",
                "type_version": 1,
                "name": "Start",
                "position": { "x": 0, "y": 0 },
                "params": {}
            },
            {
                "id": "js",
                "type": "action.script",
                "type_version": 1,
                "name": "JS",
                "position": { "x": 260, "y": 0 },
                "params": { "mode": "all", "code": code }
            }
        ],
        "edges": [{ "from": "start", "output": "main", "to": "js", "input": "main" }]
    })
}

fn main() -> Result<()> {
    let root = repo_root()?;
    let binary = binary_path(&root);
    if !binary.exists() {
        return Err(format!(
            "missing {}; build with `just build` first",
            binary.display()
        )
        .into());
    }
    let binary_mib = fs::metadata(&binary)?.len() as f64 / (1024.0 * 1024.0);
    let temp = TempRoot::new()?;

    let mut cold = Vec::new();
    for index in 0..3 {
        let (server, ms) = Server::spawn(&binary, temp.path(), &format!("cold-{index}"))?;
        cold.push(ms);
        server.stop();
    }
    let startup_median = median(&cold);

    let (server, first_startup_ms) = Server::spawn(&binary, temp.path(), "main")?;
    let api = Api::setup(server.port)?;
    std::thread::sleep(Duration::from_millis(1000));
    let idle_rss = server
        .rss_mib()
        .ok_or("could not read VmRSS from /proc for the server process")?;

    let hook_path = format!("bench-check-{}", std::process::id());
    let workflow_id = api.create_workflow(&webhook_workflow(&hook_path))?;
    api.publish(&workflow_id)?;
    let hook_route = format!("/hook/{hook_path}");
    let payload = json!({ "name": "Ana", "value": 2 }).to_string();
    let response = request(
        server.port,
        "POST",
        &hook_route,
        Some(&payload),
        None,
        false,
    )?;
    if response.status != 200 {
        return Err(format!("webhook warmup: {} {}", response.status, response.body).into());
    }
    let mut timings = Vec::new();
    for _ in 0..10 {
        let started = Instant::now();
        let response = request(
            server.port,
            "POST",
            &hook_route,
            Some(&payload),
            None,
            false,
        )?;
        timings.push(started.elapsed().as_secs_f64() * 1000.0);
        if response.status != 200 {
            return Err(format!("webhook: {} {}", response.status, response.body).into());
        }
        let value: Value = serde_json::from_str(&response.body)?;
        if value["got"]["name"].as_str() != Some("Ana") {
            return Err(format!("unexpected webhook body: {}", response.body).into());
        }
    }
    let webhook_median = median(&timings);

    let items_id = api.create_workflow(&large_items_workflow())?;
    let items: Vec<Value> = (0..1000)
        .map(|index| {
            json!({
                "json": {
                    "id": index,
                    "name": format!("item-{index}"),
                    "amount": index as f64 * 1.5,
                    "active": index % 2 == 0
                }
            })
        })
        .collect();
    let body = json!({ "input": items });
    let started = Instant::now();
    let (response, value) = api.json(
        "POST",
        &format!("/api/workflows/{items_id}/run"),
        Some(&body),
        true,
    )?;
    if response.status != 202 {
        return Err(format!("start run: {} {}", response.status, response.body).into());
    }
    let run_id = value["run_id"]
        .as_str()
        .ok_or("start run response has no run_id")?;
    let (status, _) = wait_run(&api, run_id, Duration::from_secs(60))?;
    let items_ms = started.elapsed().as_secs_f64() * 1000.0;
    if status != "success" {
        return Err(format!("large item run ended with {status}").into());
    }
    server.stop();

    let checks = [
        (
            "startup cold median",
            startup_median,
            STARTUP_LIMIT_MS,
            "ms",
            startup_median <= STARTUP_LIMIT_MS,
        ),
        (
            "idle RSS",
            idle_rss,
            IDLE_RSS_LIMIT_MIB,
            "MiB",
            idle_rss <= IDLE_RSS_LIMIT_MIB,
        ),
        (
            "webhook+script median",
            webhook_median,
            WEBHOOK_MEDIAN_LIMIT_MS,
            "ms",
            webhook_median <= WEBHOOK_MEDIAN_LIMIT_MS,
        ),
        (
            "1000-item run wall",
            items_ms,
            ITEMS_1000_LIMIT_MS,
            "ms",
            items_ms <= ITEMS_1000_LIMIT_MS,
        ),
        (
            "binary size",
            binary_mib,
            BINARY_LIMIT_MIB,
            "MiB",
            binary_mib <= BINARY_LIMIT_MIB,
        ),
    ];
    println!(
        "first server startup {:.1} ms; raw cold starts {:?}",
        first_startup_ms,
        cold.iter()
            .map(|v| (v * 10.0).round() / 10.0)
            .collect::<Vec<_>>()
    );
    let mut failed = false;
    for (name, value, limit, unit, pass) in checks {
        println!(
            "{} {name}: {value:.1} {unit} (limit {limit:.1} {unit})",
            if pass { "PASS" } else { "FAIL" },
        );
        if !pass {
            failed = true;
        }
    }
    if failed {
        return Err(
            "benchmark check failed: a large slowdown or size regression was detected".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn median_handles_odd_and_even_counts() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), 2.5);
    }

    #[test]
    fn chunked_responses_are_decoded() {
        assert_eq!(
            decode_chunked("4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n").unwrap(),
            "Wikipedia"
        );
    }

    #[test]
    fn only_session_cookies_are_kept() {
        let response = Response {
            status: 200,
            headers: vec![
                ("set-cookie".to_owned(), "other=1; Path=/".to_owned()),
                (
                    "set-cookie".to_owned(),
                    "ironpipe_session=abc; HttpOnly; Path=/".to_owned(),
                ),
            ],
            body: String::new(),
        };
        assert_eq!(
            session_cookie(&response).as_deref(),
            Some("ironpipe_session=abc")
        );
    }
}
