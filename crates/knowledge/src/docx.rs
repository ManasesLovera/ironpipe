//! Word documents: paragraphs, headings, lists, and tables of the body.

use crate::KnowledgeError;
use crate::archive::Archive;
use crate::output::Markdown;
use crate::xml::{self, Node};

pub(crate) fn to_markdown(bytes: &[u8]) -> Result<String, KnowledgeError> {
    let document = Archive::open(bytes)?
        .read("word/document.xml")?
        .ok_or(KnowledgeError::MissingPart)?;
    let mut body = Body::default();
    xml::walk(&document, "document", |node| body.visit(node))?;
    Ok(body.output.finish())
}

#[derive(Default)]
struct Paragraph {
    text: String,
    heading: Option<usize>,
    list_style: bool,
    /// Set by `numId`: `0` removes the numbering a style would add.
    numbered: Option<bool>,
}

#[derive(Default)]
struct Body {
    output: Markdown,
    paragraph: Paragraph,
    /// Open elements inside content that must not be read.
    skipped: usize,
    in_properties: bool,
    in_run: bool,
    in_text: bool,
    last_was_item: bool,
    /// Nesting of tables. Nested tables are flattened into the outer cell.
    tables: usize,
    rows: Vec<Vec<(usize, String)>>,
    row: Vec<(usize, String)>,
    cell: String,
}

impl Body {
    fn visit(&mut self, node: Node<'_>) -> Result<(), KnowledgeError> {
        if self.skipped > 0 {
            match node {
                Node::Open(..) => self.skipped += 1,
                Node::Close(_) => self.skipped -= 1,
                Node::Text(_) => {}
            }
            return Ok(());
        }
        match node {
            Node::Open(name, start) => match name {
                // Duplicates of other content, text boxes, moved-away text, and
                // the previous formatting kept by tracked changes.
                "Fallback" | "txbxContent" | "moveFrom" | "pPrChange" => self.skipped = 1,
                "p" => self.paragraph = Paragraph::default(),
                "pPr" => self.in_properties = true,
                "pStyle" if self.in_properties => {
                    if let Some(style) = xml::attribute(start, "val")? {
                        self.paragraph.heading = heading_level(&style);
                        self.paragraph.list_style = style.starts_with("List");
                    }
                }
                "numId" if self.in_properties => {
                    self.paragraph.numbered = xml::attribute(start, "val")?.map(|id| id != "0");
                }
                "r" => self.in_run = true,
                "t" => self.in_text = true,
                // Outside a run, `tab` defines a tab stop.
                "tab" if self.in_run => self.paragraph.text.push('\t'),
                "br" | "cr" if self.in_run => self.paragraph.text.push('\n'),
                "tbl" => self.tables += 1,
                _ => {}
            },
            Node::Close(name) => match name {
                "pPr" => self.in_properties = false,
                "r" => self.in_run = false,
                "t" => self.in_text = false,
                "p" => self.end_paragraph()?,
                "tc" if self.tables == 1 => {
                    let cell = std::mem::take(&mut self.cell);
                    self.row.push((self.row.len(), cell));
                }
                "tr" if self.tables == 1 => self.rows.push(std::mem::take(&mut self.row)),
                "tbl" => {
                    self.tables = self.tables.saturating_sub(1);
                    if self.tables == 0 {
                        self.output.table(&std::mem::take(&mut self.rows))?;
                        self.last_was_item = false;
                    }
                }
                _ => {}
            },
            Node::Text(text) if self.in_text => self.paragraph.text.push_str(text),
            Node::Text(_) => {}
        }
        Ok(())
    }

    fn end_paragraph(&mut self) -> Result<(), KnowledgeError> {
        let paragraph = std::mem::take(&mut self.paragraph);
        let text = paragraph.text.trim();
        if text.is_empty() {
            return Ok(());
        }
        if self.tables > 0 {
            if !self.cell.is_empty() {
                self.cell.push('\n');
            }
            self.cell.push_str(text);
            return Ok(());
        }
        let item =
            paragraph.heading.is_none() && paragraph.numbered.unwrap_or(paragraph.list_style);
        if item && self.last_was_item {
            self.output.push("\n")?;
        } else {
            self.output.start_block()?;
        }
        self.last_was_item = item;
        if let Some(level) = paragraph.heading {
            self.output.push(&"######"[..level])?;
            self.output.push(" ")?;
            self.output.push(&text.replace('\n', " "))
        } else if item {
            self.output.push("- ")?;
            self.output.push(&text.replace('\n', "\n  "))
        } else {
            self.output.push(text)
        }
    }
}

/// The level of the built-in styles `Heading1` to `Heading6`.
fn heading_level(style: &str) -> Option<usize> {
    match style.strip_prefix("Heading")?.as_bytes() {
        [digit @ b'1'..=b'6'] => Some(usize::from(digit - b'0')),
        _ => None,
    }
}
