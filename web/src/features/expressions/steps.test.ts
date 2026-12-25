import { describe, expect, it } from "vitest";

import type { Workflow } from "@/lib/api";

import { earlierSteps } from "./steps";

const node = (id: string) => ({ id, type: "action.http", type_version: 1, name: id, position: { x: 0, y: 0 }, params: {} });
const workflow = (ids: string[], edges: { from: string; to: string }[]): Workflow => ({
  format: 1,
  name: "Test",
  settings: { timezone: "UTC", timeout_ms: 60_000, error_workflow: null, save_runs: "all" },
  nodes: ids.map(node),
  edges,
});

describe("earlierSteps", () => {
  it("lists all transitive predecessors in topological order", () => {
    const flow = workflow(["a", "b", "c", "d"], [
      { from: "a", to: "b" },
      { from: "a", to: "c" },
      { from: "b", to: "d" },
      { from: "c", to: "d" },
    ]);
    expect(earlierSteps(flow, "d").map((step) => step.id)).toEqual(["a", "b", "c"]);
    expect(earlierSteps(flow, "b").map((step) => step.id)).toEqual(["a"]);
  });

  it("never offers the current step or later steps", () => {
    const flow = workflow(["first", "current", "later"], [
      { from: "first", to: "current" },
      { from: "current", to: "later" },
    ]);
    const ids = earlierSteps(flow, "current").map((step) => step.id);
    expect(ids).toEqual(["first"]);
    expect(ids).not.toContain("current");
    expect(ids).not.toContain("later");
  });

  it("leaves out parallel branches that are not predecessors", () => {
    const flow = workflow(["a", "b", "merge"], [
      { from: "a", to: "merge" },
      { from: "b", to: "merge" },
    ]);
    expect(earlierSteps(flow, "a")).toEqual([]);
    expect(earlierSteps(flow, "merge").map((step) => step.id)).toEqual(["a", "b"]);
  });

  it("handles missing nodes, duplicate edges, and malformed cycles", () => {
    const flow = workflow(["a", "b"], [
      { from: "a", to: "a" },
      { from: "missing", to: "a" },
      { from: "a", to: "b" },
      { from: "a", to: "b" },
    ]);
    expect(earlierSteps(flow, "b").map((step) => step.id)).toEqual(["a"]);
    expect(earlierSteps(flow, "nope")).toEqual([]);
    const cyclic = workflow(["a", "b"], [
      { from: "a", to: "b" },
      { from: "b", to: "a" },
    ]);
    expect(earlierSteps(cyclic, "a").map((step) => step.id)).toEqual(["b"]);
  });
});
