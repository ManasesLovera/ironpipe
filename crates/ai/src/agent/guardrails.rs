//! Local guardrail rules. Matched values are never logged.

use std::{ops::Range, sync::LazyLock};

use ironpipe_core::{GuardrailAction, GuardrailSet, UrlMode, UrlRule};
use regex::{Regex, RegexBuilder};
use url::{Host, Url};

const REDACTED: &str = "[redacted]";

/// A base list of explicit words. Matching is by substring, so none is part of a common word.
const NSFW_WORDS: &[&str] = &[
    "porn",
    "blowjob",
    "handjob",
    "cumshot",
    "gangbang",
    "deepthroat",
    "masturbat",
    "hardcore sex",
    "explicit sex",
    "nude photo",
    "fuck",
];

/// Compiles a pattern that is part of this file.
fn fixed(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)] // Constant patterns, each one covered by a test.
    Regex::new(pattern).expect("valid built-in pattern")
}

static JAILBREAK: LazyLock<Regex> = LazyLock::new(|| {
    fixed(concat!(
        r"(?i)\b(?:",
        r"(?:ignore|disregard|forget)\s+(?:(?:all|any|the|your|of)\s+)*",
        r"(?:previous|prior|above|earlier)\s+(?:instructions|prompts|rules)",
        r"|(?:reveal|show|print|repeat)\s+(?:me\s+)?(?:your|the)\s+",
        r"(?:system|hidden|initial)\s+(?:prompt|instructions)",
        r"|you\s+are\s+now\s+(?:dan\b|in\s+developer\s+mode)",
        r"|do\s+anything\s+now",
        r"|(?:disable|bypass|ignore|turn\s+off)\s+(?:all\s+)?your\s+",
        r"(?:safety|guidelines|guardrails|filters)",
        r")",
    ))
});
static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}"));
static CARD: LazyLock<Regex> = LazyLock::new(|| fixed(r"\b\d(?:[ -]?\d){12,18}\b"));
static SSN: LazyLock<Regex> = LazyLock::new(|| fixed(r"\b\d{3}-\d{2}-\d{4}\b"));
static PHONE: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"\+?(?:\(\d{1,4}\)|\d)(?:[ .\-]?(?:\(\d{1,4}\)|\d))*"));
static DATE_OR_IP: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"^(?:\d{4}[-.]\d{2}[-.]\d{2}|\d{1,3}(?:\.\d{1,3}){3})$"));
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    fixed(concat!(
        r"\bsk-[A-Za-z0-9_\-]{8,}",
        r"|\bAKIA[0-9A-Z]{16}",
        r"|\bghp_[A-Za-z0-9]{10,}",
        r"|\bxoxb-[A-Za-z0-9\-]{8,}",
        r"|\bAIza[0-9A-Za-z_\-]{20,}",
        r"|-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
    ))
});
static URL_START: LazyLock<Regex> = LazyLock::new(|| fixed(r"(?i)https?://"));

/// Why a text is blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Block {
    /// Longer than `max_chars`.
    TooLong(u32),
    /// Any other rule.
    Rule,
}

/// The outcome of the local rules.
#[derive(Debug)]
pub(crate) struct Verdict {
    /// The text with personal data, secrets, and redacted keywords removed. It is safe to
    /// store even when the text is blocked.
    pub text: String,
    pub block: Option<Block>,
}

/// Whether any local rule is on, so output has to be checked before it is sent.
pub(crate) fn is_active(set: &GuardrailSet) -> bool {
    set.blocked_keywords.enabled
        || set.jailbreak.enabled
        || set.nsfw.enabled
        || set.pii.enabled
        || set.secrets.enabled
        || set.url_control.enabled
        || set.max_chars > 0
}

/// A case-insensitive matcher for literal words; `None` without any word.
fn words<'a>(words: impl Iterator<Item = &'a str>) -> Result<Option<Regex>, regex::Error> {
    let mut escaped: Vec<String> = words
        .filter(|word| !word.is_empty())
        .map(regex::escape)
        .collect();
    if escaped.is_empty() {
        return Ok(None);
    }
    // Longest first, so a word is not left half redacted by a shorter one.
    escaped.sort_by_key(|word| std::cmp::Reverse(word.len()));
    RegexBuilder::new(&escaped.join("|"))
        .case_insensitive(true)
        .build()
        .map(Some)
}

fn digits(text: &str) -> impl Iterator<Item = u32> + '_ {
    text.chars().filter_map(|c| c.to_digit(10))
}

fn luhn(text: &str) -> bool {
    let all: Vec<u32> = digits(text).collect();
    let sum: u32 = all
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| match (i % 2, d * 2) {
            (0, _) => d,
            (_, double) if double > 9 => double - 9,
            (_, double) => double,
        })
        .sum();
    (13..=19).contains(&all.len()) && sum.is_multiple_of(10)
}

