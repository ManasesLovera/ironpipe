import { describe, expect, it } from "vitest";

import { adjustScriptTestMessage, problemLines, scriptProblems } from "./script";

describe("scriptProblems", () => {
  it("accepts valid scripts, including top-level return", () => {
    expect(scriptProblems("return { ok: true };")).toEqual([]);
    expect(scriptProblems("const x = $items.map((item) => item.name);\nreturn x;")).toEqual([]);
    expect(scriptProblems("")).toEqual([]);
  });

  it("reports the line and column of an error", () => {
    const problems = scriptProblems("const a = 1;\nconst b = {;\nreturn a;");
    expect(problems.length).toBeGreaterThan(0);
    expect(problems[0]?.line).toBe(2);
    expect(problems[0]?.column).toBeGreaterThan(1);
    expect(problemLines(problems)[0]).toMatch(/^Line 2: /);
  });

  it("reports an unfinished expression at its line", () => {
    const problems = scriptProblems("const a = 1;\nconst b = 2 +\nreturn a;");
    expect(problems.some((problem) => problem.line === 2 || problem.line === 3)).toBe(true);
  });

  it("lists one problem for an unbalanced block", () => {
    const problems = scriptProblems("if ($json.ok) {\n  return { ok: true };\n");
    expect(problems.length).toBeGreaterThan(0);
    expect(problemLines(problems).every((line) => /^Line \d+: /.test(line))).toBe(true);
  });
});

describe("adjustScriptTestMessage", () => {
  it("lowers the line the test wrapper adds while keeping the column", () => {
    expect(adjustScriptTestMessage("ReferenceError: nope is not defined (line 2, column 7)")).toBe(
      "ReferenceError: nope is not defined (line 1, column 7)",
    );
    expect(adjustScriptTestMessage("SyntaxError: Unexpected token (line 4)")).toBe(
      "SyntaxError: Unexpected token (line 3)",
    );
  });

  it("leaves messages without a position and line 1 alone", () => {
    expect(adjustScriptTestMessage("Script exceeded the time limit")).toBe("Script exceeded the time limit");
    expect(adjustScriptTestMessage("Error: inside the wrapper (line 1, column 1)")).toBe(
      "Error: inside the wrapper (line 1, column 1)",
    );
  });
});
