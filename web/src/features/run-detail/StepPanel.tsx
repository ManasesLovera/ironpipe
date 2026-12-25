import { useQuery } from "@tanstack/react-query";
import { CircleXIcon, InfoIcon } from "lucide-react";
import { createElement } from "react";

import { QueryError } from "@/components/app/QueryError";
import { Loading } from "@/components/ui/spinner";
import { StatusLabel } from "@/components/ui/status-label";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { stepIcon } from "@/features/canvas/icons";
import { DataViewer } from "@/features/data-viewer";
import { findDescriptor } from "@/features/editor-state";
import { formatDateTime } from "@/features/versions";
import { api, ApiError } from "@/lib/api";
import type {
  NodeDescriptor,
  RunDetail,
  RunStep,
  StepData,
  WorkflowNode,
} from "@/lib/api/types";

import {
  attemptsLabel,
  formatClock,
  formatSpan,
  REMOVED_DATA_NOTICE,
  hasItems,
} from "./lib";
import { StepLogs } from "./RunTimeline";

/** Shown when saved step data is gone because of settings or retention. */
export function RemovedDataNotice({ className }: { className?: string }) {
  return (
    <div
      role="note"
      className={
        "flex items-start gap-2 rounded-md border bg-muted/50 p-3 text-sm " + (className ?? "")
      }
    >
      <InfoIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
      <p>{REMOVED_DATA_NOTICE}</p>
    </div>
  );
}

function StepDataSection({
  runId,
  node,
  step,
}: {
  runId: string;
  node: WorkflowNode;
  step: RunStep;
}) {
  const query = useQuery({
    queryKey: ["run-step-data", runId, node.id, step.status, step.ended_at],
    queryFn: ({ signal }) => api.stepData(runId, node.id, signal),
  });

  if (query.isLoading) {
    return (
      <div className="rounded-md border">
        <Loading label="Loading step data" />
      </div>
    );
  }

  if (query.error) {
    if (query.error instanceof ApiError && query.error.status === 404) {
      return <RemovedDataNotice />;
    }
    return (
      <div className="rounded-md border">
        <QueryError error={query.error} onRetry={() => void query.refetch()} />
      </div>
    );
  }

  const data: StepData | undefined = query.data;
  if (!data) return null;
  const inputRemoved = data.input === null;
  const outputRemoved = data.output === null && (hasItems(step) || inputRemoved);
  const column = "flex min-h-0 min-w-0 flex-col";

  function side(
    label: "Input" | "Output",
    value: StepData["input"],
    removed: boolean,
  ) {
    if (removed) return <RemovedDataNotice />;
    if (value === null) {
      const pending = step.status === "running" || step.status === "waiting";
      return (
        <p className="p-4 text-sm text-muted-foreground">
          {pending
            ? `No ${label.toLowerCase()} yet.`
            : `No ${label.toLowerCase()} was saved for this step.`}
        </p>
      );
    }
    return <DataViewer label={label} data={value} />;
  }

  return (
    <Tabs defaultValue="output" className="gap-2">
      <TabsList aria-label="Step data" className="w-full">
        <TabsTrigger value="input">Input</TabsTrigger>
        <TabsTrigger value="output">Output</TabsTrigger>
      </TabsList>
      <TabsContent value="input" className={column}>
        {side("Input", data.input, inputRemoved)}
      </TabsContent>
      <TabsContent value="output" className={column}>
        {side("Output", data.output, outputRemoved)}
      </TabsContent>
    </Tabs>
  );
}

