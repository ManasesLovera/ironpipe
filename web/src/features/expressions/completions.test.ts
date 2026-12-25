import { describe, expect, it } from "vitest";

import type { Workflow, WorkflowNode } from "@/lib/api";

import { filterSuggestions, suggestionsFor, wantsSuggestions } from "./completions";
import { earlierSteps } from "./steps";

const node = (id: string, name = id): WorkflowNode => ({ id, type: "action.http", type_version: 1, name, position: { x: 0, y: 0 }, params: {} });
const workflow: Workflow = {
  format: 1,
  name: "Test",
  settings: { timezone: "UTC", timeout_ms: 60_000, error_workflow: null, save_runs: "all" },
  nodes: [node("first", "Fetch order"), node("current", "Build ticket"), node("later", "Notify")],
  edges: [
    { from: "first", to: "current" },
    { from: "current", to: "later" },
  ],
};

describe("suggestionsFor", () => {
  it("offers $ names, current item fields, and fields from earlier steps only", () => {
    const steps = earlierSteps(workflow, "current");
    const items = suggestionsFor({
      currentItems: [{ message: "hi" }],
      steps: steps.map((step) => ({ node: step, items: [{ id: 7, "customer name": "Acme" }] })),
    });
    const labels = items.map((item) => item.label);
    for (const name of ["$json", "$items", "$index", "$steps", "$run", "$workflow", "$vars", "$now"]) {
      expect(labels).toContain(name);
    }
    expect(labels).toContain("$json.message");
    expect(labels).toContain("$steps.first.json");
    expect(labels).toContain("$steps.first.json.id");
    expect(labels).toContain('$steps.first.json["customer name"]');
    expect(labels.some((label) => label.includes("$steps.later"))).toBe(false);
    expect(labels.some((label) => label.includes("$steps.current"))).toBe(false);
  });

  it("offers no steps when the current step is the first one", () => {
    const steps = earlierSteps(workflow, "first");
    const items = suggestionsFor({
      currentItems: [],
      steps: steps.map((step) => ({ node: step, items: [{ secret: true }] })),
    });
    expect(steps).toEqual([]);
    expect(items.some((item) => item.label.startsWith("$steps."))).toBe(false);
  });

  it("keeps valid syntax for awkward field names", () => {
    const items = suggestionsFor({
      currentItems: [{ "customer name": "Acme", 'it\'s "quoted"': 1, "back\\slash": true, "line\nbreak": null }],
      steps: [],
    });
    const labels = items.map((item) => item.label);
    expect(labels).toContain('$json["customer name"]');
    expect(labels).toContain("$json[\"it's \\\"quoted\\\"\"]");
    expect(labels).toContain('$json["back\\\\slash"]');
    expect(labels).toContain('$json["line\\nbreak"]');
  });

  it("filters by the typed path token", () => {
    const items = suggestionsFor({ currentItems: [{ customer: "Acme", count: 2 }], steps: [] });
    expect(filterSuggestions(items, "$json.").map((item) => item.label)).toEqual(["$json.customer", "$json.count"]);
    expect(filterSuggestions(items, "$json.c").map((item) => item.label)).toEqual(["$json.customer", "$json.count"]);
    expect(filterSuggestions(items, "").map((item) => item.label)).toEqual(items.map((item) => item.label));
  });
});

describe("wantsSuggestions", () => {
  it("starts on $ tokens and on explicit empty requests", () => {
    expect(wantsSuggestions("$", false)).toBe(true);
    expect(wantsSuggestions("$json.cu", false)).toBe(true);
    expect(wantsSuggestions("", true)).toBe(true);
    expect(wantsSuggestions("", false)).toBe(false);
    expect(wantsSuggestions("customer", false)).toBe(false);
  });
});
