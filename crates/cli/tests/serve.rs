//! The startup output of `ironpipe serve`, and the public URL wiring of `just dev`.
#![allow(clippy::unwrap_used, clippy::expect_used)] // Test helpers.

use std::collections::BTreeMap;
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use ironpipe_core::store::SettingsStore as _;
use ironpipe_store::SqliteStore;

const VITE_URL: &str = "http://localhost:5173";
const TIMEOUT: Duration = Duration::from_secs(30);

struct Server {
    child: Child,
    lines: Receiver<String>,
}

impl Server {
    fn start(dir: &Path, extra: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ironpipe"))
            .args(["serve", "--listen", "127.0.0.1:0", "--data-dir"])
            .arg(dir.join("data"))
            .args(extra)
            .current_dir(dir)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Self { child, lines }
    }

    /// Everything printed up to the log line that follows the address and any warning.
    fn startup_output(&self) -> Vec<String> {
        let deadline = Instant::now() + TIMEOUT;
        let mut seen = Vec::new();
        loop {
            let wait = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(wait)
                .unwrap_or_else(|error| panic!("no startup output ({error}): {seen:#?}"));
            let last = line.contains("server listening");
            seen.push(line);
            if last {
                return seen;
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn startup_line(output: &[String]) -> &str {
    output
        .iter()
        .find(|line| line.starts_with("ironpipe is listening on "))
        .unwrap_or_else(|| panic!("no startup line: {output:#?}"))
}

fn warning(output: &[String]) -> Option<&str> {
    output
        .iter()
        .map(String::as_str)
        .find(|line| line.starts_with("warning: the public URL"))
}

#[test]
fn startup_line_shows_the_bound_address_and_default_public_url() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &[]);
    let output = server.startup_output();

    let line = startup_line(&output);
    let port: u16 = line
        .strip_prefix("ironpipe is listening on http://127.0.0.1:")
        .and_then(|rest| rest.split_once(' '))
        .and_then(|(port, _)| port.parse().ok())
        .unwrap_or_else(|| panic!("no port: {line}"));
    assert_ne!(port, 0, "{line}");
    assert!(line.ends_with("(open http://localhost:7878)"), "{line}");
    assert_eq!(warning(&output), None);
}

#[test]
fn startup_line_shows_the_public_url_flag() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &["--public-url", VITE_URL]);
    let output = server.startup_output();

    let line = startup_line(&output);
    assert!(line.ends_with("(open http://localhost:5173)"), "{line}");
    assert_eq!(warning(&output), None);
}

#[tokio::test]
async fn a_saved_public_url_is_shown_and_reported_as_overriding_the_flag() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let store = SqliteStore::open(data.join("ironpipe.db")).await.unwrap();
    store
        .set_settings(BTreeMap::from([(
            "public_url".to_owned(),
            "https://saved.example.com".into(),
        )]))
        .await
        .unwrap();
    drop(store);

    let server = Server::start(dir.path(), &["--public-url", VITE_URL]);
    let output = server.startup_output();

    let line = startup_line(&output);
    assert!(line.ends_with("(open https://saved.example.com)"), "{line}");
    assert_eq!(
        warning(&output),
        Some(
            "warning: the public URL saved in Settings (https://saved.example.com) \
             overrides --public-url http://localhost:5173"
        )
    );
}

#[test]
fn just_dev_public_url_matches_the_vite_port() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let justfile = std::fs::read_to_string(root.join("justfile")).unwrap();
    let vite = std::fs::read_to_string(root.join("web/vite.config.ts")).unwrap();

    let port: u16 = vite
        .lines()
        .find_map(|line| line.trim().strip_prefix("port: "))
        .and_then(|port| port.trim_end_matches(',').parse().ok())
        .expect("web/vite.config.ts sets server.port");
    assert!(
        vite.lines().any(|line| line.trim() == "strictPort: true,"),
        "Vite must not move to another port"
    );

    // The recipe body is the indented block after its header.
    let recipe: Vec<&str> = justfile
        .lines()
        .skip_while(|line| !line.starts_with("dev:"))
        .skip(1)
        .take_while(|line| line.starts_with(' '))
        .collect();
    let serve = format!("serve --public-url http://localhost:{port} &");
    assert!(
        recipe.iter().any(|line| line.ends_with(&serve)),
        "`just dev` must run `{serve}`: {recipe:#?}"
    );
}
