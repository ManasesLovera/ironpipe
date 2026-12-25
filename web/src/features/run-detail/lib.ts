/** Pure helpers for run history, live run state, and debugging. */
import { outputsOf } from "@/features/editor-state";
import { formatDuration } from "@/lib/format";
import type {
  Item,
  LogEntry,
  NodeError,
  RunCursor,
  RunDetail,
  RunError,
  RunEvent,
  RunMode,
  RunPage,
  RunStatus,
  RunStep,
  RunSummary,
  StepData,
  StepStatus,
  Workflow,
} from "@/lib/api/types";

/** Runs requested per page. The server allows up to 100. */
export const RUN_PAGE_SIZE = 50;
/** How often a list with an active run asks for the first page again. */
export const LIVE_POLL_MS = 2000;
/** How often an idle list looks for newly started or finished runs. */
export const IDLE_POLL_MS = 5000;
/** How many 100-row pages are scanned looking for child runs. */
export const CHILD_SCAN_PAGES = 5;
export const REMOVED_DATA_NOTICE =
  "Saved data was removed by the workflow's save setting or retention.";

export const RUN_STATUSES: readonly RunStatus[] = [
  "queued",
  "running",
  "waiting",
  "success",
  "failed",
  "cancelled",
];
export const RUN_MODES: readonly RunMode[] = ["manual", "test", "published", "error"];

export const STATUS_LABELS: Record<RunStatus, string> = {
  queued: "Queued",
  running: "Running",
  waiting: "Waiting",
  success: "Success",
  failed: "Failed",
  cancelled: "Cancelled",
};

export const MODE_LABELS: Record<RunMode, string> = {
  manual: "Manual",
  test: "Test",
  published: "Published",
  error: "Error",
};

export interface RunFilters {
  status?: RunStatus;
  mode?: RunMode;
}

/** Filters kept in the URL. `from=workflow` remembers a per-workflow list. */
export interface RunSearch extends RunFilters {
  from?: "workflow";
}

const isRunStatus = (value: string | null): value is RunStatus =>
  value !== null && (RUN_STATUSES as readonly string[]).includes(value);
const isRunMode = (value: string | null): value is RunMode =>
  value !== null && (RUN_MODES as readonly string[]).includes(value);

/** Reads filters from a location's search string, ignoring unknown values. */
export function parseRunSearch(searchStr: string): RunSearch {
  const params = new URLSearchParams(searchStr);
  const status = params.get("status");
  const mode = params.get("mode");
  return {
    ...(isRunStatus(status) ? { status } : {}),
    ...(isRunMode(mode) ? { mode } : {}),
    ...(params.get("from") === "workflow" ? { from: "workflow" as const } : {}),
  };
}

/** A plain object for router search props: only set, valid values. */
export function cleanSearch(search: RunSearch | RunFilters): Record<string, string> {
  const out: Record<string, string> = {};
  if (search.status) out.status = search.status;
  if (search.mode) out.mode = search.mode;
  if ("from" in search && search.from) out.from = search.from;
  return out;
}

/** Just the list filters, without the origin marker. */
export function listOnly(search: RunSearch): RunFilters {
  return {
    ...(search.status ? { status: search.status } : {}),
    ...(search.mode ? { mode: search.mode } : {}),
  };
}

export const hasFilters = (search: RunFilters) => Boolean(search.status || search.mode);

export const isActiveStatus = (status: RunStatus) =>
  status === "queued" || status === "running" || status === "waiting";

export const isTerminalStatus = (status: RunStatus) => !isActiveStatus(status);

export const isActiveRun = (run: Pick<RunSummary, "status">) => isActiveStatus(run.status);

export const hasActiveRun = (runs: readonly Pick<RunSummary, "status">[]) => runs.some(isActiveRun);

/** Keeps the loaded pages usable with mock handlers that ignore filters. */
export function matchesFilters(
  run: Pick<RunSummary, "workflow_id" | "status" | "mode">,
  filters: RunFilters,
  workflowId?: string,
): boolean {
  return (
    (!workflowId || run.workflow_id === workflowId) &&
    (!filters.status || run.status === filters.status) &&
    (!filters.mode || run.mode === filters.mode)
  );
}

/** Wall-clock duration of an ended run; null while it is still active or queued. */
export function runDurationMs(
  run: Pick<RunSummary, "started_at" | "ended_at">,
): number | null {
  if (!run.started_at || !run.ended_at) return null;
  const start = Date.parse(run.started_at);
  const end = Date.parse(run.ended_at);
  if (!Number.isFinite(start) || !Number.isFinite(end)) return null;
  return Math.max(0, end - start);
}

/** The parts of a step the canvas needs. */
export type CanvasStep = Pick<RunStep, "node_id" | "status" | "item_counts">;

export function toCanvasSteps(steps: readonly RunStep[]): CanvasStep[] {
  return steps.map(({ node_id, status, item_counts }) => ({ node_id, status, item_counts }));
}

