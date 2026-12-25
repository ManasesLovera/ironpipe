import "@/components/app/test-env";

import { act, cleanup, fireEvent, render, screen } from "@testing-library/preact";
import { afterEach, describe, expect, it, vi } from "vitest";

import { api } from "@/lib/api";
import type { RunDetail, RunEvent, RunSummary, StepSummary } from "@/lib/api/types";

import { applyRunEvent, countdown, detailSteps, emptyLive, formatCountdown, ListenPanel, type LiveState } from ".";
import { RunLiveBanner } from "./RunLiveBanner";

const event = (id: number, kind: RunEvent["type"], rest: Record<string, unknown>): RunEvent =>
  ({ id, run_id: "r", at: "2026-12-25T12:00:00Z", type: kind, ...rest }) as RunEvent;

const run = (id: string, mode: RunSummary["mode"], trigger_node: string, created_at = "2026-12-25T11:59:50Z"): RunSummary =>
  ({
    id,
    workflow_id: "wf",
    workflow_name: "Workflow",
    version_id: null,
    trigger_node,
    mode,
    status: "success",
    parent_run_id: null,
    error: null,
    created_at,
    started_at: created_at,
    ended_at: created_at,
  }) as RunSummary;

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("run state folding", () => {
  it("updates statuses, item counts, logs, and text as events arrive", () => {
    let state: LiveState = emptyLive;
    state = applyRunEvent(state, event(1, "snapshot", { status: "running", steps: [] }));
    state = applyRunEvent(state, event(2, "step_started", { node_id: "a", seq: 1, attempt: 1 }));
    expect(state.steps).toEqual([{ node_id: "a", seq: 1, status: "running", item_counts: {}, duration_ms: null, error: null }]);
    state = applyRunEvent(state, event(3, "step_text", { node_id: "a", text: "Hel" }));
    state = applyRunEvent(state, event(4, "step_text", { node_id: "a", text: "lo" }));
    state = applyRunEvent(state, event(5, "step_log", { node_id: "a", entry: { level: "info", message: "ok" } }));
    state = applyRunEvent(
      state,
      event(6, "step_finished", { node_id: "a", seq: 1, status: "success", item_counts: { main: 2 }, duration_ms: 12, error: null }),
    );
    expect(state.texts.a).toBe("Hello");
    expect(state.logs.a).toEqual([{ level: "info", message: "ok" }]);
    expect(state.steps[0]).toMatchObject({ status: "success", item_counts: { main: 2 }, duration_ms: 12 });

    state = applyRunEvent(state, event(7, "run_waiting", {}));
    expect(state.status).toBe("waiting");
    state = applyRunEvent(state, event(8, "run_finished", { status: "failed", error: null }));
    expect(state.status).toBe("failed");
  });

  it("takes the stored run's step summaries as the truth", () => {
    const steps = [
      { node_id: "b", seq: 2, status: "failed", item_counts: {}, duration_ms: 5, error: null, logs: [], attempts: 1, started_at: null, ended_at: null },
      { node_id: "a", seq: 1, status: "success", item_counts: { main: 1 }, duration_ms: 2, error: null, logs: [], attempts: 1, started_at: null, ended_at: null },
    ] as RunDetail["steps"];
    expect(detailSteps({ steps } as RunDetail)).toEqual<StepSummary[]>([
      { node_id: "a", seq: 1, status: "success", item_counts: { main: 1 }, duration_ms: 2, error: null },
      { node_id: "b", seq: 2, status: "failed", item_counts: {}, duration_ms: 5, error: null },
    ]);
  });
});

