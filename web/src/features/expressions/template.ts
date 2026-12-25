/**
 * Template parsing for text mixed with `{{ }}` expressions.
 *
 * The scanner mirrors `parse_template` in `crates/script/src/template.rs`, so the
 * editor reports the same boundaries the engine uses. It tracks JavaScript strings,
 * template literals, comments, regular expressions, and nested braces instead of
 * matching braces with a regular expression. Positions are UTF-16 indices, as
 * CodeMirror uses.
 */

export type TemplatePart =
  | { kind: "text"; from: number; to: number }
  | {
      kind: "expression";
      /** Start of the opening `{{`. */
      from: number;
      /** End just after the closing `}}`, or the end of the text when unclosed. */
      to: number;
      /** Start of the expression source, just after `{{`. */
      contentFrom: number;
      /** End of the expression source, at the closing `}}` or the end of the text. */
      contentTo: number;
      /** The source between `{{` and `}}`. */
      source: string;
      /** True when the closing `}}` is missing. */
      open: boolean;
    };

export interface TemplateError {
  message: string;
  from: number;
  to: number;
}

export interface ParsedTemplate {
  parts: TemplatePart[];
  errors: TemplateError[];
}

export const UNCLOSED_MESSAGE = "Unclosed template expression: missing closing '}}'";
export const EMPTY_MESSAGE = "Template expression cannot be empty";

const isIdentStart = (char: string) => /[A-Za-z_$]/.test(char) || char.charCodeAt(0) >= 0x80;
const isIdentContinue = (char: string) => /[A-Za-z0-9_$]/.test(char) || char.charCodeAt(0) >= 0x80;
const isDigit = (char: string) => char >= "0" && char <= "9";

const REGEX_KEYWORDS = new Set([
  "return",
  "throw",
  "case",
  "delete",
  "void",
  "typeof",
  "yield",
  "await",
  "instanceof",
  "in",
  "of",
  "new",
  "else",
  "do",
]);

class ExprScanner {
  pos: number;
  private readonly stack: ("brace" | "template")[] = [];
  private regexAllowed = true;
  private prevWasDot = false;

  constructor(
    private readonly text: string,
    start: number,
  ) {
    this.pos = start;
  }

  private peek(offset = 0): string | undefined {
    return this.text[this.pos + offset];
  }

  private bump(): string | undefined {
    const char = this.text[this.pos];
    if (char === undefined) return undefined;
    this.pos += 1;
    return char;
  }

  /** Scans until the closing `}}` at brace depth zero. Returns the index of its first `}`, or null. */
  scanUntilClose(): number | null {
    while (this.pos < this.text.length) {
      const char = this.peek();
      if (char === undefined) break;
      if (char === " " || char === "\t" || char === "\r" || char === "\n") {
        this.bump();
        continue;
      }
      if (char === "'" || char === '"') {
        if (!this.skipString(char)) return null;
        this.regexAllowed = false;
        this.prevWasDot = false;
        continue;
      }
      if (char === "`") {
        this.bump();
        this.prevWasDot = false;
        if (!this.scanTemplateText()) return null;
        continue;
      }
      if (char === "/") {
        const next = this.peek(1);
        if (next === "/") {
          this.skipLineComment();
        } else if (next === "*") {
          if (!this.skipBlockComment()) return null;
        } else if (this.regexAllowed) {
          if (!this.skipRegex()) return null;
          this.regexAllowed = false;
          this.prevWasDot = false;
        } else {
          this.bump();
          if (this.peek() === "=") this.bump();
          this.regexAllowed = true;
          this.prevWasDot = false;
        }
        continue;
      }
      if (char === ".") {
        this.bump();
        this.regexAllowed = false;
        this.prevWasDot = true;
        continue;
      }
      if (char === "{") {
        this.bump();
        this.stack.push("brace");
        this.regexAllowed = true;
        this.prevWasDot = false;
        continue;
      }
      if (char === "}") {
        this.prevWasDot = false;
        const kind = this.stack.pop();
        if (kind !== undefined) {
          this.bump();
          if (kind === "brace") {
            this.regexAllowed = false;
          } else if (!this.scanTemplateText()) {
            return null;
          }
        } else if (this.peek(1) === "}") {
          const close = this.pos;
          this.bump();
          this.bump();
          return close;
        } else {
          // A stray single `}` inside the expression; JavaScript will report it.
          this.bump();
          this.regexAllowed = false;
        }
        continue;
      }
      if ("([,;:?=!~&|^<>*%".includes(char)) {
        this.bump();
        this.regexAllowed = true;
        this.prevWasDot = false;
        continue;
      }
      if (char === "+" || char === "-") {
        this.bump();
        if (this.peek() === char) this.bump();
        else this.regexAllowed = true;
        this.prevWasDot = false;
        continue;
      }
      if (char === ")" || char === "]") {
        this.bump();
        this.regexAllowed = false;
        this.prevWasDot = false;
        continue;
      }
      if (isDigit(char)) {
        this.skipNumber();
        this.regexAllowed = false;
        this.prevWasDot = false;
        continue;
      }
      if (isIdentStart(char)) {
        const start = this.pos;
        this.skipIdent();
        const word = this.text.slice(start, this.pos);
        this.regexAllowed = !this.prevWasDot && REGEX_KEYWORDS.has(word);
        this.prevWasDot = false;
        continue;
      }
      this.bump();
      this.prevWasDot = false;
    }
    return null;
  }

