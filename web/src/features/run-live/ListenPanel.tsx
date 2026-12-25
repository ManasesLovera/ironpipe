import { CheckIcon, ClockIcon, CopyIcon, RadioTowerIcon } from "lucide-react";
import { useCallback, useEffect, useId, useRef, useState } from "react";

import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { api } from "@/lib/api";
import type { Listening } from "@/lib/api/types";

/** Seconds left before a listening session ends. */
export function countdown(expiresAt: string, now: number = Date.now()): number {
  const ends = Date.parse(expiresAt);
  if (!Number.isFinite(ends)) return 0;
  return Math.max(0, Math.ceil((ends - now) / 1000));
}

export function formatCountdown(seconds: number): string {
  const safe = Math.max(0, Math.floor(seconds));
  return `${Math.floor(safe / 60)}:${String(safe % 60).padStart(2, "0")}`;
}

export interface ListeningState {
  listening: Listening | null;
  starting: boolean;
  error: string | null;
  remaining: number;
  expired: boolean;
}

export interface UseListeningOptions {
  /** Called when a test run appears while listening. */
  onRun?: (runId: string, triggerNode: string) => void;
}

const POLL_MS = 2000;
const TICK_MS = 500;
/** The server's clock can be a little behind the browser's. */
const CLOCK_SLACK_MS = 2000;

/** Waits up to 120 seconds for one test event of a trigger. */
export function useListening(workflowId: string, triggerNode: string, options: UseListeningOptions = {}) {
  const [state, setState] = useState<ListeningState>({
    listening: null,
    starting: false,
    error: null,
    remaining: 0,
    expired: false,
  });
  const activeRef = useRef<Listening | null>(null);
  const sinceRef = useRef(0);
  const aliveRef = useRef(true);
  const onRunRef = useRef(options.onRun);
  useEffect(() => {
    onRunRef.current = options.onRun;
  }, [options.onRun]);

  const stopRemote = useCallback(() => {
    activeRef.current = null;
    void api.stopListening(workflowId).catch(() => {
      // Already ended, or the server is gone.
    });
  }, [workflowId]);

  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
      if (activeRef.current) stopRemote();
    };
  }, [stopRemote]);

  const start = useCallback(async () => {
    setState((old) => ({ ...old, starting: true, error: null, expired: false }));
    try {
      const listening = await api.listen(workflowId, triggerNode);
      if (!aliveRef.current) {
        void api.stopListening(workflowId).catch(() => {});
        return;
      }
      activeRef.current = listening;
      sinceRef.current = Date.now();
      setState({
        listening,
        starting: false,
        error: null,
        remaining: countdown(listening.expires_at),
        expired: false,
      });
    } catch (cause) {
      if (!aliveRef.current) return;
      const message = cause instanceof Error ? cause.message : "Couldn't listen for a test event. Try again.";
      setState((old) => ({ ...old, starting: false, error: message }));
    }
  }, [triggerNode, workflowId]);

  const stop = useCallback(() => {
    if (!activeRef.current) return;
    stopRemote();
    setState((old) => ({ ...old, listening: null, remaining: 0 }));
  }, [stopRemote]);

  // Countdown to the end of the listening window.
  useEffect(() => {
    const listening = state.listening;
    if (!listening) return;
    const tick = () => {
      if (!activeRef.current) return;
      const remaining = countdown(listening.expires_at);
      if (remaining <= 0) {
        stopRemote();
        setState((old) => ({ ...old, listening: null, remaining: 0, expired: true }));
        return;
      }
      setState((old) => (old.remaining === remaining ? old : { ...old, remaining }));
    };
    const id = setInterval(tick, TICK_MS);
    return () => clearInterval(id);
  }, [state.listening, stopRemote]);

  // A test event starts a run outside this tab; find it and follow it.
  useEffect(() => {
    if (!state.listening) return;
    const since = sinceRef.current;
    let cancelled = false;
    const poll = async () => {
      if (cancelled || !activeRef.current) return;
      try {
        const page = await api.runs({ workflow_id: workflowId, limit: 5 });
        if (cancelled || !activeRef.current) return;
        const found = page.runs.find((run) => {
          const created = Date.parse(run.created_at);
          return Number.isFinite(created) && created >= since - CLOCK_SLACK_MS;
        });
        if (found) {
          stopRemote();
          setState((old) => ({ ...old, listening: null, remaining: 0 }));
          onRunRef.current?.(found.id, found.trigger_node);
        }
      } catch {
        // A lost connection ends the wait on its own countdown.
      }
    };
    const id = setInterval(() => void poll(), POLL_MS);
    return () => {
      cancelled = true;
      clearInterval(id);
    };
  }, [state.listening, stopRemote, workflowId]);

  return { state, start, stop };
}

export interface ListenPanelProps {
  workflowId: string;
  triggerNode: string;
  triggerName: string;
  /** Called with a test run ID when a test event arrives. */
  onRun?: (runId: string, triggerNode: string) => void;
}

/** Starts listening for one test event and shows its address and countdown. */
export function ListenPanel({ workflowId, triggerNode, triggerName, onRun }: ListenPanelProps) {
  const { state, start, stop } = useListening(workflowId, triggerNode, { onRun });
  const inputId = useId();
  const [copied, setCopied] = useState<"idle" | "copied" | "blocked">("idle");
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  const copy = async () => {
    const url = state.listening?.url;
    if (!url) return;
    clearTimeout(timer.current);
    try {
      if (!navigator.clipboard) throw new Error("no clipboard");
      await navigator.clipboard.writeText(url);
      setCopied("copied");
    } catch {
      setCopied("blocked");
    }
    timer.current = setTimeout(() => setCopied("idle"), 2500);
  };

  return (
    <div className="flex flex-col gap-2">
      {state.listening ? (
        <div className="flex flex-col gap-2 rounded-lg border bg-card p-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <p className="text-sm font-medium">Listening for a test event for {triggerName}</p>
            <span className="inline-flex items-center gap-1 text-xs text-muted-foreground tabular-nums">
              <ClockIcon aria-hidden className="size-3.5" />
              {state.remaining > 0
                ? `Ends in ${formatCountdown(state.remaining)}`
                : "Ending…"}
            </span>
          </div>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor={inputId}>Test event address</Label>
            <div className="flex gap-2">
              <Input
                id={inputId}
                readOnly
                value={state.listening.url}
                className="font-mono text-sm"
                onFocus={(event) => event.currentTarget.select()}
              />
              <Button type="button" variant="outline" onClick={() => void copy()}>
                {copied === "copied" ? <CheckIcon aria-hidden /> : <CopyIcon aria-hidden />}
                {copied === "copied" ? "Copied" : "Copy address"}
              </Button>
            </div>
            {copied === "blocked" ? (
              <p role="alert" className="text-xs text-failed">
                Copying was blocked. Select the address and copy it.
              </p>
            ) : null}
          </div>
          <div className="flex items-center justify-between gap-2">
            <p className="text-xs text-muted-foreground">Send one request to this address to start a test run.</p>
            <Button type="button" variant="outline" size="sm" onClick={stop}>
              Stop listening
            </Button>
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <Button type="button" variant="outline" loading={state.starting} onClick={() => void start()}>
            <RadioTowerIcon aria-hidden />
            Listen for test event
          </Button>
          {state.expired ? <span className="text-xs text-muted-foreground">Listening ended. Start again to wait for one event.</span> : null}
        </div>
      )}
      {state.error ? (
        <p role="alert" className="text-xs text-failed">
          {state.error}
        </p>
      ) : null}
    </div>
  );
}
