import { describe, expect, it } from "vitest";

import { EMPTY_MESSAGE, expressionAt, parseTemplate, pathToken, UNCLOSED_MESSAGE } from "./template";

describe("parseTemplate", () => {
  it("splits plain text, mixed text, and expressions", () => {
    const text = "Hello {{ $json.name }}, total {{ $json.total + 1 }}!";
    const parsed = parseTemplate(text);
    expect(parsed.errors).toEqual([]);
    expect(
      parsed.parts.map((part) =>
        part.kind === "text"
          ? ["text", text.slice(part.from, part.to)]
          : ["expr", part.source, part.contentFrom, part.contentTo, part.from, part.to],
      ),
    ).toEqual([
      ["text", "Hello "],
      ["expr", " $json.name ", 8, 20, 6, 22],
      ["text", ", total "],
      ["expr", " $json.total + 1 ", 32, 49, 30, 51],
      ["text", "!"],
    ]);
  });

  it("keeps the result boundaries for a single expression", () => {
    const parsed = parseTemplate("{{ $json.message.includes('down') }}");
    expect(parsed.errors).toEqual([]);
    const part = parsed.parts[0];
    expect(part?.kind).toBe("expression");
    if (part?.kind === "expression") expect(part.source).toBe(" $json.message.includes('down') ");
  });

  it("ignores braces and quotes inside strings, template literals, comments, and regexes", () => {
    const cases = [
      "{{ $json.text === '}}' ? 1 : 2 }}",
      '{{ $json.text === "{{" ? 1 : 2 }}',
      "{{ `a }} ${ { x: 1 }.x } b` }}",
      "{{ $json.x /* }} */ + 1 }}",
      "{{ $json.x // }}\n + 1 }}",
      "{{ /}}/.test($json.text) }}",
      "{{ ({ a: { b: 1 } }) }}",
    ];
    for (const text of cases) {
      const parsed = parseTemplate(text);
      expect(parsed.errors, text).toEqual([]);
      expect(parsed.parts.some((part) => part.kind === "expression"), text).toBe(true);
    }
  });

  it("reports an unclosed expression and still exposes its source", () => {
    const text = "Hi {{ $json.name";
    const parsed = parseTemplate(text);
    expect(parsed.errors).toEqual([{ message: UNCLOSED_MESSAGE, from: 3, to: 5 }]);
    const part = parsed.parts.find((p) => p.kind === "expression");
    expect(part).toMatchObject({ kind: "expression", open: true, contentFrom: 5, contentTo: text.length, source: " $json.name" });
  });

  it("reports an empty expression", () => {
    const parsed = parseTemplate("a {{   }} b");
    expect(parsed.errors).toEqual([{ message: EMPTY_MESSAGE, from: 2, to: 9 }]);
  });

  it("treats a stray closing delimiter as text", () => {
    const parsed = parseTemplate("plain }} text");
    expect(parsed.errors).toEqual([]);
    expect(parsed.parts).toEqual([{ kind: "text", from: 0, to: 13 }]);
  });
});

describe("expressionAt", () => {
  it("finds the expression containing the cursor", () => {
    const text = "Hi {{ $json.name }}!";
    expect(expressionAt(text, 5)?.source).toBe(" $json.name ");
    expect(expressionAt(text, 16)?.source).toBe(" $json.name ");
    expect(expressionAt(text, 18)).toBeNull();
    expect(expressionAt(text, 19)).toBeNull();
    expect(expressionAt(text, 2)).toBeNull();
  });

  it("includes unclosed expressions so typing can be completed", () => {
    expect(expressionAt("{{ $json.", 9)?.source).toBe(" $json.");
  });
});

describe("pathToken", () => {
  it("returns the path being typed", () => {
    expect(pathToken(" $json.customer", 6)).toEqual({ start: 1, text: "$json" });
    expect(pathToken(" $json.customer", 15)).toEqual({ start: 1, text: "$json.customer" });
    expect(pathToken(" $json.customer + 1", 15)).toEqual({ start: 1, text: "$json.customer" });
  });

  it("keeps bracket access with spaces and quotes together", () => {
    const source = ' $json["customer name"]';
    expect(pathToken(source, source.length)).toEqual({ start: 1, text: '$json["customer name"]' });
    const partial = ' $json["customer na';
    expect(pathToken(partial, partial.length)).toEqual({ start: 1, text: '$json["customer na' });
  });

  it("ignores string literals outside a path", () => {
    expect(pathToken(' "hello $json"', 14)).toEqual({ start: 14, text: "" });
  });
});
