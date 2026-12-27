/// Why a knowledge file could not be converted. The messages are shown to users.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum KnowledgeError {
    /// The extension is not one of the supported formats.
    #[error(
        "{filename} is not a supported file type. Upload a .md, .markdown, .txt, .csv, .docx, or .xlsx file."
    )]
    UnsupportedType {
        /// File name without any directory.
        filename: String,
    },
    /// A text or CSV file is not valid UTF-8.
    #[error("The file is not valid UTF-8 text. Save it as UTF-8 and upload it again.")]
    InvalidUtf8,
    /// An Office file is not a readable ZIP archive.
    #[error(
        "The Office file is damaged or password protected. Save it again without a password and upload it."
    )]
    InvalidArchive,
    /// An Office file lacks a required document, workbook, or sheet.
    #[error("The Office file is incomplete. Save it again as .docx or .xlsx and upload it.")]
    MissingPart,
    /// The XML inside an Office file cannot be read.
    #[error("The Office file has unreadable content. Save it again and upload it.")]
    InvalidXml,
    /// The content expands beyond the size limits.
    #[error("The file has too much content. Split it into smaller files and upload them.")]
    TooLarge,
}
