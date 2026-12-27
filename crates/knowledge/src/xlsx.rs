//! Excel workbooks: one table per sheet.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::KnowledgeError;
use crate::archive::Archive;
use crate::output::Markdown;
use crate::xml::{self, Node};

/// Excel's column limit (`XFD`).
const MAX_COLUMNS: usize = 16_384;

pub(crate) fn to_markdown(bytes: &[u8]) -> Result<String, KnowledgeError> {
    let mut archive = Archive::open(bytes)?;
    let sheets = sheets(&mut archive)?;
    let strings = match archive.read("xl/sharedStrings.xml")? {
        Some(part) => shared_strings(&part)?,
        None => Vec::new(),
    };
    let mut output = Markdown::default();
    for (name, path) in sheets {
        let part = archive.read(&path)?.ok_or(KnowledgeError::MissingPart)?;
        let rows = rows(&part, &strings)?;
        if rows.is_empty() {
            continue;
        }
        output.start_block()?;
        output.push("## ")?;
        output.push(&name.replace(['\r', '\n'], " "))?;
        output.table(&rows)?;
    }
    Ok(output.finish())
}

/// Returns the name and archive path of each worksheet, in workbook order.
fn sheets(archive: &mut Archive<'_>) -> Result<Vec<(String, String)>, KnowledgeError> {
    let workbook = archive
        .read("xl/workbook.xml")?
        .ok_or(KnowledgeError::MissingPart)?;
    let mut sheets = Vec::new();
    xml::walk(&workbook, "workbook", |node| {
        if let Node::Open("sheet", start) = node {
            let name = xml::attribute(start, "name")?.ok_or(KnowledgeError::InvalidXml)?;
            // `r:id`; `sheetId` has a different local name.
            sheets.push((name, xml::attribute(start, "id")?));
        }
        Ok(())
    })?;

    let Some(relationships) = archive.read("xl/_rels/workbook.xml.rels")? else {
        return Ok(sheets
            .into_iter()
            .enumerate()
            .map(|(index, (name, _))| (name, format!("xl/worksheets/sheet{}.xml", index + 1)))
            .collect());
    };
    // Relationship ID to (is a worksheet, target).
    let mut targets = HashMap::new();
    xml::walk(&relationships, "Relationships", |node| {
        if let Node::Open("Relationship", start) = node {
            let id = xml::attribute(start, "Id")?.ok_or(KnowledgeError::InvalidXml)?;
            let target = xml::attribute(start, "Target")?.ok_or(KnowledgeError::InvalidXml)?;
            let worksheet =
                xml::attribute(start, "Type")?.is_none_or(|kind| kind.ends_with("/worksheet"));
            targets.insert(id, (worksheet, target));
        }
        Ok(())
    })?;

    let mut worksheets = Vec::with_capacity(sheets.len());
    for (name, id) in sheets {
        let (worksheet, target) = id
            .and_then(|id| targets.get(&id))
            .ok_or(KnowledgeError::MissingPart)?;
        // Chart and dialog sheets have no cells.
        if *worksheet {
            worksheets.push((name, part_path(target)?));
        }
    }
    Ok(worksheets)
}

/// Resolves a relationship target, which is relative to `xl/` unless it starts
/// with `/`, to an archive path.
fn part_path(target: &str) -> Result<String, KnowledgeError> {
    let (base, target) = match target.strip_prefix('/') {
        Some(absolute) => (None, absolute),
        None => (Some("xl"), target),
    };
    let mut segments: Vec<&str> = base.into_iter().collect();
    for segment in target.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop().ok_or(KnowledgeError::InvalidArchive)?;
            }
            _ => segments.push(segment),
        }
    }
    Ok(segments.join("/"))
}

/// Reads the shared string table, joining rich text runs and leaving out the
/// phonetic guides.
fn shared_strings(part: &[u8]) -> Result<Vec<String>, KnowledgeError> {
    let mut strings = Vec::new();
    let mut current = String::new();
    let mut in_text = false;
    let mut phonetic = false;
    xml::walk(part, "sst", |node| {
        match node {
            Node::Open("t", _) => in_text = !phonetic,
            Node::Close("t") => in_text = false,
            Node::Open("rPh", _) => phonetic = true,
            Node::Close("rPh") => phonetic = false,
            Node::Close("si") => strings.push(std::mem::take(&mut current)),
            Node::Text(text) if in_text => current.push_str(text),
            _ => {}
        }
        Ok(())
    })?;
    Ok(strings)
}

/// The non-empty cells of a row as `(column, value)`.
type Row<'a> = Vec<(usize, Cow<'a, str>)>;

/// Reads the rows that have at least one value. Shared strings are borrowed, so
/// repeating a long one costs nothing until the output limit applies.
fn rows<'a>(part: &[u8], strings: &'a [String]) -> Result<Vec<Row<'a>>, KnowledgeError> {
    let mut rows = Vec::new();
    let mut row: Row<'a> = Vec::new();
    let mut column = 0;
    let mut next_column = 0;
    let mut kind = None;
    let mut value = String::new();
    let mut in_value = false;
    let mut in_inline = false;
    let mut phonetic = false;
    xml::walk(part, "worksheet", |node| {
        match node {
            Node::Open("row", _) => next_column = 0,
            Node::Open("c", start) => {
                column = match xml::attribute(start, "r")? {
                    Some(reference) => column_index(&reference)?,
                    None => next_column,
                };
                if column >= MAX_COLUMNS {
                    return Err(KnowledgeError::InvalidXml);
                }
                next_column = column + 1;
                kind = xml::attribute(start, "t")?;
                value.clear();
            }
            // `v` holds stored and cached values; `is` holds inline strings.
            // Formulas (`f`) are never read.
            Node::Open("v", _) => in_value = true,
            Node::Open("is", _) => in_inline = true,
            Node::Open("t", _) => in_value = in_inline && !phonetic,
            Node::Open("rPh", _) => phonetic = true,
            Node::Close("rPh") => phonetic = false,
            Node::Close("v" | "t") => in_value = false,
            Node::Close("is") => in_inline = false,
            Node::Text(text) if in_value => value.push_str(text),
            Node::Close("c") => {
                let cell = match kind.as_deref() {
                    _ if value.is_empty() => Cow::Borrowed(""),
                    Some("s") => value
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| strings.get(index))
                        .map(|string| Cow::Borrowed(string.as_str()))
                        .ok_or(KnowledgeError::InvalidXml)?,
                    Some("b") if value.trim() == "1" => Cow::Borrowed("TRUE"),
                    Some("b") if value.trim() == "0" => Cow::Borrowed("FALSE"),
                    _ => Cow::Owned(std::mem::take(&mut value)),
                };
                if !cell.is_empty() {
                    row.push((column, cell));
                }
            }
            Node::Close("row") if !row.is_empty() => {
                // The table needs ascending, unique columns.
                row.sort_by_key(|(column, _)| *column);
                row.dedup_by_key(|(column, _)| *column);
                rows.push(std::mem::take(&mut row));
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(rows)
}

/// Returns the zero-based column of a cell reference such as `AB12`.
fn column_index(reference: &str) -> Result<usize, KnowledgeError> {
    let mut column = 0_usize;
    for letter in reference.bytes().take_while(u8::is_ascii_alphabetic) {
        column = column * 26 + usize::from(letter.to_ascii_uppercase() - b'A') + 1;
        if column > MAX_COLUMNS {
            return Err(KnowledgeError::InvalidXml);
        }
    }
    column.checked_sub(1).ok_or(KnowledgeError::InvalidXml)
}
