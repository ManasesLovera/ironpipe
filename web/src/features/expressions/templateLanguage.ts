/** Highlighting for text mixed with `{{ }}` expressions, including the JavaScript inside. */
import { StreamLanguage, type StreamParser } from "@codemirror/language";
import { tags } from "@lezer/highlight";

export interface TemplateState {
  mode: "text" | "expression";
  depth: number;
  quote: "" | "'" | '"' | "`";
  blockComment: boolean;
  regexAllowed: boolean;
  prevWasDot: boolean;
}

const KEYWORDS = new Set([
  "break", "case", "catch", "class", "const", "continue", "debugger", "default", "delete", "do",
  "else", "export", "extends", "finally", "for", "function", "if", "import", "in", "instanceof",
  "let", "new", "return", "super", "switch", "this", "throw", "try", "typeof", "var", "void",
  "while", "with", "yield", "await", "static", "async", "of", "from", "as",
]);
const ATOMS = new Set(["true", "false", "null", "undefined", "NaN", "Infinity"]);
const REGEX_BEFORE = new Set([
  "return", "throw", "case", "delete", "void", "typeof", "yield", "await", "instanceof", "in", "of",
  "new", "else", "do",
]);

const startState = (): TemplateState => ({
  mode: "text",
  depth: 0,
  quote: "",
  blockComment: false,
  regexAllowed: true,
  prevWasDot: false,
});

const copyState = (state: TemplateState): TemplateState => ({ ...state });
const isIdentStart = (char: string | undefined) =>
  char !== undefined && (/[A-Za-z_$]/.test(char) || char.charCodeAt(0) >= 0x80);
const isIdentContinue = (char: string | undefined) =>
  char !== undefined && (/[A-Za-z0-9_$]/.test(char) || char.charCodeAt(0) >= 0x80);

function readQuoted(stream: { next(): string | void; peek(): string | undefined; eol(): boolean }, state: TemplateState, quote: string) {
  let escaped = false;
  while (!stream.eol()) {
    const char = stream.next();
    if (escaped) {
      escaped = false;
    } else if (char === "\\") {
      escaped = true;
    } else if (char === quote) {
      state.quote = "";
      break;
    }
  }
  // Plain strings do not span lines; a backtick template literal may.
  if (stream.eol() && quote !== "`") state.quote = "";
}

function readRegex(stream: { next(): string | void; peek(): string | undefined; eol(): boolean }) {
  let inClass = false;
  let escaped = false;
  while (!stream.eol()) {
    const char = stream.next();
    if (escaped) {
      escaped = false;
    } else if (char === "\\") {
      escaped = true;
    } else if (char === "[") {
      inClass = true;
    } else if (char === "]") {
      inClass = false;
    } else if (char === "/" && !inClass) {
      while (stream.peek() !== undefined && /[A-Za-z]/.test(stream.peek()!)) stream.next();
      return;
    }
  }
}

export const templateStreamParser = {
  startState,
  copyState,
  token(stream, state) {
    if (state.mode === "text") {
      if (stream.match("{{")) {
        state.mode = "expression";
        state.depth = 0;
        state.regexAllowed = true;
        state.prevWasDot = false;
        return "template-brace";
      }
      let consumed = false;
      while (!stream.eol()) {
        if (stream.peek() === "{" && stream.string[stream.pos + 1] === "{") break;
        stream.next();
        consumed = true;
      }
      if (!consumed) stream.next();
      return "content";
    }

    if (state.blockComment) {
      while (!stream.eol()) {
        if (stream.next() === "*" && stream.peek() === "/") {
          stream.next();
          state.blockComment = false;
          break;
        }
      }
      return "comment";
    }

    if (state.quote) {
      readQuoted(stream, state, state.quote);
      state.regexAllowed = false;
      state.prevWasDot = false;
      return "string";
    }

    if (stream.eatSpace()) return null;

    if (state.depth === 0 && stream.match("}}")) {
      state.mode = "text";
      state.regexAllowed = true;
      state.prevWasDot = false;
      return "template-brace";
    }

    if (stream.match("//")) {
      stream.skipToEnd();
      return "comment";
    }
    if (stream.match("/*")) {
      state.blockComment = true;
      return "comment";
    }

    const char = stream.peek();
    if (char === '"' || char === "'" || char === "`") {
      stream.next();
      state.quote = char;
      readQuoted(stream, state, char);
      state.regexAllowed = false;
      state.prevWasDot = false;
      return "string";
    }

    if (char === "{" || char === "}") {
      stream.next();
      if (char === "{") {
        state.depth++;
      } else if (state.depth > 0) {
        state.depth--;
        state.regexAllowed = false;
        state.prevWasDot = false;
        return "brace";
      } else {
        // A single stray `}` where `}}` was expected.
        return "invalid";
      }
      state.regexAllowed = true;
      state.prevWasDot = false;
      return "brace";
    }

    if (char === "/" && state.regexAllowed) {
      stream.next();
      readRegex(stream);
      state.regexAllowed = false;
      state.prevWasDot = false;
      return "regexp";
    }

    if (char !== undefined && /[0-9]/.test(char)) {
      while (!stream.eol() && /[A-Za-z0-9_.]/.test(stream.peek() ?? "")) stream.next();
      state.regexAllowed = false;
      state.prevWasDot = false;
      return "number";
    }

    if (isIdentStart(char)) {
      const previous = stream.string[stream.pos - 1];
      stream.next();
      while (isIdentContinue(stream.peek())) stream.next();
      const word = stream.string.slice(stream.start, stream.pos);
      if (word.startsWith("$")) {
        state.regexAllowed = false;
        state.prevWasDot = false;
        return "special-variable";
      }
      if (ATOMS.has(word)) {
        state.regexAllowed = false;
        state.prevWasDot = false;
        return "atom";
      }
      if (KEYWORDS.has(word)) {
        state.regexAllowed = REGEX_BEFORE.has(word);
        state.prevWasDot = false;
        return "keyword";
      }
      if (previous === ".") {
        state.regexAllowed = false;
        state.prevWasDot = false;
        return "property";
      }
      state.regexAllowed = false;
      state.prevWasDot = false;
      return "variable";
    }

    if (char !== undefined && /[([,;:?=!~&|^<>*%]/.test(char)) {
      stream.next();
      state.regexAllowed = true;
      state.prevWasDot = false;
      return "operator";
    }
    if (char === "+" || char === "-") {
      stream.next();
      if (stream.peek() === char) stream.next();
      else state.regexAllowed = true;
      state.prevWasDot = false;
      return "operator";
    }
    if (char === ")" || char === "]") {
      stream.next();
      state.regexAllowed = false;
      state.prevWasDot = false;
      return "operator";
    }
    if (char === ".") {
      stream.next();
      state.regexAllowed = false;
      state.prevWasDot = true;
      return "operator";
    }

    stream.next();
    state.prevWasDot = false;
    return "operator";
  },
  tokenTable: {
    content: tags.content,
    "template-brace": tags.meta,
    "special-variable": tags.special(tags.variableName),
    variable: tags.variableName,
    property: tags.propertyName,
    keyword: tags.keyword,
    atom: tags.atom,
    string: tags.string,
    number: tags.number,
    comment: tags.comment,
    regexp: tags.regexp,
    operator: tags.operator,
    brace: tags.brace,
    invalid: tags.invalid,
  },
  languageData: {
    commentTokens: { line: "//", block: { open: "/*", close: "*/" } },
  },
} satisfies StreamParser<TemplateState>;

export const templateLanguage = StreamLanguage.define(templateStreamParser);
