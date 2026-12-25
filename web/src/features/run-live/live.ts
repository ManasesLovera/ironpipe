import { useCallback, useEffect, useRef, useState } from "react";

import { api, ApiError, followRun, type StreamState } from "@/lib/api";
import type {
  LogEntry,
  ManualRunRequest,
  RunDetail,
  RunError,
  RunEvent,
  RunStatus,
  StepSummary,
} from "@/lib/api/types";

/** What the editor shows while a run starts, runs, and settles. */
export interface LiveState {
  runId: string | null;
  status: RunStatus | null;
  steps: StepSummary[];
  error: RunError | null;
  stream: StreamState | "idle";
  logs: Record<string, LogEntry[]>;
  texts: Record<string, string>;
  starting: boolean;
  startError: string | null;
  cancelling: boolean;
  cancelError: string | null;
  /** The stored run once the stream finished; it replaces the live values. */
  detail: RunDetail | null;
  /** The run ended without a stored result, such as one removed by save_runs. */
  resultUnavailable: boolean;
}

export const emptyLive: LiveState = {
  runId: null,
  status: null,
  steps: [],
  error: null,
  stream: "idle",
  logs: {},
  texts: {},
  starting: false,
  startError: null,
  cancelling: false,
  cancelError: null,
  detail: null,
  resultUnavailable: false,
};

export type StartOutcome = { ok: true; runId: string } | { ok: false; message: string };
export type ActionOutcome = { ok: true } | { ok: false; message: string };

const FINISHED: readonly RunStatus[] = ["success", "failed", "cancelled"];
export const isActive = (status: RunStatus | null) =>
  status === "queued" || status === "running" || status === "waiting";

/** The summary fields the live view and the run detail share. */
export function toStepSummary(step: StepSummary): StepSummary {
  return {
    node_id: step.node_id,
    seq: step.seq,
    status: step.status,
    item_counts: step.item_counts,
    duration_ms: step.duration_ms,
    error: step.error,
  };
}

/** Step summaries of a stored run, exactly as `GET /api/runs/{id}` reports them. */
export function detailSteps(detail: RunDetail): StepSummary[] {
  return [...detail.steps].sort((a, b) => a.seq - b.seq).map(toStepSummary);
}

const sortSteps = (steps: StepSummary[]) => [...steps].sort((a, b) => a.seq - b.seq);

function putStep(steps: StepSummary[], next: StepSummary) {
  return sortSteps([...steps.filter((step) => step.node_id !== next.node_id), next]);
}

/** One event folded into the live state. Exported so the rules can be tested alone. */
export function applyRunEvent(state: LiveState, event: RunEvent): LiveState {
  switch (event.type) {
    case "snapshot":
      return { ...state, status: event.status, steps: sortSteps(event.steps.map(toStepSummary)), error: null };
    case "run_started":
      return { ...state, status: "running" };
    case "step_started":
      return {
        ...state,
        status: state.status === "queued" || state.status === null ? "running" : state.status,
        steps: putStep(state.steps, {
          node_id: event.node_id,
          seq: event.seq,
          status: "running",
          item_counts: {},
          duration_ms: null,
          error: null,
        }),
      };
    case "step_log":
      return {
        ...state,
        logs: { ...state.logs, [event.node_id]: [...(state.logs[event.node_id] ?? []), event.entry] },
      };
    case "step_text":
      return {
        ...state,
        texts: { ...state.texts, [event.node_id]: `${state.texts[event.node_id] ?? ""}${event.text}` },
      };
    case "step_finished":
      return { ...state, steps: putStep(state.steps, toStepSummary(event)) };
    case "run_waiting":
      return { ...state, status: "waiting" };
    case "run_finished":
      return { ...state, status: event.status, error: event.error };
  }
}

export interface LiveRunOptions {
  /** Called with the stored run after every finished run. */
  onFinished?: (detail: RunDetail) => void;
}

/**
 * Starts draft runs and follows them live. Once a run ends, its stored detail is
 * read back, so the canvas always ends up showing the same statuses, item counts,
 * and errors as the run history.
 */
