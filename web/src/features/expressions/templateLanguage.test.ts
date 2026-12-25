import { StringStream } from "@codemirror/language";
import { describe, expect, it } from "vitest";

import { templateStreamParser } from "./templateLanguage";

function tokens(text: string) {
  const stream = new StringStream(text, 4, 4);
  const state = templateStreamParser.startState();
  const result: [string, string][] = [];
  let guard = 0;
  while (!stream.eol() && guard++ < 1000) {
    stream.start = stream.pos;
    const ok = templateStreamParser.token(stream, state);
    expect(stream.pos, `token made no progress at ${stream.start} in ${JSON.stringify(text)}`).toBeGreaterThan(stream.start);
    result.push([ok ?? "space", stream.string.slice(stream.start, stream.pos)]);
  }
  return { result, state };
}

describe("templateStreamParser", () => {
  it("marks text, delimiters, names, keywords, and properties", () => {
    const { result } = tokens("Hi {{ $json.name ? 'yes' : 2 }}");
    expect(result).toContainEqual(["content", "Hi "]);
    expect(result).toContainEqual(["template-brace", "{{"]);
    expect(result).toContainEqual(["special-variable", "$json"]);
    expect(result).toContainEqual(["operator", "."]);
    expect(result).toContainEqual(["property", "name"]);
    expect(result).toContainEqual(["string", "'yes'"]);
    expect(result).toContainEqual(["number", "2"]);
    expect(result).toContainEqual(["template-brace", "}}"]);
  });

  it("stays in the expression across braces and strings containing }}", () => {
    const { result, state } = tokens('{{ { a: "}}" }.a }} and {{ $steps.ticket.json.ticket }}');
    expect(state.mode).toBe("text");
    expect(result.filter(([token]) => token === "template-brace").map(([, text]) => text)).toEqual(["{{", "}}", "{{", "}}"]);
    expect(result).toContainEqual(["content", " and "]);
    expect(result).toContainEqual(["property", "ticket"]);
  });

  it("keeps keywords, comments, and regexes inside expressions", () => {
    const { result } = tokens("{{ /}}/.test($now) && true /* }} */ }}");
    expect(result).toContainEqual(["regexp", "/}}/"]);
    expect(result).toContainEqual(["property", "test"]);
    expect(result).toContainEqual(["atom", "true"]);
    const comment = result
      .filter(([token]) => token === "comment")
      .map(([, text]) => text)
      .join("");
    expect(comment).toBe("/* }} */");
    expect(result.filter(([token]) => token === "template-brace").map(([, text]) => text)).toEqual(["{{", "}}"]);
  });

  it("carries a backtick template literal across lines", () => {
    const state = templateStreamParser.startState();
    const first = new StringStream("{{ `line one", 4, 4);
    let guard = 0;
    while (!first.eol() && guard++ < 20) {
      first.start = first.pos;
      templateStreamParser.token(first, state);
    }
    expect(state.quote).toBe("`");
    const second = new StringStream("line two` }}", 4, 4);
    guard = 0;
    while (!second.eol() && guard++ < 20) {
      second.start = second.pos;
      templateStreamParser.token(second, state);
    }
    expect(state.quote).toBe("");
    expect(state.mode).toBe("text");
  });
});