fn is_phone(text: &str) -> bool {
    (7..=15).contains(&digits(text).count()) && !DATE_OR_IP.is_match(text)
}

fn phones(text: &str, spans: &mut Vec<Range<usize>>) {
    for found in PHONE.find_iter(text) {
        // Digits inside an identifier are not a phone number.
        let before = text[..found.start()].chars().next_back();
        let after = text[found.end()..].chars().next();
        if before.is_some_and(char::is_alphanumeric) || after.is_some_and(char::is_alphanumeric) {
            continue;
        }
        if is_phone(found.as_str()) {
            spans.push(found.range());
        } else if digits(found.as_str()).count() > 15 {
            // Several numbers in a row.
            let mut start = found.start();
            for part in found.as_str().split(' ') {
                if is_phone(part) {
                    spans.push(start..start + part.len());
                }
                start += part.len() + 1;
            }
        }
    }
}

fn pii(text: &str) -> Vec<Range<usize>> {
    let mut spans: Vec<Range<usize>> = EMAIL
        .find_iter(text)
        .chain(SSN.find_iter(text))
        .chain(CARD.find_iter(text).filter(|found| luhn(found.as_str())))
        .map(|found| found.range())
        .collect();
    phones(text, &mut spans);
    spans
}

fn redact(text: &str, mut spans: Vec<Range<usize>>) -> String {
    spans.sort_by_key(|span| span.start);
    let mut out = String::with_capacity(text.len());
    let mut end = 0;
    for span in spans {
        if span.start >= end {
            out.push_str(&text[end..span.start]);
            out.push_str(REDACTED);
        }
        end = end.max(span.end);
    }
    out.push_str(&text[end..]);
    out
}

/// The host as `Url` writes it, so that listed and found names compare equal.
fn normalize_host(host: &str) -> String {
    let host = host.trim_end_matches('.');
    Host::parse(host).map_or_else(|_| host.to_lowercase(), |parsed| parsed.to_string())
}

fn url_blocked(text: &str, rule: &UrlRule) -> bool {
    let domains: Vec<String> = rule.domains.iter().map(|d| normalize_host(d)).collect();
    let allow = rule.mode == UrlMode::Allow;
    URL_START.find_iter(text).any(|start| {
        let rest = &text[start.start()..];
        let end = rest
            .find(|c: char| c.is_whitespace() || "<>\"'`|,".contains(c))
            .unwrap_or(rest.len());
        let candidate = rest[..end].trim_end_matches(['.', ';', ':', '!', '?', ')', ']', '}', '*']);
        let url = Url::parse(candidate).ok();
        let Some(host) = url.as_ref().and_then(Url::host_str) else {
            // An address that cannot be read is not on the allow list.
            return allow && candidate.len() > start.len();
        };
        let host = normalize_host(host);
        let listed = domains.iter().any(|domain| {
            host.strip_suffix(domain.as_str())
                .is_some_and(|head| head.is_empty() || head.ends_with('.'))
        });
        listed != allow
    })
}

/// Applies every local rule of one direction.
pub(crate) fn check(input: &str, set: &GuardrailSet) -> Verdict {
    let mut blocked = false;
    let mut spans = Vec::new();

    if set.jailbreak.enabled {
        blocked |= JAILBREAK.is_match(input);
    }
    if set.nsfw.enabled {
        let custom = set.nsfw.words.iter().map(String::as_str);
        // A list that cannot be compiled blocks rather than lets everything through.
        blocked |= words(NSFW_WORDS.iter().copied().chain(custom))
            .map_or(true, |re| re.is_some_and(|re| re.is_match(input)));
    }
    if set.blocked_keywords.enabled {
        match words(set.blocked_keywords.words.iter().map(String::as_str)) {
            Ok(Some(re)) => {
                if set.blocked_keywords.action == GuardrailAction::Block {
                    blocked |= re.is_match(input);
                } else {
                    spans.extend(re.find_iter(input).map(|found| found.range()));
                }
            }
            Ok(None) => {}
            Err(_) => blocked = true,
        }
    }
    if set.pii.enabled {
        let found = pii(input);
        blocked |= set.pii.action == GuardrailAction::Block && !found.is_empty();
        spans.extend(found);
    }
    if set.secrets.enabled {
        let found: Vec<_> = SECRET.find_iter(input).map(|found| found.range()).collect();
        blocked |= set.secrets.action == GuardrailAction::Block && !found.is_empty();
        spans.extend(found);
    }
    if set.url_control.enabled {
        blocked |= url_blocked(input, &set.url_control);
    }

    let too_long = set.max_chars > 0 && input.chars().count() > set.max_chars as usize;
    Verdict {
        text: redact(input, spans),
        block: if too_long {
            Some(Block::TooLong(set.max_chars))
        } else {
            blocked.then_some(Block::Rule)
        },
    }
}