export function useLiveRun(workflowId: string, options: LiveRunOptions = {}) {
  const [state, setState] = useState<LiveState>(emptyLive);
  const stopRef = useRef<(() => void) | null>(null);
  const currentRef = useRef<string | null>(null);
  const tokenRef = useRef(0);
  const settleTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const aliveRef = useRef(true);
  const finishedRef = useRef(options.onFinished);
  useEffect(() => {
    finishedRef.current = options.onFinished;
  }, [options.onFinished]);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      clearTimeout(settleTimer.current);
      settleTimer.current = undefined;
      stopRef.current?.();
      stopRef.current = null;
      currentRef.current = null;
    };
  }, []);

  const stopFollowing = useCallback(() => {
    clearTimeout(settleTimer.current);
    settleTimer.current = undefined;
    stopRef.current?.();
    stopRef.current = null;
  }, []);

  const settle = useCallback(async function settleRun(runId: string, token: number, attempt = 0): Promise<void> {
    try {
      const detail = await api.run(runId);
      if (!aliveRef.current || token !== tokenRef.current || currentRef.current !== runId) return;
      setState((old) => ({
        ...old,
        status: detail.status,
        error: detail.error,
        // The stored run is the source of truth for what the canvas shows.
        steps: detailSteps(detail),
        detail,
        cancelling: false,
      }));
      finishedRef.current?.(detail);
    } catch (cause) {
      if (!aliveRef.current || token !== tokenRef.current || currentRef.current !== runId) return;
      // A removed run has nothing to reconcile; a lost connection is worth retrying.
      if (cause instanceof ApiError && cause.status === 404) return;
      if (attempt >= 4) return;
      settleTimer.current = setTimeout(() => {
        settleTimer.current = undefined;
        void settleRun(runId, token, attempt + 1);
      }, 1000 * 2 ** attempt);
    }
  }, []);

  const watch = useCallback(
    (runId: string, token: number) => {
      stopRef.current?.();
      stopRef.current = followRun(runId, {
        onEvent(event) {
          if (currentRef.current !== runId) return;
          setState((old) => applyRunEvent(old, event));
          const settled =
            event.type === "run_finished" || (event.type === "snapshot" && FINISHED.includes(event.status));
          if (settled) void settle(runId, token);
        },
        onState(stream) {
          if (currentRef.current !== runId) return;
          if (!aliveRef.current) return;
          setState((old) => {
            // The stream can close without a finished status when the run was
            // removed before its result could be read (save_runs none/failed).
            if (stream === "closed" && isActive(old.status) && !old.resultUnavailable) {
              return { ...old, stream, resultUnavailable: true, cancelling: false };
            }
            return { ...old, stream };
          });
        },
      });
    },
    [settle],
  );

  /** Shows an existing run, such as one started by a test event. */
  const follow = useCallback(
    (runId: string) => {
      stopFollowing();
      const token = ++tokenRef.current;
      currentRef.current = runId;
      setState({ ...emptyLive, runId, status: "queued", stream: "connecting" });
      watch(runId, token);
    },
    [stopFollowing, watch],
  );

  const start = useCallback(
    async (request: ManualRunRequest = {}): Promise<StartOutcome> => {
      stopFollowing();
      const token = ++tokenRef.current;
      currentRef.current = null;
      setState({ ...emptyLive, starting: true });
      let runId: string;
      try {
        const started = await api.runWorkflow(workflowId, request);
        runId = started.run_id;
      } catch (cause) {
        if (!aliveRef.current || token !== tokenRef.current) return { ok: false, message: "The run was replaced." };
        const message = cause instanceof Error ? cause.message : "Couldn't start the run. Try again.";
        setState((old) => ({ ...old, starting: false, startError: message }));
        return { ok: false, message };
      }
      if (!aliveRef.current || token !== tokenRef.current) return { ok: true, runId };
      currentRef.current = runId;
      setState((old) => ({
        ...old,
        starting: false,
        startError: null,
        runId,
        status: "queued",
        stream: "connecting",
      }));
      watch(runId, token);
      return { ok: true, runId };
    },
    [stopFollowing, watch, workflowId],
  );

  const cancel = useCallback(async (): Promise<ActionOutcome> => {
    const runId = currentRef.current;
    if (!runId) return { ok: false, message: "There is no run to cancel." };
    setState((old) => ({ ...old, cancelling: true, cancelError: null }));
    try {
      await api.cancelRun(runId);
      if (aliveRef.current && currentRef.current === runId) {
        setState((old) => ({ ...old, cancelling: false }));
      }
      return { ok: true };
    } catch (cause) {
      const message = cause instanceof Error ? cause.message : "Couldn't cancel the run. Try again.";
      if (aliveRef.current && currentRef.current === runId) {
        setState((old) => ({ ...old, cancelling: false, cancelError: message }));
      }
      return { ok: false, message };
    }
  }, []);

  const reset = useCallback(() => {
    stopFollowing();
    tokenRef.current++;
    currentRef.current = null;
    setState(emptyLive);
  }, [stopFollowing]);

  return { state, start, follow, cancel, reset };
}