/** Brief durations as "420 ms" or "1.4 s"; long ones as "2 hr 5 min" or "1 d 2 hr". */
export function formatSpan(ms: number): string {
  if (ms < 3_600_000) return formatDuration(ms);
  const totalMinutes = Math.round(ms / 60_000);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  if (hours < 24) return minutes ? `${hours} hr ${minutes} min` : `${hours} hr`;
  const days = Math.floor(hours / 24);
  const rest = hours % 24;
  return rest ? `${days} d ${rest} hr` : `${days} d`;
}

export const attemptsLabel = (attempts: number) =>
  attempts === 1 ? "1 attempt" : `${attempts} attempts`;

export const hasItems = (step: Pick<RunStep, "item_counts">) =>
  Object.values(step.item_counts).some((count) => count > 0);

export function shortRunId(id: string): string {
  return id.length <= 14 ? id : `${id.slice(0, 10)}…`;
}

/** Local clock time, such as "3:04:05 PM". Date and year stay in the title. */
export function formatClock(timestamp: string): string {
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return timestamp;
  return new Date(time).toLocaleTimeString(undefined, {
    hour: "numeric",
    minute: "2-digit",
    second: "2-digit",
  });
}

export function nodeName(
  workflow: Pick<Workflow, "nodes">,
  nodeId: string | null | undefined,
): string {
  if (!nodeId) return "Unknown step";
  return workflow.nodes.find((node) => node.id === nodeId)?.name ?? nodeId;
}

export function triggerName(
  workflow: Pick<Workflow, "nodes">,
  triggerNode: string,
): string {
  return workflow.nodes.find((node) => node.id === triggerNode)?.name ?? triggerNode;
}

export interface RunFailure {
  /** Null for a run-level failure, or when the named step is no longer in the definition. */
  nodeId: string | null;
  /** The failed step's name, or null for a run-level failure. */
  name: string | null;
  error: NodeError;
}

/**
 * The failed step and its error, from the run or else its first failed step.
 * Run-level errors such as a timeout have no step, so both step fields are null.
 */
export function failureOf(run: RunDetail): RunFailure | null {
  const error = run.error;
  if (error) {
    const step = error.node_id
      ? run.definition.nodes.find((node) => node.id === error.node_id)
      : undefined;
    return {
      nodeId: step?.id ?? null,
      name: step?.name ?? null,
      error: error.error,
    };
  }
  const failed = run.steps.find((step) => step.status === "failed" && step.error);
  if (!failed?.error) return null;
  const step = run.definition.nodes.find((node) => node.id === failed.node_id);
  return {
    nodeId: step?.id ?? null,
    name: step?.name ?? null,
    error: failed.error,
  };
}

export function failedStepId(run: RunDetail): string | null {
  return (
    failureOf(run)?.nodeId ??
    run.steps.find((step) => step.status === "failed")?.node_id ??
    null
  );
}

/** The step to show when a run opens: the problem first, else the latest work. */
export function defaultStepId(run: RunDetail): string | null {
  const failed = failedStepId(run);
  if (failed) return failed;
  const running = run.steps.find((step) => step.status === "running");
  if (running) return running.node_id;
  const waiting = run.steps.find((step) => step.status === "waiting");
  if (waiting) return waiting.node_id;
  return run.steps.at(-1)?.node_id ?? null;
}

/** The port a step's mock output would use: its first output. */
export function firstOutputOf(node: Workflow["nodes"][number]): string {
  return outputsOf(node)[0] ?? "main";
}

export interface LiveStepPatch {
  status?: StepStatus;
  seq?: number;
  attempts?: number;
  item_counts?: Record<string, number>;
  duration_ms?: number | null;
  error?: NodeError | null;
  started_at?: string | null;
  ended_at?: string | null;
}

export interface LiveRunState {
  status: RunStatus | null;
  /** Undefined means the detail's error is still the latest. */
  error?: RunError | null;
  endedAt?: string | null;
  steps: Record<string, LiveStepPatch>;
  logs: Record<string, LogEntry[]>;
  texts: Record<string, string>;
  finished: boolean;
}

export const EMPTY_LIVE: LiveRunState = {
  status: null,
  steps: {},
  logs: {},
  texts: {},
  finished: false,
};

