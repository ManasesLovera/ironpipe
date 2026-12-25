import { CircleAlertIcon, LoaderCircleIcon, WifiOffIcon, XIcon } from "lucide-react";

import { Button } from "@/components/ui/button";
import { StatusLabel } from "@/components/ui/status-label";
import type { StepSummary } from "@/lib/api/types";

import { isActive, type LiveState } from "./live";

export interface RunLiveBannerProps {
  state: LiveState;
  /** Step name by node ID. */
  nameOf: (nodeId: string) => string;
  onCancel: () => void;
  onDismissError?: () => void;
}

function describeItemCounts(step: StepSummary): string {
  const entries = Object.entries(step.item_counts);
  return entries
    .map(([port, count]) => `${port === "main" ? "" : `${port} `}${count} ${count === 1 ? "item" : "items"}`)
    .join(", ");
}

/**
 * The live state of the current run, shown over the canvas: status, item counts,
 * taken paths, failures, cancel, and reconnect state.
 */
export function RunLiveBanner({ state, nameOf, onCancel }: RunLiveBannerProps) {
  if (!state.runId && !state.startError) return null;
  const active = isActive(state.status) && !state.resultUnavailable;
  const errors: string[] = [];
  if (state.status === "failed" || state.error) {
    if (state.error) {
      const label = state.error.node_id ? `${nameOf(state.error.node_id)}: ` : "";
      errors.push(`${label}${state.error.error.message}`);
    } else {
      errors.push("The run failed.");
    }
  }
  for (const step of state.steps) {
    if (step.error) {
      const message = `${nameOf(step.node_id)}: ${step.error.message}`;
      if (!errors.includes(message)) errors.push(message);
    }
  }
  const finishedCounts = state.steps
    .filter((step) => step.status === "success" || step.status === "failed")
    .map((step) => ({ step, counts: describeItemCounts(step) }))
    .filter(({ counts }) => counts);

  return (
    <div
      role="status"
      aria-live="polite"
      className="pointer-events-none absolute inset-x-2 top-2 z-10 flex justify-center"
    >
      <div className="pointer-events-auto flex max-w-xl min-w-0 flex-col gap-1.5 rounded-lg border bg-card px-3 py-2 text-sm shadow-(--shadow-overlay)">
        <div className="flex flex-wrap items-center gap-2">
          {state.status && !state.resultUnavailable ? <StatusLabel status={state.status} badge /> : null}
          {state.stream === "connecting" && active ? (
            <span className="inline-flex items-center gap-1 text-xs text-muted-foreground">
              <LoaderCircleIcon aria-hidden className="size-3.5 motion-safe:animate-spin" />
              Connecting
            </span>
          ) : null}
          {state.stream === "reconnecting" ? (
            <span className="inline-flex items-center gap-1 text-xs text-failed">
              <WifiOffIcon aria-hidden className="size-3.5" />
              Connection lost. Reconnecting to run…
            </span>
          ) : null}
          {active ? (
            <Button variant="outline" size="sm" className="ml-auto" loading={state.cancelling} onClick={onCancel}>
              Cancel run
            </Button>
          ) : null}
        </div>
        {finishedCounts.length > 0 ? (
          <ul aria-label="Items produced" className="flex flex-wrap gap-x-3 gap-y-0.5 text-xs text-muted-foreground tabular-nums">
            {finishedCounts.map(({ step, counts }) => (
              <li key={step.node_id}>
                {nameOf(step.node_id)}: {counts}
              </li>
            ))}
          </ul>
        ) : null}
        {state.resultUnavailable ? (
          <p className="text-xs text-muted-foreground">
            The run ended, but its result is not available. This workflow does not keep every finished run.
          </p>
        ) : null}
        {state.status === "waiting" ? (
          <p className="text-xs text-waiting">The run is waiting for something outside the workflow.</p>
        ) : null}
        {errors.length > 0 ? (
          <ul aria-label="Run errors" className="flex flex-col gap-0.5 text-xs text-failed">
            {errors.map((error) => (
              <li key={error} className="flex items-start gap-1.5">
                <CircleAlertIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" />
                <span className="break-words">{error}</span>
              </li>
            ))}
          </ul>
        ) : null}
        {state.cancelError ? (
          <p role="alert" className="flex items-start gap-1.5 text-xs text-failed">
            <CircleAlertIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" />
            {state.cancelError}
          </p>
        ) : null}
      </div>
    </div>
  );
}

export function RunStartError({ message, onDismiss }: { message: string; onDismiss?: () => void }) {
  return (
    <div role="alert" className="flex items-start gap-2 rounded-md border border-failed/40 bg-failed/5 px-3 py-2 text-sm text-failed">
      <CircleAlertIcon aria-hidden className="mt-0.5 size-4 shrink-0" />
      <span className="min-w-0 flex-1 break-words">{message}</span>
      {onDismiss ? (
        <Button variant="ghost" size="icon-xs" aria-label="Dismiss error" onClick={onDismiss}>
          <XIcon aria-hidden />
        </Button>
      ) : null}
    </div>
  );
}
