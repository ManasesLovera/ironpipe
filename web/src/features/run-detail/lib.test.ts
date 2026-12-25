import { describe, expect, it } from "vitest";

import type {
  Item,
  RunDetail,
  RunEvent,
  RunEventKind,
  RunPage,
  RunStep,
  RunSummary,
  StepData,
  Workflow,
  WorkflowNode,
} from "@/lib/api/types";

import {
  applyRunEvent,
  applyRunMockData,
  cleanSearch,
  defaultStepId,
  EMPTY_LIVE,
  failureOf,
  findChildRuns,
  firstOutputOf,
  formatSpan,
  hasActiveRun,
  isActiveStatus,
  listOnly,
  matchesFilters,
  mergeLiveRun,
  mockDataCandidates,
  parseRunSearch,
  runDurationMs,
  type LiveRunState,
} from "./lib";
import { detailSearch, runLinkSearch } from "./nav";

const AT = "2026-12-24T15:00:00.000Z";

const node = (id: string, type = "logic.set"): WorkflowNode => ({
  id,
  type,
  type_version: 1,
  name: `Step ${id}`,
  position: { x: 0, y: 0 },
  params: {},
});

const step = (nodeId: string, overrides: Partial<RunStep> = {}): RunStep => ({
  node_id: nodeId,
  seq: 1,
  status: "success",
  attempts: 1,
  item_counts: { main: 1 },
  duration_ms: 100,
  error: null,
  logs: [],
  started_at: AT,
  ended_at: "2026-12-24T15:00:00.100Z",
  ...overrides,
});

function detail(overrides: Partial<RunDetail> = {}): RunDetail {
  const definition: Workflow = {
    format: 1,
    name: "Demo",
    settings: { timezone: "UTC", timeout_ms: 1000, error_workflow: null, save_runs: "all" },
    nodes: [node("a"), node("b", "logic.if"), node("c")],
    edges: [{ from: "a", to: "b" }, { from: "b", output: "true", to: "c" }],
  };
  return {
    id: "run_1",
    workflow_id: "wf_1",
    workflow_name: "Demo",
    version_id: null,
    trigger_node: "a",
    mode: "manual",
    status: "success",
    parent_run_id: null,
    error: null,
    created_at: AT,
    started_at: AT,
    ended_at: "2026-12-24T15:00:01.000Z",
    definition,
    steps: [step("a"), step("b", { seq: 2, item_counts: { true: 1 } }), step("c", { seq: 3 })],
    ...overrides,
  };
}

const summary = (id: string, overrides: Partial<RunSummary> = {}): RunSummary => ({
  id,
  workflow_id: "wf_1",
  workflow_name: "Demo",
  version_id: null,
  trigger_node: "a",
  mode: "manual",
  status: "success",
  parent_run_id: null,
  error: null,
  created_at: AT,
  started_at: AT,
  ended_at: "2026-12-24T15:00:01.000Z",
  ...overrides,
});

describe("filters in the URL", () => {
  it("keeps only known values", () => {
    expect(parseRunSearch("?status=failed&mode=published&from=workflow")).toEqual({
      status: "failed",
      mode: "published",
      from: "workflow",
    });
    expect(parseRunSearch("?status=bogus&mode=&from=elsewhere")).toEqual({});
    expect(parseRunSearch("")).toEqual({});
  });

  it("round-trips through link search and drops the origin for lists", () => {
    const search = { status: "failed" as const, mode: "published" as const, from: "workflow" as const };
    expect(cleanSearch(search)).toEqual({ status: "failed", mode: "published", from: "workflow" });
    expect(listOnly(search)).toEqual({ status: "failed", mode: "published" });
    expect(detailSearch({ status: "failed" }, "wf_1")).toEqual({ status: "failed", from: "workflow" });
    expect(detailSearch({ status: "failed" })).toEqual({ status: "failed" });
    expect(runLinkSearch({ mode: "test" }, "wf_1")).toEqual({ mode: "test", from: "workflow" });
    expect(runLinkSearch({ mode: "test" })).toEqual({ mode: "test" });
  });

  it("matches the client-side filter used with mock handlers", () => {
    const run = summary("r1", { workflow_id: "wf_1", status: "failed", mode: "published" });
    expect(matchesFilters(run, { status: "failed", mode: "published" }, "wf_1")).toBe(true);
    expect(matchesFilters(run, { status: "success" }, "wf_1")).toBe(false);
    expect(matchesFilters(run, {}, "wf_2")).toBe(false);
    expect(matchesFilters(run, {}, undefined)).toBe(true);
  });
});

