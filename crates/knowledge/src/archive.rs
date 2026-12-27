//! Bounded reading of the ZIP archives behind Office files.

use std::io::{Cursor, Read};

use zip::ZipArchive;
use zip::result::ZipError;

use crate::KnowledgeError;

/// Largest decompressed size of one entry.
pub(crate) const MAX_PART_BYTES: u64 = 20 * 1024 * 1024;
/// Largest decompressed size of all entries read from one file, so that many
/// sheets cannot each use the per-entry limit.
const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;

pub(crate) struct Archive<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
    remaining: u64,
}

impl<'a> Archive<'a> {
    pub(crate) fn open(bytes: &'a [u8]) -> Result<Self, KnowledgeError> {
        let zip =
            ZipArchive::new(Cursor::new(bytes)).map_err(|_| KnowledgeError::InvalidArchive)?;
        Ok(Self {
            zip,
            remaining: MAX_TOTAL_BYTES,
        })
    }

    /// Reads an entry, or returns `None` when the archive has no such entry.
    pub(crate) fn read(&mut self, name: &str) -> Result<Option<Vec<u8>>, KnowledgeError> {
        let entry = match self.zip.by_name(name) {
            Ok(entry) => entry,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(_) => return Err(KnowledgeError::InvalidArchive),
        };
        // The declared size is untrusted, so limit the bytes actually produced.
        let mut bytes = Vec::new();
        entry
            .take(MAX_PART_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| KnowledgeError::InvalidArchive)?;
        let size = bytes.len() as u64;
        if size > MAX_PART_BYTES || size > self.remaining {
            return Err(KnowledgeError::TooLarge);
        }
        self.remaining -= size;
        Ok(Some(bytes))
    }
}
