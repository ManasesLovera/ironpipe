import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { sessionExpired } from "@/lib/status";

import { api } from "./client";
import { followRun } from "./events";
import { ApiError } from "./http";
import type { RunEvent, RunEventKind } from "./types";

class FakeSource extends EventTarget {
  onopen: (() => void) | null = null;
  onerror: (() => void) | null = null;
  closed = false;
  close() {
    this.closed = true;
  }
  emit(id: number, kind: RunEventKind) {
    const event: RunEvent = { id, run_id: "r", at: "2026-12-25T00:00:00Z", ...kind };
    this.dispatchEvent(new MessageEvent(kind.type, { data: JSON.stringify(event) }));
  }
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(api, "run").mockResolvedValue({} as never);
  sessionExpired.set(false);
});
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

function follow() {
  const sources: FakeSource[] = [];
  const events: RunEvent[] = [];
  const states: string[] = [];
  const stop = followRun("r", {
    onEvent: (event) => events.push(event),
    onState: (state) => states.push(state),
    createSource: () => {
      const source = new FakeSource();
      sources.push(source);
      return source as unknown as EventSource;
    },
  });
  const latest = () => sources.at(-1)!;
  return { sources, events, states, stop, latest };
}

const snapshot: RunEventKind = { type: "snapshot", status: "running", steps: [] };
const text: RunEventKind = { type: "step_text", node_id: "a", text: "hi" };

it("delivers events once and closes when the run finishes", () => {
  const { events, states, latest } = follow();

  latest().emit(1, snapshot);
  latest().emit(2, text);
  latest().emit(2, text);
  latest().emit(3, { type: "run_finished", status: "success", error: null });

  expect(events.map((event) => event.type)).toEqual(["snapshot", "step_text", "run_finished"]);
  expect(latest().closed).toBe(true);
  expect(states.at(-1)).toBe("closed");
});

it("closes after the snapshot of a finished run", () => {
  const { latest } = follow();

  latest().emit(1, { type: "snapshot", status: "failed", steps: [] });

  expect(latest().closed).toBe(true);
});

it("reconnects after an error and accepts the new snapshot", async () => {
  const { sources, events, states, latest, stop } = follow();
  latest().emit(7, snapshot);

  latest().onerror!();
  await vi.advanceTimersByTimeAsync(1000);
  latest().emit(1, snapshot);
  latest().emit(2, text);

  expect(sources).toHaveLength(2);
  expect(sources[0]!.closed).toBe(true);
  expect(states).toContain("reconnecting");
  expect(events.map((event) => event.id)).toEqual([7, 1, 2]);
  stop();
});

it("waits longer after each failure", async () => {
  const { sources, latest, stop } = follow();

  latest().onerror!();
  await vi.advanceTimersByTimeAsync(1000);
  latest().onerror!();
  await vi.advanceTimersByTimeAsync(1999);
  expect(sources).toHaveLength(2);
  await vi.advanceTimersByTimeAsync(1);
  expect(sources).toHaveLength(3);
  stop();
});

it("gives up when the run no longer exists", async () => {
  vi.mocked(api.run).mockRejectedValue(
    new ApiError(404, { code: "not_found", message: "Gone", run_id: null, issues: [] }),
  );
  const { sources, states, latest } = follow();

  latest().onerror!();
  await vi.advanceTimersByTimeAsync(60_000);

  expect(sources).toHaveLength(1);
  expect(states.at(-1)).toBe("closed");
});

it("waits for a new sign-in before reconnecting", async () => {
  const { sources, latest, stop } = follow();
  sessionExpired.set(true);

  latest().onerror!();
  await vi.advanceTimersByTimeAsync(60_000);
  expect(sources).toHaveLength(1);

  sessionExpired.set(false);
  expect(sources).toHaveLength(2);
  stop();
});

it("does not reconnect after being stopped", async () => {
  const { sources, latest, stop } = follow();

  latest().onerror!();
  stop();
  await vi.advanceTimersByTimeAsync(60_000);

  expect(sources).toHaveLength(1);
});