describe("live banner", () => {
  it("shows errors, item counts, reconnect state, and cancel", () => {
    const onCancel = vi.fn();
    const state: LiveState = {
      ...emptyLive,
      runId: "r",
      status: "failed",
      stream: "reconnecting",
      error: { node_id: "a", error: { code: "x", message: "It broke.", retryable: false } },
      steps: [
        { node_id: "a", seq: 1, status: "success", item_counts: { main: 1 }, duration_ms: 1, error: null },
        { node_id: "b", seq: 2, status: "failed", item_counts: {}, duration_ms: 1, error: { code: "x", message: "It broke.", retryable: false } },
      ],
    };
    render(<RunLiveBanner state={state} nameOf={(id) => (id === "a" ? "First" : "Second")} onCancel={onCancel} />);
    expect(screen.getByText("Connection lost. Reconnecting to run…")).toBeInTheDocument();
    expect(screen.getByText("Second: It broke.")).toBeInTheDocument();
    expect(screen.getByText("First: 1 item")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Cancel run" })).not.toBeInTheDocument();
  });
});

describe("live banner when the result is unavailable", () => {
  it("does not keep showing an active run or a cancel button", () => {
    const state: LiveState = {
      ...emptyLive,
      runId: "r",
      status: "running",
      stream: "closed",
      resultUnavailable: true,
    };
    render(<RunLiveBanner state={state} nameOf={(id) => id} onCancel={vi.fn()} />);
    expect(screen.getByText(/its result is not available/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Cancel run" })).not.toBeInTheDocument();
    expect(screen.queryByText("Running")).not.toBeInTheDocument();
  });
});

describe("listening for a test event", () => {
  it("formats countdowns", () => {
    expect(formatCountdown(0)).toBe("0:00");
    expect(formatCountdown(5)).toBe("0:05");
    expect(formatCountdown(60)).toBe("1:00");
    expect(formatCountdown(125)).toBe("2:05");
    expect(countdown("2026-12-25T12:02:00Z", Date.parse("2026-12-25T12:00:00Z"))).toBe(120);
    expect(countdown("not a date", Date.now())).toBe(0);
    expect(countdown("2026-12-25T11:59:00Z", Date.parse("2026-12-25T12:00:00Z"))).toBe(0);
  });

  it("shows the address, counts down, stops on request, and ends when time runs out", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-25T12:00:00Z"));
    vi.spyOn(api, "listen").mockResolvedValue({
      url: "http://localhost:7878/hook-test/orders",
      expires_at: "2026-12-25T12:02:00Z",
    });
    const stopListening = vi.spyOn(api, "stopListening").mockResolvedValue(undefined);
    vi.spyOn(api, "runs").mockResolvedValue({ runs: [], next: null });

    render(<ListenPanel workflowId="wf" triggerNode="hook" triggerName="Orders hook" />);
    fireEvent.click(screen.getByRole("button", { name: "Listen for test event" }));
    await act(async () => {
      await vi.runOnlyPendingTimersAsync();
    });
    expect(screen.getByLabelText("Test event address")).toHaveValue("http://localhost:7878/hook-test/orders");
    expect(screen.getByText("Ends in 2:00")).toBeInTheDocument();

    await act(async () => {
      await vi.advanceTimersByTimeAsync(60_000);
    });
    expect(screen.getByText("Ends in 1:00")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Stop listening" }));
    expect(stopListening).toHaveBeenCalledWith("wf");
    expect(screen.getByRole("button", { name: "Listen for test event" })).toBeInTheDocument();

    // Listening again runs out on its own and stops on the server.
    stopListening.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Listen for test event" }));
    await act(async () => {
      await vi.runOnlyPendingTimersAsync();
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(120_000);
    });
    expect(stopListening).toHaveBeenCalledWith("wf");
    expect(screen.getByText(/Listening ended/)).toBeInTheDocument();
  });

  it("follows only a new test run for this trigger, even when the server clock is behind", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-25T12:00:00Z"));
    vi.spyOn(api, "listen").mockResolvedValue({
      url: "http://localhost:7878/hook-test/orders",
      expires_at: "2026-12-25T12:02:00Z",
    });
    const stopListening = vi.spyOn(api, "stopListening").mockResolvedValue(undefined);
    const onRun = vi.fn();
    const baseline = run("run_old_test", "test", "hook");
    const polls = [
      { runs: [], next: null },
      {
        runs: [
          run("run_published", "published", "hook"),
          run("run_other_tab", "manual", "hook"),
          run("run_other_trigger", "test", "other"),
          baseline,
        ],
        next: null,
      },
      {
        // The server clock is 10 seconds behind; the real test run still matches.
        runs: [run("run_event", "test", "hook", "2026-12-25T11:59:50Z")],
        next: null,
      },
    ];
    let call = 0;
    const runs = vi.spyOn(api, "runs").mockImplementation(async () => {
      const page = polls[Math.min(call, polls.length - 1)]!;
      if (call === 0) page.runs = [baseline];
      call++;
      return page;
    });

    render(<ListenPanel workflowId="wf" triggerNode="hook" triggerName="Orders hook" onRun={onRun} />);
    fireEvent.click(screen.getByRole("button", { name: "Listen for test event" }));
    await act(async () => {
      await vi.runOnlyPendingTimersAsync();
    });
    expect(runs).toHaveBeenCalled();
    expect(screen.getByLabelText("Test event address")).toBeInTheDocument();

    // Published, manual, other-trigger, and pre-existing runs are ignored.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(onRun).not.toHaveBeenCalled();
    expect(stopListening).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Test event address")).toBeInTheDocument();

    // A new test run for this trigger is followed, without a clock cutoff.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2000);
    });
    expect(onRun).toHaveBeenCalledWith("run_event", "hook");
    expect(stopListening).toHaveBeenCalledWith("wf");
    expect(screen.queryByLabelText("Test event address")).not.toBeInTheDocument();
  });

  it("saves before listening and shows the save error instead of listening", async () => {
    vi.useFakeTimers();
    const listen = vi.spyOn(api, "listen").mockResolvedValue({
      url: "http://localhost:7878/hook-test/orders",
      expires_at: "2026-12-25T12:02:00Z",
    });
    const runs = vi.spyOn(api, "runs").mockResolvedValue({ runs: [], next: null });
    const beforeListen = vi.fn().mockResolvedValue({ ok: false, message: "Couldn't save your changes. Offline." });

    render(<ListenPanel workflowId="wf" triggerNode="hook" triggerName="Orders hook" beforeListen={beforeListen} />);
    fireEvent.click(screen.getByRole("button", { name: "Listen for test event" }));
    await act(async () => {});
    expect(beforeListen).toHaveBeenCalledTimes(1);
    expect(screen.getByText("Couldn't save your changes. Offline.")).toBeInTheDocument();
    expect(listen).not.toHaveBeenCalled();
    expect(runs).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Listen for test event" })).toBeInTheDocument();

    // A successful save runs before the baseline read and the listen call.
    const order: string[] = [];
    beforeListen.mockImplementation(async () => {
      order.push("save");
      return { ok: true };
    });
    runs.mockImplementation(async () => {
      order.push("runs");
      return { runs: [], next: null };
    });
    listen.mockImplementation(async () => {
      order.push("listen");
      return { url: "http://localhost:7878/hook-test/orders", expires_at: "2026-12-25T12:02:00Z" };
    });
    fireEvent.click(screen.getByRole("button", { name: "Listen for test event" }));
    await act(async () => {});
    expect(order).toEqual(["save", "runs", "listen"]);
  });
});
