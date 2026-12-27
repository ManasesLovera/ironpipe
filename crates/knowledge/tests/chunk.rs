//! Chunk sizes, break preference, and overlap.

use ironpipe_knowledge::chunk;

fn chars(text: &str) -> usize {
    text.chars().count()
}

/// Removes the overlap and joins the chunks back.
fn rejoin(chunks: &[String]) -> String {
    let mut text = chunks.first().cloned().unwrap_or_default();
    for chunk in chunks.iter().skip(1) {
        text.extend(chunk.chars().skip(100));
    }
    text
}

#[test]
fn short_and_blank_input() {
    assert!(chunk("").is_empty());
    assert!(chunk(" \n\t ").is_empty());
    assert!(chunk(&" ".repeat(5_000)).is_empty());
    assert_eq!(chunk("hi"), ["hi"]);
    let exact = "é".repeat(1_000);
    assert_eq!(chunk(&exact), [exact.as_str()]);
}

#[test]
fn long_words_are_cut_between_characters_with_overlap() {
    let text: String = "aé€🎉".chars().cycle().take(2_500).collect();
    let chunks = chunk(&text);
    assert_eq!(
        chunks.iter().map(|c| chars(c)).collect::<Vec<_>>(),
        [1_000, 1_000, 700]
    );
    for pair in chunks.windows(2) {
        let tail: String = pair[0].chars().skip(900).collect();
        assert!(pair[1].starts_with(&tail));
    }
    assert_eq!(rejoin(&chunks), text);
}

#[test]
fn breaks_prefer_paragraphs_then_lines_sentences_and_spaces() {
    // Each case has a preferred break at 600 and a weaker one at 800.
    for (preferred, weaker) in [
        ("\n\n", "\n"),
        ("\r\n\r\n", "\n"),
        ("\n", ". "),
        ("? ", " "),
        (" ", ""),
    ] {
        let text = format!(
            "{}{preferred}{}{weaker}{}",
            "a".repeat(600),
            "b".repeat(200),
            "c".repeat(600)
        );
        let chunks = chunk(&text);
        assert!(chunks[0].ends_with(preferred), "{preferred:?}");
        assert_eq!(chars(&chunks[0]), 600 + chars(preferred));
        assert_eq!(rejoin(&chunks), text);
    }
}

#[test]
fn early_breaks_are_ignored() {
    let text = format!("a\n\n{}", "b".repeat(2_000));
    let chunks = chunk(&text);
    assert_eq!(chars(&chunks[0]), 1_000);
    assert_eq!(rejoin(&chunks), text);
}