describe("run timing and statuses", () => {
  it("knows active and terminal states", () => {
    expect(isActiveStatus("queued")).toBe(true);
    expect(isActiveStatus("running")).toBe(true);
    expect(isActiveStatus("waiting")).toBe(true);
    expect(isActiveStatus("success")).toBe(false);
    expect(hasActiveRun([summary("a"), summary("b", { status: "waiting" })])).toBe(true);
    expect(hasActiveRun([summary("a"), summary("b")])).toBe(false);
  });

  it("formats long spans as hours and days", () => {
    expect(formatSpan(420)).toBe("420 ms");
    expect(formatSpan(1400)).toBe("1.4 s");
    expect(formatSpan(90_000)).toBe("1 min 30 s");
    expect(formatSpan(2 * 3_600_000 + 5 * 60_000)).toBe("2 hr 5 min");
    expect(formatSpan(24 * 3_600_000 + 2 * 3_600_000)).toBe("1 d 2 hr");
  });

  it("computes durations only for ended runs", () => {
    expect(runDurationMs(summary("a"))).toBe(1000);
    expect(runDurationMs(summary("a", { ended_at: null }))).toBeNull();
    expect(runDurationMs(summary("a", { started_at: null }))).toBeNull();
    expect(runDurationMs(summary("a", { ended_at: "2026-12-24T14:59:59.000Z" }))).toBe(0);
  });
});

describe("failure and default selection", () => {
  it("puts the failed step and its error first", () => {
    const error = { code: "http_503", message: "Service unavailable.", retryable: true };
    const run = detail({
      status: "failed",
      error: { node_id: "c", error },
      steps: [step("a"), step("b", { seq: 2 }), step("c", { seq: 3, status: "failed", error })],
    });
    expect(failureOf(run)).toEqual({ nodeId: "c", name: "Step c", error });
    expect(defaultStepId(run)).toBe("c");
  });

  it("reports a run-level failure without a step", () => {
    const error = { code: "run_timeout", message: "The run timed out.", retryable: false };
    const run = detail({
      status: "failed",
      error: { node_id: null, error },
      steps: [step("a")],
    });
    expect(failureOf(run)).toEqual({ nodeId: null, name: null, error });
    expect(defaultStepId(run)).toBe("a");
  });

  it("treats an error naming a step missing from the definition as run-level", () => {
    const error = { code: "run_timeout", message: "The run timed out.", retryable: false };
    const stepError = { code: "start_failed", message: "Could not start the step.", retryable: false };
    const run = detail({
      status: "failed",
      error: { node_id: "gone", error },
      steps: [step("a"), step("b", { seq: 2, status: "failed", error: stepError })],
    });
    expect(failureOf(run)).toEqual({ nodeId: null, name: null, error });
    // Selection still lands on the failed step that exists.
    expect(defaultStepId(run)).toBe("b");
  });

  it("finds a failed step even when the run error is missing", () => {
    const error = { code: "bad", message: "Nope.", retryable: false };
    const run = detail({
      status: "failed",
      error: null,
      steps: [step("a"), step("b", { seq: 2, status: "failed", error })],
    });
    expect(failureOf(run)?.nodeId).toBe("b");
  });

  it("prefers a running or waiting step, then the last step", () => {
    expect(
      defaultStepId(
        detail({
          status: "running",
          steps: [step("a"), step("c", { seq: 3, status: "running", duration_ms: null, ended_at: null })],
        }),
      ),
    ).toBe("c");
    expect(
      defaultStepId(
        detail({
          status: "waiting",
          steps: [step("a"), step("b", { seq: 2, status: "waiting", duration_ms: null, ended_at: null })],
        }),
      ),
    ).toBe("b");
    expect(defaultStepId(detail())).toBe("c");
    expect(defaultStepId(detail({ steps: [] }))).toBeNull();
  });
});

