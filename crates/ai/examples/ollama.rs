//! Manual check against a local Ollama server. Not part of the test suite.
//!
//! Run it with:
//!
//! ```bash
//! cargo run -p ironpipe-ai --example ollama -- http://localhost:11434/v1 llama3.2 "Say hello."
//! ```

use std::{io::Write, time::Duration};

use ironpipe_ai::{AiClient, GenerateRequest, OutputFormat};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let base_url = args
        .next()
        .unwrap_or_else(|| "http://localhost:11434/v1".into());
    let model = args.next().unwrap_or_else(|| "llama3.2".into());
    let message = args
        .next()
        .unwrap_or_else(|| "Say hello in one sentence.".into());

    let client = AiClient::new(&base_url, None, reqwest::Client::new())?
        .with_timeout(Duration::from_secs(300));
    let models = client.list_models().await?;
    println!("Models: {}", models.join(", "));

    let request = GenerateRequest {
        model,
        system: Some("Answer briefly.".into()),
        history: Vec::new(),
        message,
        temperature: Some(0.2),
        max_output_tokens: Some(128),
        output: OutputFormat::Text,
    };
    let result = client
        .generate(&request, &mut |piece| {
            print!("{piece}");
            let _ = std::io::stdout().flush();
        })
        .await?;
    println!("\n\nModel: {}", result.model);
    Ok(())
}
