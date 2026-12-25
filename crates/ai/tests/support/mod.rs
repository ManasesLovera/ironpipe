//! Shared test helpers: credentials, items, and a local chunked mock server.

#![allow(dead_code)] // Each integration test uses a different subset.

use std::{collections::BTreeMap, time::Duration};

use ironpipe_core::{Credential, CredentialId, Item, Secret};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};

/// An `ai` credential pointing at `base_url`.
pub fn credential(base_url: &str, api_key: Option<&str>) -> Credential {
    let mut fields = BTreeMap::new();
    fields.insert("base_url".into(), Secret::new(base_url));
    if let Some(key) = api_key {
        fields.insert("api_key".into(), Secret::new(key));
    }
    Credential {
        id: CredentialId::new(),
        name: "AI test".into(),
        credential_type: "ai".into(),
        fields,
    }
}

/// An input item whose JSON is `value`.
pub fn item(value: Value) -> Item {
    serde_json::from_value(json!({ "json": value })).expect("test item")
}

/// A raw TCP server for responses that need exact chunk boundaries or must hang.
pub struct RawServer {
    pub base_url: String,
    task: JoinHandle<()>,
}

impl Drop for RawServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl RawServer {
    /// Accepts requests and answers each with a chunked `text/event-stream` response.
    ///
    /// Every item of `chunks` is written as one HTTP chunk and flushed. When
    /// `hold_open` is true the connection stays open after the last chunk.
    pub async fn streaming(chunks: Vec<Vec<u8>>, hold_open: bool, delay: Duration) -> Self {
        Self::spawn(move |mut stream| {
            let chunks = chunks.clone();
            async move {
                let _ = read_request(&mut stream).await;
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                            Cache-Control: no-cache\r\nTransfer-Encoding: chunked\r\n\
                            Connection: close\r\n\r\n";
                stream.write_all(head.as_bytes()).await?;
                stream.flush().await?;
                for chunk in &chunks {
                    if chunk.is_empty() {
                        continue;
                    }
                    stream
                        .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                        .await?;
                    stream.write_all(chunk).await?;
                    stream.write_all(b"\r\n").await?;
                    stream.flush().await?;
                    if !delay.is_zero() {
                        tokio::time::sleep(delay).await;
                    }
                }
                if hold_open {
                    std::future::pending::<()>().await;
                }
                stream.write_all(b"0\r\n\r\n").await?;
                stream.flush().await
            }
        })
        .await
    }

    /// Accepts a request and never answers.
    pub async fn hanging() -> Self {
        Self::spawn(|mut stream| async move {
            let _ = read_request(&mut stream).await;
            std::future::pending::<()>().await;
            Ok(())
        })
        .await
    }

    async fn spawn<F, Fut>(handler: F) -> Self
    where
        F: Fn(tokio::net::TcpStream) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = std::io::Result<()>> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handler = std::sync::Arc::new(handler);
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let handler = std::sync::Arc::clone(&handler);
                tokio::spawn(async move {
                    let _ = handler(stream).await;
                });
            }
        });
        Self {
            base_url: format!("http://{addr}/v1"),
            task,
        }
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> std::io::Result<()> {
    let mut buffer = Vec::new();
    let mut temp = [0u8; 4096];
    loop {
        let read = stream.read(&mut temp).await?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&temp[..read]);
        let Some(end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") else {
            continue;
        };
        let headers = String::from_utf8_lossy(&buffer[..end]);
        let content_length = headers
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find_map(|(name, value)| {
                name.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        if buffer.len() >= end + 4 + content_length {
            return Ok(());
        }
    }
}