describe("live events", () => {
  const event = (kind: RunEventKind, id: number): RunEvent =>
    ({ id, run_id: "run_1", at: AT, ...kind }) as RunEvent;

  function apply(state: LiveRunState, ...events: RunEvent[]) {
    return events.reduce(applyRunEvent, state);
  }

  it("folds text, logs, step completion, and the final run status", () => {
    const base = detail({
      status: "running",
      ended_at: null,
      error: null,
      steps: [step("a"), step("c", { seq: 3, status: "running", duration_ms: null, ended_at: null, logs: [] })],
    });
    const live = apply(
      EMPTY_LIVE,
      event({ type: "snapshot", status: "running", steps: [] }, 1),
      event({ type: "step_log", node_id: "c", entry: { level: "info", message: "Started" } }, 2),
      event({ type: "step_text", node_id: "c", text: "Hel" }, 3),
      event({ type: "step_text", node_id: "c", text: "lo" }, 4),
      event(
        {
          type: "step_finished",
          node_id: "c",
          seq: 3,
          status: "success",
          item_counts: { main: 2 },
          duration_ms: 1400,
          error: null,
        },
        5,
      ),
      event({ type: "run_finished", status: "success", error: null }, 6),
    );
    expect(live.texts.c).toBe("Hello");
    expect(live.finished).toBe(true);
    expect(live.status).toBe("success");
    expect(live.endedAt).toBe(AT);

    const merged = mergeLiveRun(base, live);
    expect(merged.status).toBe("success");
    expect(merged.ended_at).toBe(AT);
    const c = merged.steps.find((step) => step.node_id === "c")!;
    expect(c.status).toBe("success");
    expect(c.duration_ms).toBe(1400);
    expect(c.item_counts).toEqual({ main: 2 });
    expect(c.logs).toEqual([{ level: "info", message: "Started" }]);
    expect(c.ended_at).toBe(AT);
  });

  it("adds steps that started after the detail was fetched, in sequence order", () => {
    const base = detail({ status: "running", ended_at: null, steps: [step("a", { seq: 1 })] });
    const live = apply(
      EMPTY_LIVE,
      event({ type: "run_started" }, 1),
      event({ type: "step_started", node_id: "c", seq: 3, attempt: 2 }, 2),
      event({ type: "step_log", node_id: "c", entry: { level: "warn", message: "Retrying" } }, 3),
      event({ type: "snapshot", status: "running", steps: [{ node_id: "a", seq: 1, status: "success", item_counts: { main: 1 }, duration_ms: 90, error: null }] }, 4),
    );
    const merged = mergeLiveRun(base, live);
    expect(merged.steps.map((step) => step.node_id)).toEqual(["a", "c"]);
    const c = merged.steps[1]!;
    expect(c.status).toBe("running");
    expect(c.attempts).toBe(2);
    expect(c.seq).toBe(3);
    expect(c.logs).toEqual([{ level: "warn", message: "Retrying" }]);
  });

  it("records an error and waiting status from events", () => {
    const error = { code: "bad", message: "Broke.", retryable: false };
    const live = apply(
      EMPTY_LIVE,
      event({ type: "run_waiting" }, 1),
      event({ type: "run_finished", status: "failed", error: { node_id: "c", error } }, 2),
    );
    expect(live.status).toBe("failed");
    expect(live.error).toEqual({ node_id: "c", error });
    const merged = mergeLiveRun(detail({ status: "waiting", ended_at: null }), live);
    expect(merged.status).toBe("failed");
    expect(merged.error).toEqual({ node_id: "c", error });
  });

  it("marks a terminal snapshot as finished", () => {
    const live = apply(
      EMPTY_LIVE,
      event({ type: "snapshot", status: "failed", steps: [{ node_id: "a", seq: 1, status: "failed", item_counts: {}, duration_ms: null, error: null }] }, 1),
    );
    expect(live.finished).toBe(true);
    expect(live.steps.a?.status).toBe("failed");
  });
});