/** Folds one run event into the live view. Pure, so events are easy to test. */
export function applyRunEvent(state: LiveRunState, event: RunEvent): LiveRunState {
  switch (event.type) {
    case "snapshot": {
      const steps = { ...state.steps };
      for (const step of event.steps) {
        steps[step.node_id] = {
          ...steps[step.node_id],
          status: step.status,
          seq: step.seq,
          item_counts: step.item_counts,
          duration_ms: step.duration_ms,
          error: step.error,
        };
      }
      return {
        ...state,
        status: event.status,
        steps,
        finished: state.finished || isTerminalStatus(event.status),
      };
    }
    case "run_started":
      return { ...state, status: "running", error: null };
    case "run_waiting":
      return { ...state, status: "waiting" };
    case "run_finished":
      return { ...state, status: event.status, error: event.error, endedAt: event.at, finished: true };
    case "step_started": {
      const previous = state.steps[event.node_id] ?? {};
      return {
        ...state,
        steps: {
          ...state.steps,
          [event.node_id]: {
            ...previous,
            status: "running",
            seq: event.seq,
            attempts: event.attempt,
            item_counts: {},
            duration_ms: null,
            error: null,
            started_at: event.at,
            ended_at: null,
          },
        },
      };
    }
    case "step_log":
      return {
        ...state,
        logs: {
          ...state.logs,
          [event.node_id]: [...(state.logs[event.node_id] ?? []), event.entry],
        },
      };
    case "step_text":
      return {
        ...state,
        texts: {
          ...state.texts,
          [event.node_id]: (state.texts[event.node_id] ?? "") + event.text,
        },
      };
    case "step_finished": {
      const previous = state.steps[event.node_id] ?? {};
      return {
        ...state,
        steps: {
          ...state.steps,
          [event.node_id]: {
            ...previous,
            status: event.status,
            seq: event.seq,
            item_counts: event.item_counts,
            duration_ms: event.duration_ms,
            error: event.error,
            ended_at: event.at,
          },
        },
      };
    }
    default:
      return state;
  }
}

/** Overlays live events on a run detail fetched against the same run. */
export function mergeLiveRun(base: RunDetail, live: LiveRunState): RunDetail {
  const ids = new Set([...base.steps.map((step) => step.node_id), ...Object.keys(live.steps)]);
  const steps: RunStep[] = [];
  for (const id of ids) {
    const existing = base.steps.find((step) => step.node_id === id);
    const patch = live.steps[id];
    const logs = [...(existing?.logs ?? []), ...(live.logs[id] ?? [])];
    if (existing) {
      steps.push({
        ...existing,
        ...(patch ?? {}),
        attempts: patch?.attempts ?? existing.attempts,
        logs,
      });
    } else if (patch) {
      steps.push({
        node_id: id,
        seq: patch.seq ?? 0,
        status: patch.status ?? "running",
        attempts: patch.attempts ?? 1,
        item_counts: patch.item_counts ?? {},
        duration_ms: patch.duration_ms ?? null,
        error: patch.error ?? null,
        logs,
        started_at: patch.started_at ?? null,
        ended_at: patch.ended_at ?? null,
      });
    }
  }
  steps.sort((a, b) => a.seq - b.seq);
  return {
    ...base,
    status: live.status ?? base.status,
    error: live.error !== undefined ? live.error : base.error,
    ended_at: live.endedAt ?? base.ended_at,
    steps,
  };
}

/**
 * Steps of `draft` that have a recorded output for the run and can carry it as
 * `mock_output` (the first output port). Others need no data request.
 */
export function mockDataCandidates(
  draft: Pick<Workflow, "nodes">,
  run: Pick<RunDetail, "steps">,
): string[] {
  const steps = new Map(run.steps.map((step) => [step.node_id, step]));
  return draft.nodes.flatMap((node) => {
    const step = steps.get(node.id);
    if (!step) return [];
    return (step.item_counts[firstOutputOf(node)] ?? 0) > 0 ? [node.id] : [];
  });
}

export interface MockLoadResult {
  draft: Workflow;
  loaded: { nodeId: string; name: string; items: number }[];
  skipped: { nodeId: string; name: string }[];
}

/** Copies each run step's first-output items into the draft step's mock data. */
export function applyRunMockData(
  draft: Workflow,
  run: Pick<RunDetail, "steps">,
  dataByNode: ReadonlyMap<string, StepData>,
): MockLoadResult {
  const steps = new Map(run.steps.map((step) => [step.node_id, step]));
  const loaded: MockLoadResult["loaded"] = [];
  const skipped: MockLoadResult["skipped"] = [];
  const nodes = draft.nodes.map((node) => {
    if (!steps.has(node.id)) return node;
    const first = firstOutputOf(node);
    const items = dataByNode.get(node.id)?.output?.[first];
    if (items && items.length > 0) {
      loaded.push({ nodeId: node.id, name: node.name, items: items.length });
      return { ...node, mock_output: structuredClone(items) as Item[] };
    }
    skipped.push({ nodeId: node.id, name: node.name });
    return node;
  });
  return { draft: { ...draft, nodes }, loaded, skipped };
}

/**
 * Finds child runs among recent runs. The API has no parent filter, so scan
 * newest-first until older than the parent or the page cap is reached.
 */
export async function findChildRuns(
  run: Pick<RunSummary, "id" | "created_at">,
  fetchPage: (after: RunCursor | null) => Promise<RunPage>,
  maxPages: number = CHILD_SCAN_PAGES,
): Promise<RunSummary[]> {
  const parentCreated = Date.parse(run.created_at);
  const children: RunSummary[] = [];
  let after: RunCursor | null = null;
  for (let page = 0; page < maxPages; page++) {
    const result = await fetchPage(after);
    for (const row of result.runs) {
      if (row.parent_run_id === run.id) children.push(row);
    }
    const oldest = result.runs.at(-1)?.created_at;
    if (!result.next || !oldest) break;
    if (Number.isFinite(parentCreated) && Date.parse(oldest) < parentCreated) break;
    after = result.next;
  }
  return children;
}
