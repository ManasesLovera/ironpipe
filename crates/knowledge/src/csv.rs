//! CSV (RFC 4180) to a Markdown table.

use crate::KnowledgeError;
use crate::output::Markdown;

pub(crate) fn to_markdown(text: &str) -> Result<String, KnowledgeError> {
    let mut output = Markdown::default();
    output.table(&parse(text))?;
    Ok(output.finish())
}

/// Parses records. Blank lines are skipped. Input that breaks the quoting rules
/// is kept as text, and an unclosed quote ends at the end of the file.
fn parse(text: &str) -> Vec<Vec<(usize, String)>> {
    let mut rows = Vec::new();
    let mut row: Vec<(usize, String)> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    // Whether the current field has any source character, including a quote.
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c != '"' {
                field.push(c);
            } else if chars.next_if_eq(&'"').is_some() {
                field.push('"');
            } else {
                quoted = false;
            }
            continue;
        }
        match c {
            '"' if !started => {
                quoted = true;
                started = true;
            }
            ',' => {
                row.push((row.len(), std::mem::take(&mut field)));
                started = false;
            }
            '\r' | '\n' => {
                if c == '\r' {
                    chars.next_if_eq(&'\n');
                }
                if started || !row.is_empty() {
                    row.push((row.len(), std::mem::take(&mut field)));
                    rows.push(std::mem::take(&mut row));
                }
                started = false;
            }
            _ => {
                field.push(c);
                started = true;
            }
        }
    }
    if started || !row.is_empty() {
        row.push((row.len(), field));
        rows.push(row);
    }
    rows
}