describe("debug mock data", () => {
  const draft: Workflow = detail().definition;
  const output: Item[] = [{ json: { value: 1 } }];
  const data = (port: string | null): StepData => ({
    input: { main: [{ json: { in: true } }] },
    output: port ? { [port]: output } : null,
  });

  it("uses the first output port of each step", () => {
    expect(firstOutputOf(node("a", "logic.if"))).toBe("true");
    expect(firstOutputOf(node("a", "action.http"))).toBe("main");
  });

  it("requests data only for draft steps with items on their first output", () => {
    const run = detail({
      steps: [
        step("a", { item_counts: { main: 1 } }),
        step("b", { item_counts: { false: 1 } }),
        step("c", { item_counts: {} }),
        step("gone", { item_counts: { main: 1 } }),
      ],
    });
    expect(mockDataCandidates(draft, run)).toEqual(["a"]);
  });

  it("copies saved output into mock_output and reports skipped steps", () => {
    const run = detail({
      steps: [
        step("a", { item_counts: { main: 1 } }),
        step("b", { seq: 2, item_counts: { true: 1 } }),
        step("c", { seq: 3, item_counts: { main: 1 } }),
      ],
    });
    const result = applyRunMockData(draft, run, new Map([["a", data("main")], ["b", data("main")], ["c", data(null)]]));
    expect(result.loaded).toEqual([{ nodeId: "a", name: "Step a", items: 1 }]);
    expect(result.skipped.map((entry) => entry.nodeId)).toEqual(["b", "c"]);
    expect(result.draft.nodes[0]!.mock_output).toEqual(output);
    // Copies, so changing the result does not alter the fetched data.
    result.draft.nodes[0]!.mock_output![0]!.json.changed = true;
    expect(output[0]!.json.changed).toBeUndefined();
    expect(result.draft.nodes[1]!.mock_output).toBeUndefined();
    expect(result.draft.nodes[2]!.mock_output).toBeUndefined();
  });

  it("leaves draft steps that the run did not touch alone", () => {
    const result = applyRunMockData(draft, detail({ steps: [step("a")] }), new Map([["a", data("main")]]));
    expect(result.draft.nodes[1]).toBe(draft.nodes[1]);
    expect(result.skipped).toEqual([]);
  });
});

describe("child runs", () => {
  it("scans pages until older than the parent", async () => {
    const parent = summary("parent", { created_at: "2026-12-24T15:00:00.000Z" });
    const child = summary("child", { parent_run_id: "parent", created_at: "2026-12-24T15:00:05.000Z" });
    const newer = summary("newer", { created_at: "2026-12-24T15:00:10.000Z" });
    const older = summary("older", { created_at: "2026-12-24T14:00:00.000Z" });
    const pages: RunPage[] = [
      { runs: [newer], next: { created_at: newer.created_at, id: newer.id } },
      { runs: [child, summary("other", { created_at: "2026-12-24T15:00:01.000Z" })], next: { created_at: child.created_at, id: child.id } },
      { runs: [older], next: null },
    ];
    const seen: (string | null)[] = [];
    const found = await findChildRuns(parent, async (after) => {
      seen.push(after?.id ?? null);
      return pages[seen.length - 1]!;
    });
    expect(found.map((run) => run.id)).toEqual(["child"]);
    // The page ending before the parent is still checked, then the scan stops.
    expect(seen).toEqual([null, "newer", "child"]);
  });

  it("stops at the page cap", async () => {
    const parent = summary("parent", { created_at: "2026-12-24T15:00:00.000Z" });
    let calls = 0;
    const found = await findChildRuns(
      parent,
      async () => {
        calls++;
        return {
          runs: [summary(`r${calls}`, { created_at: "2026-12-24T15:00:05.000Z" })],
          next: { created_at: "2026-12-24T15:00:05.000Z", id: `r${calls}` },
        };
      },
      3,
    );
    expect(found).toEqual([]);
    expect(calls).toBe(3);
  });
});
