//! Hand-written parser for `{{ }}` template strings.
//!
//! Tracks JavaScript strings, comments, regular expression literals, brace nesting,
//! and template literals (including nested `${ ... }` expressions) without using
//! regular expressions.

use ironpipe_core::{ScriptError, ScriptErrorKind};

/// A piece of a parsed template string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TemplatePart<'a> {
    /// Verbatim text outside `{{ }}`.
    Literal(&'a str),
    /// A JavaScript expression inside `{{ ... }}`, with its 1-based start position
    /// in the original template string.
    Expression {
        source: &'a str,
        line: u32,
        column: u32,
    },
}

/// Parses a template string into literal and expression parts.
///
/// # Errors
///
/// Returns [`ScriptErrorKind::Syntax`] with a 1-based line and column when an opening
/// `{{` is not closed by a matching `}}`, or when an expression is empty.
pub(crate) fn parse_template(input: &str) -> Result<Vec<TemplatePart<'_>>, ScriptError> {
    let mut parts = Vec::new();
    let bytes = input.as_bytes();
    let mut pos = 0usize;
    let mut lit_start = 0usize;
    let mut line = 1u32;
    let mut col = 1u32;

    while pos < bytes.len() {
        if bytes[pos] == b'{' && bytes.get(pos + 1) == Some(&b'{') {
            if pos > lit_start {
                parts.push(TemplatePart::Literal(&input[lit_start..pos]));
            }
            let open_line = line;
            let open_col = col;
            // Skip opening `{{`.
            pos += 2;
            col = col.saturating_add(2);
            let expr_start = pos;
            let expr_line = line;
            let expr_col = col;

            let mut lexer = ExprLexer::new(bytes, pos, line, col);
            let close_pos = lexer.scan_until_close().ok_or_else(|| ScriptError {
                kind: ScriptErrorKind::Syntax,
                message: "Unclosed template expression: missing closing '}}'".to_owned(),
                line: Some(open_line),
                column: Some(open_col),
                logs: Vec::new(),
            })?;

            let source = &input[expr_start..close_pos];
            if source.trim().is_empty() {
                return Err(ScriptError {
                    kind: ScriptErrorKind::Syntax,
                    message: "Template expression cannot be empty".to_owned(),
                    line: Some(open_line),
                    column: Some(open_col),
                    logs: Vec::new(),
                });
            }

            parts.push(TemplatePart::Expression {
                source,
                line: expr_line,
                column: expr_col,
            });

            pos = lexer.pos;
            line = lexer.line;
            col = lexer.col;
            lit_start = pos;
        } else {
            advance_one(input, &mut pos, &mut line, &mut col);
        }
    }

    if lit_start < bytes.len() {
        parts.push(TemplatePart::Literal(&input[lit_start..]));
    }

    Ok(parts)
}

/// Returns the single expression if the template contains only one expression part
/// and no literal text.
pub(crate) fn as_single_expression<'a>(parts: &[TemplatePart<'a>]) -> Option<(&'a str, u32, u32)> {
    match parts {
        [
            TemplatePart::Expression {
                source,
                line,
                column,
            },
        ] => Some((source, *line, *column)),
        _ => None,
    }
}

fn advance_one(input: &str, pos: &mut usize, line: &mut u32, col: &mut u32) {
    let Some(ch) = input[*pos..].chars().next() else {
        return;
    };
    *pos += ch.len_utf8();
    if ch == '\n' {
        *line = line.saturating_add(1);
        *col = 1;
    } else {
        *col = col.saturating_add(1);
    }
}

/// Lightweight JavaScript lexer state used to locate the matching `}}` of a
/// template expression without being fooled by strings, comments, regex literals,
/// object braces, or nested template literals.
struct ExprLexer<'a> {
    bytes: &'a [u8],
    pos: usize,
    line: u32,
    col: u32,
    /// Stack of open contexts:
    /// - `Brace` tracks normal `{` inside an expression.
    /// - `TemplateExpr` tracks `${` inside a template literal.
    stack: Vec<BraceKind>,
    /// Whether `/` at the current position begins a regex literal rather than division.
    regex_allowed: bool,
    /// Whether the previous significant token was `.` (for member names like `$json.in`).
    prev_was_dot: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BraceKind {
    Brace,
    TemplateExpr,
}

