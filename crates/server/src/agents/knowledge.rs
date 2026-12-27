//! Turns an upload into a stored knowledge file and its chunks.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use ironpipe_core::{
    AgentChunk, AgentChunkId, AgentId, AgentKnowledgeFile, KnowledgeFileId, KnowledgeFileMeta,
    store::StoreError,
};
use ironpipe_knowledge::{chunk, convert};

use super::AgentService;
use crate::state::AppState;

const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
const MAX_FILES: usize = 20;
const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
const MAX_FILENAME_CHARS: usize = 255;
const TOO_LARGE: &str = "Upload files of at most 2 MiB.";

/// Why an upload was refused.
pub(crate) enum UploadError {
    /// A field of the request is wrong.
    Field(&'static str, String),
    Store(StoreError),
    Internal(String),
}

impl From<StoreError> for UploadError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// Converts, chunks, and stores one file of an existing agent.
pub(crate) async fn add_file(
    state: &AppState,
    service: &AgentService,
    agent_id: AgentId,
    filename: &str,
    content_base64: String,
) -> Result<KnowledgeFileMeta, UploadError> {
    // Only the last part of a path is a file name.
    let filename = filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    if filename.is_empty() || filename.chars().count() > MAX_FILENAME_CHARS {
        return Err(UploadError::Field(
            "filename",
            "Use a file name of 1 to 255 characters.".into(),
        ));
    }
    let content_error = |message: &str| UploadError::Field("content_base64", message.into());
    // Refused before decoding: base64 is four characters for three bytes.
    if content_base64.len() > MAX_FILE_BYTES.div_ceil(3) * 4 {
        return Err(content_error(TOO_LARGE));
    }
    let bytes = STANDARD
        .decode(content_base64)
        .map_err(|_| content_error("The content is not valid base64."))?;
    if bytes.len() > MAX_FILE_BYTES {
        return Err(content_error(TOO_LARGE));
    }
    let size_bytes = bytes.len() as u64;

    let name_for_task = filename.clone();
    let (converted, chunks) = tokio::task::spawn_blocking(move || {
        convert(&name_for_task, &bytes).map(|converted| {
            let chunks = chunk(&converted.markdown);
            (converted, chunks)
        })
    })
    .await
    .map_err(|error| UploadError::Internal(format!("conversion task failed: {error}")))?
    .map_err(|error| UploadError::Field("filename", error.to_string()))?;
    if chunks.is_empty() {
        return Err(content_error("The file has no text."));
    }

    let id = KnowledgeFileId::new();
    let name = filename
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .filter(|stem| !stem.is_empty())
        .unwrap_or(&filename)
        .to_owned();
    let file = AgentKnowledgeFile {
        id,
        agent_id,
        name,
        filename,
        format: converted.format.to_owned(),
        content: converted.markdown,
        size_bytes,
        created_at: state.clock().now(),
    };
    let meta = file.meta();
    let chunks = (0..)
        .zip(chunks)
        .map(|(idx, text)| AgentChunk {
            id: AgentChunkId::new(),
            agent_id,
            file_id: id,
            idx,
            text,
        })
        .collect();

    let _guard = service.uploads().lock().await;
    let files = state.store().list_knowledge_files(agent_id).await?;
    if files.len() >= MAX_FILES {
        return Err(content_error(
            "This agent already has 20 files. Delete one first.",
        ));
    }
    if files.iter().map(|file| file.size_bytes).sum::<u64>() + size_bytes > MAX_TOTAL_BYTES {
        return Err(content_error(
            "This agent's files would exceed 20 MiB. Delete one first.",
        ));
    }
    state.store().add_knowledge_file(file, chunks).await?;
    Ok(meta)
}
