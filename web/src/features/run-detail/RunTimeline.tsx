import { useMemo } from "react";

import { StatusLabel } from "@/components/ui/status-label";
import { portLabel } from "@/features/editor-state";
import { formatDateTime } from "@/features/versions";
import type { LogLevel, RunDetail, RunStep } from "@/lib/api/types";
import { cn } from "@/lib/utils";

import {
  attemptsLabel,
  formatClock,
  formatSpan,
  nodeName,
  type RunFailure,
} from "./lib";

const LEVEL_CLASS: Record<LogLevel, string> = {
  debug: "text-muted-foreground",
  info: "text-muted-foreground",
  warn: "text-waiting",
  error: "text-failed",
};

export function StepLogs({ nodeName: name, step }: { nodeName: string; step: RunStep }) {
  return (
    <ul
      aria-label={`Logs for ${name}`}
      className="flex flex-col gap-1 rounded-md border bg-card px-2.5 py-2 font-mono text-xs"
    >
      {step.logs.map((entry, index) => (
        <li key={index} className="flex gap-2 break-words">
          <span className={cn("w-11 shrink-0 uppercase", LEVEL_CLASS[entry.level])}>
            {entry.level}
          </span>
          <span className="min-w-0 whitespace-pre-wrap">{entry.message}</span>
        </li>
      ))}
    </ul>
  );
}

function Counts({ step }: { step: RunStep }) {
  const counts = Object.entries(step.item_counts).filter(([, count]) => count > 0);
  if (counts.length === 0) return null;
  return (
    <ul aria-label="Items by output" className="flex flex-wrap gap-1.5">
      {counts.map(([port, count]) => (
        <li
          key={port}
          className="rounded-sm border bg-card px-1.5 text-xs text-muted-foreground tabular-nums"
        >
          {portLabel(port) ?? port}: {count} {count === 1 ? "item" : "items"}
        </li>
      ))}
    </ul>
  );
}

function TimelineItem({
  step,
  name,
  selected,
  failed,
  onSelect,
}: {
  step: RunStep;
  name: string;
  selected: boolean;
  failed: boolean;
  onSelect: () => void;
}) {
  const duration =
    step.status === "waiting"
      ? step.started_at
        ? `Waiting since ${formatClock(step.started_at)}`
        : "Waiting"
      : step.duration_ms != null
        ? formatSpan(step.duration_ms)
        : null;
  return (
    <li className={cn("flex flex-col gap-2 px-4 py-3", failed && "bg-failed/5", selected && "bg-muted/50")}>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
        <button
          type="button"
          aria-pressed={selected}
          onClick={onSelect}
          className={cn(
            "min-w-0 rounded-sm text-left text-sm font-medium text-foreground underline-offset-4 hover:underline",
            selected && "underline",
          )}
        >
          {name}
        </button>
        <StatusLabel status={step.status} badge />
        <div className="ml-auto flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground tabular-nums">
          {duration && <span>{duration}</span>}
          {step.attempts > 0 && <span>{attemptsLabel(step.attempts)}</span>}
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
        {step.started_at && (
          <span>
            Started{" "}
            <time dateTime={step.started_at} title={formatDateTime(step.started_at)}>
              {formatClock(step.started_at)}
            </time>
          </span>
        )}
        {step.ended_at && (
          <span>
            Ended{" "}
            <time dateTime={step.ended_at} title={formatDateTime(step.ended_at)}>
              {formatClock(step.ended_at)}
            </time>
          </span>
        )}
        <Counts step={step} />
      </div>

      {step.error && (
        <p className="text-sm break-words text-failed">
          <span className="font-mono text-xs">{step.error.code}</span>{" "}
          {step.error.message}
        </p>
      )}

      {step.logs.length > 0 && <StepLogs nodeName={name} step={step} />}
    </li>
  );
}

export function RunTimeline({
  run,
  failure,
  selectedId,
  onSelect,
}: {
  run: RunDetail;
  failure: RunFailure | null;
  selectedId: string | null;
  onSelect: (nodeId: string) => void;
}) {
  const steps = useMemo(
    () => [...run.steps].sort((a, b) => a.seq - b.seq),
    [run.steps],
  );
  return (
    <section aria-labelledby="run-timeline-heading" className="rounded-lg border bg-panel">
      <header className="flex items-center justify-between gap-3 border-b px-4 py-3">
        <h2 id="run-timeline-heading" className="text-lg font-semibold">
          Timeline
        </h2>
        <span className="text-xs text-muted-foreground tabular-nums">
          {steps.length} {steps.length === 1 ? "step" : "steps"}
        </span>
      </header>
      {steps.length === 0 ? (
        <p className="px-4 py-6 text-sm text-muted-foreground">No steps have run yet.</p>
      ) : (
        <ol aria-label="Run timeline" className="divide-y">
          {steps.map((step) => (
            <TimelineItem
              key={step.node_id}
              step={step}
              name={nodeName(run.definition, step.node_id)}
              selected={selectedId === step.node_id}
              failed={failure?.nodeId === step.node_id || step.status === "failed"}
              onSelect={() => onSelect(step.node_id)}
            />
          ))}
        </ol>
      )}
    </section>
  );
}
