import { describe, expect, it } from "vitest";

import { expressionAt } from "./template";
import { fieldExpression, fieldsOf, formatPath, parseDraggedPath, pathToExpression, planInsertion, planScriptInsertion } from "./paths";

describe("formatPath", () => {
  it("uses dots for identifiers and quoted brackets otherwise", () => {
    expect(formatPath(["customer"])).toBe(".customer");
    expect(formatPath(["items", 0, "name"])).toBe(".items[0].name");
    expect(formatPath(["customer name"])).toBe('["customer name"]');
    expect(formatPath(["it's"])).toBe(`["it's"]`);
    expect(formatPath(['say "hi"'])).toBe(`["say \\"hi\\""]`);
    expect(formatPath(["back\\slash"])).toBe(`["back\\\\slash"]`);
    expect(formatPath(["line\nbreak"])).toBe('["line\\nbreak"]');
    expect(formatPath([""])).toBe('[""]');
    expect(formatPath(["1first"])).toBe('["1first"]');
  });

  it("builds a field expression", () => {
    expect(fieldExpression("$json", ["customer name"])).toBe('$json["customer name"]');
    expect(fieldExpression("$steps.fetch.json", ["id"])).toBe("$steps.fetch.json.id");
  });
});

describe("fieldsOf", () => {
  it("merges fields across items and collapses list entries to [0]", () => {
    const fields = fieldsOf([
      { message: "a", tags: ["x"], items: [{ name: "one" }] },
      { message: 2, extra: true, items: [{ name: "two", price: 3 }], "customer name": "Acme" },
    ]);
    const byPath = Object.fromEntries(fields.map((field) => [JSON.stringify(field.path), field.type]));
    expect(byPath[JSON.stringify(["message"])]).toBe("text or number");
    expect(byPath[JSON.stringify(["tags", 0])]).toBe("text");
    expect(byPath[JSON.stringify(["items", 0, "name"])]).toBe("text");
    expect(byPath[JSON.stringify(["items", 0, "price"])]).toBe("number");
    expect(byPath[JSON.stringify(["extra"])]).toBe("boolean");
    expect(byPath[JSON.stringify(["customer name"])]).toBe("text");
  });

  it("caps the work on large data", () => {
    const many = Array.from({ length: 5000 }, (_, index) => ({ [`field${index}`]: index }));
    const fields = fieldsOf(many);
    expect(fields.length).toBeLessThanOrEqual(80);
    expect(fields[0]?.path).toEqual(["field0"]);
  });
});

describe("dragged paths", () => {
  it("reads valid PATH_MIME payloads", () => {
    expect(parseDraggedPath(JSON.stringify(["customer name"]))).toEqual(["customer name"]);
    expect(parseDraggedPath(JSON.stringify(["items", 0, "name"]))).toEqual(["items", 0, "name"]);
    expect(parseDraggedPath("not json")).toBeNull();
    expect(parseDraggedPath("{}")).toBeNull();
    expect(parseDraggedPath(JSON.stringify([-1]))).toBeNull();
    expect(parseDraggedPath(JSON.stringify([true]))).toBeNull();
    expect(parseDraggedPath(null)).toBeNull();
  });

  it("wraps the path as an expression", () => {
    expect(pathToExpression(["customer name"])).toBe('{{ $json["customer name"] }}');
    expect(pathToExpression(["items", 0, "name"])).toBe("{{ $json.items[0].name }}");
  });
});

describe("planInsertion", () => {
  it("wraps an expression when the cursor is outside one", () => {
    expect(planInsertion(4, 4, "$json.name", expressionAt("abcd", 4))).toEqual({
      from: 4,
      to: 4,
      text: "{{ $json.name }}",
    });
  });

  it("replaces a typed or selected range outside an expression", () => {
    expect(planInsertion(1, 3, "$json.name", null)).toEqual({ from: 1, to: 3, text: "{{ $json.name }}" });
  });

  it("inserts only the path inside an expression", () => {
    const doc = "{{  }}";
    expect(planInsertion(3, 3, "$json.name", expressionAt(doc, 3))).toEqual({ from: 3, to: 3, text: "$json.name" });
  });

  it("replaces a partially typed path inside an expression", () => {
    const doc = "{{ $json.cu }}";
    expect(planInsertion(10, 10, '$json["customer name"]', expressionAt(doc, 10))).toEqual({
      from: 3,
      to: 10,
      text: '$json["customer name"]',
    });
  });
});

describe("planScriptInsertion", () => {
  it("inserts a bare path into a script without template braces", () => {
    expect(planScriptInsertion(10, 10, "$json.name", "const x = ")).toEqual({
      from: 10,
      to: 10,
      text: "$json.name",
    });
  });

  it("replaces a partial path at the cursor", () => {
    const doc = "const x = $json.cu";
    expect(planScriptInsertion(doc.length, doc.length, '$json["customer name"]', doc)).toEqual({
      from: 10,
      to: doc.length,
      text: '$json["customer name"]',
    });
  });

  it("keeps braces out of scripts even when a string contains {{", () => {
    const doc = 'const t = "{{"; const x = ';
    expect(planScriptInsertion(doc.length, doc.length, "$json.name", doc)).toEqual({
      from: doc.length,
      to: doc.length,
      text: "$json.name",
    });
  });
});
