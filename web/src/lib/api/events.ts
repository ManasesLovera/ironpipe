import { sessionExpired } from "@/lib/status";

import { api } from "./client";
import type { RunEvent, RunEventType, RunStatus } from "./types";

export type StreamState = "connecting" | "open" | "reconnecting" | "closed";

export interface RunStreamOptions {
  onEvent: (event: RunEvent) => void;
  onState?: (state: StreamState) => void;
  /** Replaceable in tests. */
  createSource?: (url: string) => EventSource;
}

const TYPES: Record<RunEventType, true> = {
  snapshot: true,
  run_started: true,
  step_started: true,
  step_log: true,
  step_text: true,
  step_finished: true,
  run_waiting: true,
  run_finished: true,
};

const FINISHED: RunStatus[] = ["success", "failed", "cancelled"];
const MAX_DELAY_MS = 15_000;

/**
 * Follows a run until it finishes. Every connection begins with a `snapshot`
 * event that replaces the client's state, so nothing is missed on reconnect.
 * Returns a function that stops following.
 */
export function followRun(runId: string, options: RunStreamOptions): () => void {
  const { onEvent, onState, createSource = (url) => new EventSource(url) } = options;
  const url = `/api/runs/${encodeURIComponent(runId)}/events`;
  let source: EventSource | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let delay = 1000;
  let stopped = false;

  function stop() {
    if (stopped) return;
    stopped = true;
    clearTimeout(timer);
    source?.close();
    onState?.("closed");
  }

  function connect() {
    const current = createSource(url);
    source = current;
    // Event IDs only need to increase within one connection.
    let lastId = -Infinity;

    current.onopen = () => {
      delay = 1000;
      onState?.("open");
    };

    for (const type of Object.keys(TYPES) as RunEventType[]) {
      current.addEventListener(type, (message: MessageEvent<string>) => {
        if (stopped || current !== source) return;
        const eventId = Number(message.lastEventId);
        if (type !== "snapshot" && eventId <= lastId) return;
        lastId = eventId;
        let data: unknown;
        try {
          data = JSON.parse(message.data);
        } catch {
          reconnect(); // A damaged event: start again from a fresh snapshot.
          return;
        }
        const event = { id: eventId, type, data } as RunEvent;
        onEvent(event);
        if (
          event.type === "run_finished" ||
          (event.type === "snapshot" && FINISHED.includes(event.data.run.status))
        ) {
          // Otherwise EventSource would reconnect when the server closes the stream.
          stop();
        }
      });
    }

    current.onerror = () => {
      if (stopped || current !== source) return;
      reconnect();
    };
  }

  function reconnect() {
    source?.close();
    source = undefined;
    onState?.("reconnecting");
    timer = setTimeout(async () => {
      // EventSource hides the status code, so ask whether we are still signed in
      // and whether the run still exists.
      try {
        await api.run(runId);
      } catch (error) {
        const status = (error as { status?: number }).status;
        if (status === 404) return stop();
      }
      if (stopped) return;
      if (sessionExpired.get()) {
        // Wait for the person to sign in again.
        const unsubscribe = sessionExpired.subscribe(() => {
          if (sessionExpired.get()) return;
          unsubscribe();
          if (!stopped) connect();
        });
        return;
      }
      connect();
    }, delay);
    delay = Math.min(delay * 2, MAX_DELAY_MS);
  }

  onState?.("connecting");
  connect();
  return stop;
}
