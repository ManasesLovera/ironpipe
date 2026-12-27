//! Splitting Markdown into overlapping chunks.

/// Largest chunk in characters, including the overlap.
const CHUNK_CHARS: usize = 1_000;
/// Characters repeated at the start of the next chunk.
const OVERLAP_CHARS: usize = 100;

/// Splits Markdown into chunks of at most 1,000 characters, where each chunk
/// repeats the last 100 characters of the one before it.
///
/// A chunk ends after the last paragraph break in its second half; without one,
/// after the last line, sentence, or space, in that order; otherwise at 1,000
/// characters. Breaks in the first half are not used, to avoid tiny chunks.
/// Chunks made only of whitespace are left out.
#[must_use]
pub fn chunk(markdown: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut rest = markdown;
    loop {
        let limit = rest.char_indices().nth(CHUNK_CHARS).map(|(at, _)| at);
        let end = limit.map_or(rest.len(), |limit| break_point(&rest[..limit]));
        let piece = &rest[..end];
        if !piece.trim().is_empty() {
            chunks.push(piece.to_owned());
        }
        if limit.is_none() {
            return chunks;
        }
        // A break is past the halfway point, so this always moves forward.
        let next = piece
            .char_indices()
            .nth_back(OVERLAP_CHARS - 1)
            .map_or(end, |(at, _)| at);
        rest = &rest[next..];
    }
}

/// Returns where to end a chunk taken from a full window.
fn break_point(window: &str) -> usize {
    let half = window
        .char_indices()
        .nth(CHUNK_CHARS / 2)
        .map_or(0, |(at, _)| at);
    let tail = &window[half..];
    let after = |pattern: &str| tail.rfind(pattern).map(|at| at + pattern.len());
    after("\n\n")
        .max(after("\n\r\n"))
        .or_else(|| after("\n"))
        .or_else(|| sentence_end(tail))
        .or_else(|| after(" "))
        .map_or(window.len(), |at| half + at)
}

/// The position after the last `.`, `!`, or `?` that is followed by whitespace.
fn sentence_end(text: &str) -> Option<usize> {
    let mut following = None;
    for (at, c) in text.char_indices().rev() {
        if matches!(c, '.' | '!' | '?')
            && let Some(space) = following.filter(|next: &char| next.is_whitespace())
        {
            return Some(at + c.len_utf8() + space.len_utf8());
        }
        following = Some(c);
    }
    None
}
