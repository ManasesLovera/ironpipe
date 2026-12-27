//! A small streaming reader over `quick-xml` for Office parts.

use quick_xml::XmlVersion;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;

use crate::KnowledgeError;

/// Parsed content. Element names are local names, without the namespace prefix.
/// A self-closing element produces `Open` and then `Close`.
pub(crate) enum Node<'a> {
    Open(&'a str, &'a BytesStart<'a>),
    Close(&'a str),
    Text(&'a str),
}

/// Visits a document whose root element is `root`. Custom DTD entities are never
/// expanded.
pub(crate) fn walk(
    bytes: &[u8],
    root: &str,
    mut visit: impl FnMut(Node<'_>) -> Result<(), KnowledgeError>,
) -> Result<(), KnowledgeError> {
    let text = std::str::from_utf8(bytes).map_err(|_| KnowledgeError::InvalidXml)?;
    let mut reader = Reader::from_str(text.strip_prefix('\u{feff}').unwrap_or(text));
    let mut depth = 0_usize;
    let mut seen_root = false;
    loop {
        match reader
            .read_event()
            .map_err(|_| KnowledgeError::InvalidXml)?
        {
            Event::Start(start) => {
                let name = start.local_name().into_inner();
                check_root(depth, &mut seen_root, name, root)?;
                depth += 1;
                visit(Node::Open(name, &start))?;
            }
            Event::Empty(start) => {
                let name = start.local_name().into_inner();
                check_root(depth, &mut seen_root, name, root)?;
                visit(Node::Open(name, &start))?;
                visit(Node::Close(name))?;
            }
            Event::End(end) => {
                depth = depth.checked_sub(1).ok_or(KnowledgeError::InvalidXml)?;
                visit(Node::Close(end.local_name().into_inner()))?;
            }
            Event::Text(content) => {
                let content = content.xml10_content();
                if depth > 0 {
                    visit(Node::Text(&content))?;
                } else if !content.trim().is_empty() {
                    return Err(KnowledgeError::InvalidXml);
                }
            }
            Event::CData(content) if depth > 0 => {
                visit(Node::Text(&content.xml10_content()))?;
            }
            Event::GeneralRef(reference) if depth > 0 => {
                let resolved = reference
                    .resolve_char_ref()
                    .map_err(|_| KnowledgeError::InvalidXml)?;
                if let Some(c) = resolved {
                    visit(Node::Text(c.encode_utf8(&mut [0; 4])))?;
                } else if let Some(value) = resolve_predefined_entity(&reference) {
                    visit(Node::Text(value))?;
                } else {
                    visit(Node::Text(&format!("&{};", &*reference)))?;
                }
            }
            // The reader accepts a document that stops inside an element.
            Event::Eof if seen_root && depth == 0 => return Ok(()),
            Event::Eof => return Err(KnowledgeError::InvalidXml),
            _ => {}
        }
    }
}

fn check_root(
    depth: usize,
    seen_root: &mut bool,
    name: &str,
    root: &str,
) -> Result<(), KnowledgeError> {
    if depth == 0 {
        if *seen_root || name != root {
            return Err(KnowledgeError::InvalidXml);
        }
        *seen_root = true;
    }
    Ok(())
}

/// Returns the value of the attribute with the given local name.
pub(crate) fn attribute(
    start: &BytesStart<'_>,
    name: &str,
) -> Result<Option<String>, KnowledgeError> {
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|_| KnowledgeError::InvalidXml)?;
        if attribute.key.local_name().into_inner() == name {
            let value = attribute
                .normalized_value(XmlVersion::Implicit1_0)
                .map_err(|_| KnowledgeError::InvalidXml)?;
            return Ok(Some(value.into_owned()));
        }
    }
    Ok(None)
}
