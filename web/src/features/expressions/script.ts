/** Syntax problems in JavaScript source, with their line numbers. */
import { javascriptLanguage } from "@codemirror/lang-javascript";

export interface ScriptProblem {
  /** 1-based line and column. */
  line: number;
  column: number;
  message: string;
  from: number;
  to: number;
}

function position(source: string, offset: number) {
  const before = source.slice(0, offset);
  const line = before.split("\n").length;
  const column = offset - before.lastIndexOf("\n");
  return { line, column };
}

/**
 * Parses the script with the same Lezer grammar the editor highlights, and
 * reports each error node once, by line and column.
 */
export function scriptProblems(source: string): ScriptProblem[] {
  if (!source.trim()) return [];
  const tree = javascriptLanguage.parser.parse(source);
  const problems: ScriptProblem[] = [];
  tree.iterate({
    enter(node) {
      if (!node.type.isError) return true;
      const from = Math.min(node.from, source.length);
      const to = Math.min(node.to, source.length);
      // Skip nested error nodes inside a larger one already reported.
      if (problems.some((problem) => from >= problem.from && to <= problem.to)) return false;
      const snippet = source.slice(from, Math.min(to, from + 24)).trim();
      const { line, column } = position(source, from);
      problems.push({
        from,
        to,
        line,
        column,
        message: snippet ? `Unexpected "${snippet}"` : "Unexpected end of script",
      });
      return false;
    },
  });
  return problems;
}

/** Formats problems for the summary under the editor. */
export function problemLines(problems: readonly ScriptProblem[]): string[] {
  return problems.map((problem) => `Line ${problem.line}: ${problem.message}`);
}

const POSITION_AT_END = /\(line (\d+)(, column \d+)?\)(\s*)$/;

/**
 * Maps the position the preview endpoint reports for the test wrapper back to
 * script lines. The wrapper adds one line before the script, so engine messages
 * point at one line past the script the editor shows.
 */
export function adjustScriptTestMessage(message: string): string {
  const match = POSITION_AT_END.exec(message);
  if (!match) return message;
  const line = Math.max(1, Number(match[1]) - 1);
  return `${message.slice(0, match.index)}(line ${line}${match[2] ?? ""})${match[3] ?? ""}`;
}
