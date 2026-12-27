//! Knowledge files converted to Markdown and split into chunks.
//!
//! [`convert`] turns Markdown, text, CSV, Word (`.docx`), and Excel (`.xlsx`)
//! files into Markdown, and [`chunk`] splits that Markdown for retrieval.
//! The input is untrusted: malformed files return a [`KnowledgeError`].

mod archive;
mod chunk;
mod csv;
mod docx;
mod error;
mod output;
mod xlsx;
mod xml;

pub use chunk::chunk;
pub use error::KnowledgeError;

/// A knowledge file converted to Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Converted {
    /// The Markdown text. Empty when the file has no content.
    pub markdown: String,
    /// Source format: `markdown`, `text`, `csv`, `docx`, or `xlsx`.
    pub format: &'static str,
}

/// Converts a file to Markdown, choosing the format by the extension of
/// `filename` without regard to case.
///
/// Supported extensions are `md`, `markdown`, `txt`, `csv`, `docx`, and `xlsx`.
/// The caller limits the size of `bytes`; this function limits what Office files
/// expand to and the size of the Markdown generated from CSV and Office files.
///
/// # Errors
///
/// Returns a [`KnowledgeError`] for an unsupported extension, text that is not
/// UTF-8, a damaged Office file, or content above the size limits.
pub fn convert(filename: &str, bytes: &[u8]) -> Result<Converted, KnowledgeError> {
    let name = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    let (markdown, format) = match extension.as_deref() {
        Some("md" | "markdown") => (utf8(bytes)?.to_owned(), "markdown"),
        Some("txt") => (utf8(bytes)?.to_owned(), "text"),
        Some("csv") => (csv::to_markdown(utf8(bytes)?)?, "csv"),
        Some("docx") => (docx::to_markdown(bytes)?, "docx"),
        Some("xlsx") => (xlsx::to_markdown(bytes)?, "xlsx"),
        _ => {
            return Err(KnowledgeError::UnsupportedType {
                filename: name.to_owned(),
            });
        }
    };
    Ok(Converted { markdown, format })
}

/// Validates UTF-8 and removes a leading byte order mark.
fn utf8(bytes: &[u8]) -> Result<&str, KnowledgeError> {
    let text = std::str::from_utf8(bytes).map_err(|_| KnowledgeError::InvalidUtf8)?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}