  private skipString(quote: string): boolean {
    this.bump();
    while (this.pos < this.text.length) {
      const char = this.bump();
      if (char === "\\") {
        if (this.bump() === undefined) return false;
      } else if (char === quote) {
        return true;
      }
    }
    return false;
  }

  private skipLineComment() {
    this.bump();
    this.bump();
    while (this.pos < this.text.length) {
      if (this.bump() === "\n") break;
    }
  }

  private skipBlockComment(): boolean {
    this.bump();
    this.bump();
    while (this.pos < this.text.length) {
      if (this.bump() === "*" && this.peek() === "/") {
        this.bump();
        return true;
      }
    }
    return false;
  }

  private skipRegex(): boolean {
    this.bump();
    let inClass = false;
    while (this.pos < this.text.length) {
      const char = this.bump();
      if (char === "\\") {
        if (this.bump() === undefined) return false;
      } else if (char === "[") {
        inClass = true;
      } else if (char === "]") {
        inClass = false;
      } else if (char === "/" && !inClass) {
        while (this.peek() !== undefined && /[A-Za-z]/.test(this.peek()!)) this.bump();
        return true;
      } else if (char === "\n") {
        return false;
      }
    }
    return false;
  }

  /** Scans a backtick body until the closing backtick or an embedded `${`. */
  private scanTemplateText(): boolean {
    while (this.pos < this.text.length) {
      const char = this.bump();
      if (char === "\\") {
        if (this.bump() === undefined) return false;
      } else if (char === "`") {
        this.regexAllowed = false;
        return true;
      } else if (char === "$" && this.peek() === "{") {
        this.bump();
        this.stack.push("template");
        this.regexAllowed = true;
        return true;
      }
    }
    return false;
  }

  private skipNumber() {
    while (this.pos < this.text.length) {
      const char = this.peek()!;
      if (/[A-Za-z0-9_.]/.test(char)) this.bump();
      else break;
    }
  }

  private skipIdent() {
    while (this.pos < this.text.length && isIdentContinue(this.peek()!)) this.bump();
  }
}

/** Splits text into literal and `{{ }}` expression parts, as the engine does. */
export function parseTemplate(text: string): ParsedTemplate {
  const parts: TemplatePart[] = [];
  const errors: TemplateError[] = [];
  let pos = 0;
  let literalStart = 0;

  while (pos < text.length) {
    const open = text.indexOf("{{", pos);
    if (open < 0) break;
    if (open > literalStart) parts.push({ kind: "text", from: literalStart, to: open });

    const scanner = new ExprScanner(text, open + 2);
    const close = scanner.scanUntilClose();
    if (close === null) {
      errors.push({ message: UNCLOSED_MESSAGE, from: open, to: Math.min(open + 2, text.length) });
      parts.push({
        kind: "expression",
        from: open,
        to: text.length,
        contentFrom: open + 2,
        contentTo: text.length,
        source: text.slice(open + 2),
        open: true,
      });
      literalStart = text.length;
      break;
    }

    const source = text.slice(open + 2, close);
    const end = close + 2;
    if (source.trim() === "") {
      errors.push({ message: EMPTY_MESSAGE, from: open, to: end });
    }
    parts.push({
      kind: "expression",
      from: open,
      to: end,
      contentFrom: open + 2,
      contentTo: close,
      source,
      open: false,
    });
    pos = end;
    literalStart = end;
  }

  if (literalStart < text.length) parts.push({ kind: "text", from: literalStart, to: text.length });
  return { parts, errors };
}

export type ExpressionSegment = Extract<TemplatePart, { kind: "expression" }>;

/** The expression whose source contains `pos`, if the cursor is inside one. */
export function expressionAt(text: string, pos: number): ExpressionSegment | null {
  for (const part of parseTemplate(text).parts) {
    if (part.kind !== "expression") continue;
    if (pos >= part.contentFrom && pos <= part.contentTo) return part;
  }
  return null;
}

/** The path-like token before the cursor inside an expression, such as `$json.customer`. */
export function pathToken(source: string, cursor: number): { start: number; text: string } {
  const before = source.slice(0, Math.max(0, Math.min(cursor, source.length)));
  let tokenStart = 0;
  let depth = 0;
  let quote: string | null = null;

  for (let i = 0; i < before.length; i++) {
    const char = before[i]!;
    if (quote !== null) {
      if (char === "\\") {
        i++;
      } else if (char === quote) {
        quote = null;
        if (depth === 0) tokenStart = i + 1;
      }
      continue;
    }
    if (char === '"' || char === "'" || char === "`") {
      if (depth === 0) tokenStart = i + 1;
      quote = char;
      continue;
    }
    if (char === "[") {
      depth++;
      continue;
    }
    if (char === "]") {
      if (depth > 0) depth--;
      continue;
    }
    if (depth > 0) continue;
    if (/[A-Za-z0-9_$.]/.test(char)) continue;
    tokenStart = i + 1;
  }

  return { start: tokenStart, text: before.slice(tokenStart) };
}