function StepDetails({
  run,
  node,
  step,
  descriptor,
  streamText,
}: {
  run: RunDetail;
  node: WorkflowNode;
  step: RunStep | undefined;
  descriptor: NodeDescriptor | undefined;
  streamText: string | undefined;
}) {
  const status = step?.status ?? (node.disabled ? "disabled" : "not_run");
  const duration =
    step?.duration_ms != null
      ? formatSpan(step.duration_ms)
      : step?.status === "waiting"
        ? "Waiting"
        : "—";
  const waitingSince =
    step?.status === "waiting" && step.started_at ? step.started_at : null;

  return (
    <aside
      aria-label="Step details"
      className="flex flex-col rounded-lg border bg-panel lg:h-[460px] lg:overflow-y-auto"
    >
      <header className="flex items-start gap-3 border-b px-4 py-3">
        <span className="grid size-8 shrink-0 place-items-center rounded-sm bg-muted">
          {createElement(stepIcon(descriptor?.icon), { "aria-hidden": true, className: "size-4.5" })}
        </span>
        <div className="min-w-0 flex-1">
          <h2 className="text-lg font-semibold break-words">{node.name}</h2>
          <p className="text-xs text-muted-foreground">{descriptor?.name ?? node.type}</p>
        </div>
        <StatusLabel status={status} badge />
      </header>

      <div className="flex flex-col gap-4 p-4">
        {step ? (
          <>
            <dl className="grid grid-cols-2 gap-x-4 gap-y-2 text-xs">
              <div className="flex flex-col">
                <dt className="text-muted-foreground">Duration</dt>
                <dd className="tabular-nums">{duration}</dd>
              </div>
              <div className="flex flex-col">
                <dt className="text-muted-foreground">Attempts</dt>
                <dd className="tabular-nums">
                  {step.attempts > 0 ? attemptsLabel(step.attempts) : "—"}
                </dd>
              </div>
              <div className="flex flex-col">
                <dt className="text-muted-foreground">Started</dt>
                <dd className="tabular-nums">
                  {step.started_at ? (
                    <time dateTime={step.started_at} title={formatDateTime(step.started_at)}>
                      {formatClock(step.started_at)}
                    </time>
                  ) : (
                    "—"
                  )}
                </dd>
              </div>
              <div className="flex flex-col">
                <dt className="text-muted-foreground">Ended</dt>
                <dd className="tabular-nums">
                  {step.ended_at ? (
                    <time dateTime={step.ended_at} title={formatDateTime(step.ended_at)}>
                      {formatClock(step.ended_at)}
                    </time>
                  ) : (
                    "—"
                  )}
                </dd>
              </div>
            </dl>

            {waitingSince && (
              <p className="text-xs text-waiting">
                Waiting since{" "}
                <time dateTime={waitingSince} title={formatDateTime(waitingSince)}>
                  {formatClock(waitingSince)}
                </time>
                .
              </p>
            )}

            {step.error && (
              <div className="flex flex-col gap-1 rounded-md border border-failed/40 bg-failed/5 p-3">
                <p className="flex items-center gap-1.5 text-sm font-medium text-failed">
                  <CircleXIcon aria-hidden className="size-4 shrink-0" />
                  Step failed
                </p>
                <p className="text-sm break-words">{step.error.message}</p>
                <p className="text-xs text-muted-foreground">
                  <span className="font-mono">{step.error.code}</span>
                  {step.error.retryable ? " · Retryable" : ""}
                </p>
                {step.error.details !== undefined && step.error.details !== null && (
                  <pre className="mt-1 overflow-x-auto rounded-sm border bg-card p-2 font-mono text-xs">
                    {JSON.stringify(step.error.details, null, 2)}
                  </pre>
                )}
              </div>
            )}

            <div className="flex flex-col gap-2">
              <h3 className="text-sm font-medium">Logs</h3>
              {step.logs.length > 0 ? (
                <StepLogs nodeName={node.name} step={step} />
              ) : (
                <p className="text-xs text-muted-foreground">No log messages for this step.</p>
              )}
            </div>

            {streamText && (
              <div className="flex flex-col gap-2">
                <h3 className="text-sm font-medium">Streamed output</h3>
                <pre
                  tabIndex={0}
                  aria-label="Streamed output"
                  className="max-h-48 overflow-auto rounded-md border bg-card p-2 font-mono text-xs whitespace-pre-wrap"
                >
                  {streamText}
                </pre>
              </div>
            )}

            <div className="flex flex-col gap-2">
              <h3 className="text-sm font-medium">Data</h3>
              <StepDataSection runId={run.id} node={node} step={step} />
            </div>
          </>
        ) : (
          <p className="text-sm text-muted-foreground">This step did not run in this run.</p>
        )}
      </div>
    </aside>
  );
}

export function StepPanel({
  run,
  catalog,
  selectedId,
  streamText,
}: {
  run: RunDetail;
  catalog: readonly NodeDescriptor[];
  selectedId: string | null;
  streamText: string | undefined;
}) {
  const node = selectedId
    ? run.definition.nodes.find((candidate) => candidate.id === selectedId)
    : undefined;
  if (!node) {
    return (
      <aside
        aria-label="Step details"
        className="flex flex-col rounded-lg border bg-panel lg:h-[460px]"
      >
        <div className="flex flex-1 flex-col items-center justify-center gap-2 px-4 py-10 text-center">
          <InfoIcon aria-hidden className="size-5 text-muted-foreground" />
          <h2 className="text-lg font-semibold">No step selected</h2>
          <p className="max-w-xs text-sm text-muted-foreground">
            Select a step on the canvas or in the timeline to see its data and logs.
          </p>
        </div>
      </aside>
    );
  }
  const step = run.steps.find((candidate) => candidate.node_id === node.id);
  return (
    <StepDetails
      key={node.id}
      run={run}
      node={node}
      step={step}
      descriptor={findDescriptor(catalog, node)}
      streamText={streamText}
    />
  );
}