impl<'a> ExprLexer<'a> {
    fn new(bytes: &'a [u8], pos: usize, line: u32, col: u32) -> Self {
        Self {
            bytes,
            pos,
            line,
            col,
            stack: Vec::new(),
            regex_allowed: true,
            prev_was_dot: false,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = *self.bytes.get(self.pos)?;
        self.pos += 1;
        if b == b'\n' {
            self.line = self.line.saturating_add(1);
            self.col = 1;
        } else if b < 0x80 || (b & 0xC0) == 0xC0 {
            // Count UTF-8 leading bytes (and ASCII) as one column.
            self.col = self.col.saturating_add(1);
        }
        Some(b)
    }

    /// Scans until the closing `}}` at brace depth 0. Returns the byte offset of
    /// the first `}` of the closing `}}`, leaving `self.pos` right after `}}`.
    fn scan_until_close(&mut self) -> Option<usize> {
        while let Some(b) = self.peek() {
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => {
                    self.bump();
                }
                b'\'' | b'"' => {
                    self.skip_string(b)?;
                    self.regex_allowed = false;
                    self.prev_was_dot = false;
                }
                b'`' => {
                    self.bump();
                    self.prev_was_dot = false;
                    self.scan_template_text()?;
                }
                b'/' => match self.peek_at(1) {
                    Some(b'/') => {
                        self.skip_line_comment();
                    }
                    Some(b'*') => {
                        self.skip_block_comment()?;
                    }
                    _ if self.regex_allowed => {
                        self.skip_regex()?;
                        self.regex_allowed = false;
                        self.prev_was_dot = false;
                    }
                    _ => {
                        self.bump();
                        if self.peek() == Some(b'=') {
                            self.bump();
                        }
                        self.regex_allowed = true;
                        self.prev_was_dot = false;
                    }
                },
                b'.' => {
                    self.bump();
                    self.regex_allowed = false;
                    self.prev_was_dot = true;
                }
                b'{' => {
                    self.bump();
                    self.stack.push(BraceKind::Brace);
                    self.regex_allowed = true;
                    self.prev_was_dot = false;
                }
                b'}' => {
                    self.prev_was_dot = false;
                    if let Some(kind) = self.stack.pop() {
                        self.bump();
                        match kind {
                            BraceKind::Brace => {
                                self.regex_allowed = false;
                            }
                            BraceKind::TemplateExpr => {
                                // Resume scanning the enclosing template literal.
                                self.scan_template_text()?;
                            }
                        }
                    } else if self.peek_at(1) == Some(b'}') {
                        let close_pos = self.pos;
                        self.bump();
                        self.bump();
                        return Some(close_pos);
                    } else {
                        // Stray single `}` inside expression; consume and let JS report syntax error.
                        self.bump();
                        self.regex_allowed = false;
                    }
                }
                b'(' | b'[' | b',' | b';' | b':' | b'?' | b'=' | b'!' | b'~' | b'&' | b'|'
                | b'^' | b'<' | b'>' | b'*' | b'%' => {
                    self.bump();
                    self.regex_allowed = true;
                    self.prev_was_dot = false;
                }
                b'+' | b'-' => {
                    self.bump();
                    if self.peek() == Some(b) {
                        // `++` or `--`: keep `regex_allowed` conservative (after postfix, usually false,
                        // but before prefix, usually true; false is safer for `x++ / 2`).
                        self.bump();
                    } else {
                        self.regex_allowed = true;
                    }
                    self.prev_was_dot = false;
                }
                b')' | b']' => {
                    self.bump();
                    self.regex_allowed = false;
                    self.prev_was_dot = false;
                }
                b'0'..=b'9' => {
                    self.skip_number();
                    self.regex_allowed = false;
                    self.prev_was_dot = false;
                }
                b if is_ident_start(b) => {
                    let start = self.pos;
                    self.skip_ident();
                    let word = &self.bytes[start..self.pos];
                    self.regex_allowed = !self.prev_was_dot && is_regex_preceding_keyword(word);
                    self.prev_was_dot = false;
                }
                _ => {
                    self.bump();
                    self.prev_was_dot = false;
                }
            }
        }
        None
    }

    fn skip_string(&mut self, quote: u8) -> Option<()> {
        self.bump(); // opening quote
        while let Some(b) = self.bump() {
            if b == b'\\' {
                self.bump()?;
            } else if b == quote {
                return Some(());
            }
        }
        None
    }

    fn skip_line_comment(&mut self) {
        self.bump(); // '/'
        self.bump(); // '/'
        while let Some(b) = self.bump() {
            if b == b'\n' {
                break;
            }
        }
    }

    fn skip_block_comment(&mut self) -> Option<()> {
        self.bump(); // '/'
        self.bump(); // '*'
        while let Some(b) = self.bump() {
            if b == b'*' && self.peek() == Some(b'/') {
                self.bump();
                return Some(());
            }
        }
        None
    }

    fn skip_regex(&mut self) -> Option<()> {
        self.bump(); // opening '/'
        let mut in_class = false;
        while let Some(b) = self.bump() {
            match b {
                b'\\' => {
                    self.bump()?;
                }
                b'[' => in_class = true,
                b']' => in_class = false,
                b'/' if !in_class => {
                    // Consume regex flags (e.g. `gimsuy`).
                    while let Some(f) = self.peek() {
                        if f.is_ascii_alphabetic() {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    return Some(());
                }
                b'\n' => return None,
                _ => {}
            }
        }
        None
    }

    /// Scans the literal body of a backtick template literal until either the
    /// closing backtick or an embedded `${`.
    fn scan_template_text(&mut self) -> Option<()> {
        while let Some(b) = self.bump() {
            match b {
                b'\\' => {
                    self.bump()?;
                }
                b'`' => {
                    self.regex_allowed = false;
                    return Some(());
                }
                b'$' if self.peek() == Some(b'{') => {
                    self.bump(); // '{'
                    self.stack.push(BraceKind::TemplateExpr);
                    self.regex_allowed = true;
                    return Some(());
                }
                _ => {}
            }
        }
        None
    }

    fn skip_number(&mut self) {
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'.' {
                self.bump();
            } else {
                break;
            }
        }
    }

    fn skip_ident(&mut self) {
        while let Some(b) = self.peek() {
            if is_ident_continue(b) {
                self.bump();
            } else {
                break;
            }
        }
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b >= 0x80
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

fn is_regex_preceding_keyword(word: &[u8]) -> bool {
    matches!(
        word,
        b"return"
            | b"throw"
            | b"case"
            | b"delete"
            | b"void"
            | b"typeof"
            | b"yield"
            | b"await"
            | b"instanceof"
            | b"in"
            | b"of"
            | b"new"
            | b"else"
            | b"do"
    )
}
