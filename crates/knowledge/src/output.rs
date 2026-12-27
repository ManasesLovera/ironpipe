//! Size-limited Markdown output, shared by the generated formats.

use crate::KnowledgeError;

/// Largest Markdown generated from a CSV or Office file. Padding ragged tables
/// and repeating shared strings can expand a small file enormously.
const MAX_MARKDOWN_BYTES: usize = 20 * 1024 * 1024;

/// Markdown being built from blocks.
#[derive(Default)]
pub(crate) struct Markdown {
    text: String,
}

impl Markdown {
    pub(crate) fn push(&mut self, part: &str) -> Result<(), KnowledgeError> {
        if part.len() > MAX_MARKDOWN_BYTES - self.text.len() {
            return Err(KnowledgeError::TooLarge);
        }
        self.text.push_str(part);
        Ok(())
    }

    /// Starts a new block, separated from the previous one by a blank line.
    pub(crate) fn start_block(&mut self) -> Result<(), KnowledgeError> {
        if self.text.is_empty() {
            return Ok(());
        }
        while !self.text.ends_with("\n\n") {
            self.push("\n")?;
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> String {
        self.text
    }

    /// Appends a table whose first row is the header. Each row lists its cells
    /// as `(column, value)` in ascending column order; gaps become empty cells.
    pub(crate) fn table<S: AsRef<str>>(
        &mut self,
        rows: &[Vec<(usize, S)>],
    ) -> Result<(), KnowledgeError> {
        let width = rows
            .iter()
            .filter_map(|row| row.last())
            .map(|(column, _)| column + 1)
            .max()
            .unwrap_or(0);
        if width == 0 {
            return Ok(());
        }
        self.start_block()?;
        for (index, row) in rows.iter().enumerate() {
            let mut cells = row.iter().peekable();
            self.push("|")?;
            for column in 0..width {
                self.push(" ")?;
                if let Some((_, value)) = cells.next_if(|(at, _)| *at == column) {
                    self.cell(value.as_ref())?;
                }
                self.push(" |")?;
            }
            self.push("\n")?;
            if index == 0 {
                self.push("|")?;
                for _ in 0..width {
                    self.push(" --- |")?;
                }
                self.push("\n")?;
            }
        }
        Ok(())
    }

    /// Appends a cell value, escaped so it cannot break out of its cell.
    fn cell(&mut self, value: &str) -> Result<(), KnowledgeError> {
        let mut rest = value;
        while let Some(at) = rest.find(['|', '\\', '\r', '\n']) {
            self.push(&rest[..at])?;
            let tail = &rest[at..];
            let (escaped, len) = match tail.as_bytes() {
                [b'|', ..] => ("\\|", 1),
                [b'\\', ..] => ("\\\\", 1),
                [b'\r', b'\n', ..] => ("<br>", 2),
                _ => ("<br>", 1),
            };
            self.push(escaped)?;
            rest = &tail[len..];
        }
        self.push(rest)
    }
}
