import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useLocation } from "@tanstack/react-router";
import {
  ArrowLeftIcon,
  CircleXIcon,
  RefreshCwIcon,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import { Loading } from "@/components/ui/spinner";
import { StatusLabel } from "@/components/ui/status-label";
import { WorkflowCanvas, type CanvasHandle } from "@/features/canvas";
import { createEditorStore } from "@/features/editor-state";
import { formatDateTime } from "@/features/versions";
import { api, ApiError, followRun, type StreamState } from "@/lib/api";
import type { NodeDescriptor, RunDetail, RunSummary } from "@/lib/api/types";

import {
  applyRunEvent,
  cleanSearch,
  defaultStepId,
  EMPTY_LIVE,
  failureOf,
  findChildRuns,
  formatSpan,
  isActiveStatus,
  isTerminalStatus,
  listOnly,
  mergeLiveRun,
  MODE_LABELS,
  parseRunSearch,
  runDurationMs,
  shortRunId,
  STATUS_LABELS,
  toCanvasSteps,
  triggerName,
  type LiveRunState,
  type RunSearch,
} from "./lib";
import { RunActions } from "./RunActions";
import { RunTimeline } from "./RunTimeline";
import { StepPanel } from "./StepPanel";

function useLiveRun(runId: string, active: boolean) {
  const queryClient = useQueryClient();
  const [live, setLive] = useState<LiveRunState>(EMPTY_LIVE);
  const [streamState, setStreamState] = useState<StreamState>();

  useEffect(() => {
    if (!active) return;
    let mounted = true;
    const stop = followRun(runId, {
      onState: (state) => {
        if (mounted) setStreamState(state);
      },
      onEvent: (event) => {
        if (!mounted) return;
        setLive((current) => applyRunEvent(current, event));
        if (event.type === "run_finished") {
          void queryClient.invalidateQueries({ queryKey: ["run", runId] });
          void queryClient.invalidateQueries({ queryKey: ["runs"] });
        } else if (event.type === "snapshot" && isTerminalStatus(event.status)) {
          void queryClient.invalidateQueries({ queryKey: ["run", runId] });
          void queryClient.invalidateQueries({ queryKey: ["runs"] });
        } else if (event.type === "step_finished") {
          void queryClient.invalidateQueries({ queryKey: ["runs"] });
        }
      },
    });
    return () => {
      mounted = false;
      stop();
    };
  }, [active, queryClient, runId]);

  return { live, streamState };
}

function RunHeader({
  run,
  search,
  parentQuery,
  children,
  childrenError,
  retryChildren,
  streamLabel,
}: {
  run: RunDetail;
  search: RunSearch;
  parentQuery: { data: RunDetail | undefined; isError: boolean; error: unknown };
  children: RunSummary[] | undefined;
  childrenError: Error | null;
  retryChildren: () => void;
  streamLabel: string | null;
}) {
  const listSearch = cleanSearch(listOnly(search));
  const detailSearch = cleanSearch(search);
  const duration = runDurationMs(run);
  const hasRelations =
    Boolean(run.parent_run_id) ||
    Boolean(children && children.length > 0) ||
    Boolean(childrenError);
  return (
    <header className="border-b bg-panel">
      <div className="mx-auto flex w-full max-w-7xl flex-col gap-3 px-4 py-4 sm:px-6">
        <nav
          aria-label="Breadcrumb"
          className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground"
        >
          <Link
            to="/runs"
            search={listSearch}
            className="inline-flex items-center gap-1 hover:text-foreground hover:underline"
          >
            <ArrowLeftIcon aria-hidden className="size-3" />
            All runs
          </Link>
          <span aria-hidden>·</span>
          <Link
            to="/workflows/$workflowId/runs"
            params={{ workflowId: run.workflow_id }}
            search={listSearch}
            className="hover:text-foreground hover:underline"
          >
            Workflow runs
          </Link>
        </nav>

        <div className="flex flex-col gap-3 lg:flex-row lg:items-start lg:justify-between">
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h1 className="text-xl font-semibold break-words sm:text-2xl">
                {run.workflow_name}
              </h1>
              <StatusLabel status={run.status} badge />
              <span role="status" className="sr-only">
                Run status: {STATUS_LABELS[run.status]}
              </span>
              {streamLabel && (
                <span
                  role="status"
                  className="text-xs font-medium text-muted-foreground"
                >
                  {streamLabel}
                </span>
              )}
            </div>
            <p className="mt-1 text-sm text-muted-foreground">
              Run <span className="font-mono text-xs text-foreground">{run.id}</span>
              {" · "}
              {MODE_LABELS[run.mode]}
              {" · "}
              Trigger: {triggerName(run.definition, run.trigger_node)}
            </p>
            <dl className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground">
              <div>
                <dt className="inline">Started </dt>
                <dd className="inline tabular-nums">
                  {run.started_at ? (
                    <time dateTime={run.started_at} title={formatDateTime(run.started_at)}>
                      {formatDateTime(run.started_at)}
                    </time>
                  ) : (
                    "Not started"
                  )}
                </dd>
              </div>
              <div>
                <dt className="inline">Ended </dt>
                <dd className="inline tabular-nums">
                  {run.ended_at ? (
                    <time dateTime={run.ended_at} title={formatDateTime(run.ended_at)}>
                      {formatDateTime(run.ended_at)}
                    </time>
                  ) : (
                    "—"
                  )}
                </dd>
              </div>
              <div>
                <dt className="inline">Duration </dt>
                <dd className="inline tabular-nums">
                  {duration !== null
                    ? formatSpan(duration)
                    : isActiveStatus(run.status)
                      ? "In progress"
                      : "—"}
                </dd>
              </div>
              <div>
                <dt className="inline">Version </dt>
                <dd className="inline tabular-nums">
                  {run.version_id ? (
                    <span className="font-mono" title={run.version_id}>
                      {shortRunId(run.version_id)}
                    </span>
                  ) : (
                    "Draft"
                  )}
                </dd>
              </div>
            </dl>
          </div>
          <RunActions run={run} search={search} />
        </div>

        {hasRelations && (
          <div className="flex flex-col gap-2 border-t pt-3 text-xs">
            {run.parent_run_id && (
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-muted-foreground">Parent run</span>
                <Link
                  to="/runs/$runId"
                  params={{ runId: run.parent_run_id }}
                  search={detailSearch}
                  aria-label={`Parent run ${run.parent_run_id}`}
                  title={run.parent_run_id}
                  className="font-mono font-medium text-foreground underline-offset-4 hover:underline"
                >
                  {shortRunId(run.parent_run_id)}
                </Link>
                {parentQuery.data && (
                  <>
                    <StatusLabel status={parentQuery.data.status} badge />
                    <span className="text-muted-foreground">
                      {parentQuery.data.workflow_name}
                    </span>
                  </>
                )}
                {parentQuery.isError && (
                  <span className="text-muted-foreground">
                    {parentQuery.error instanceof ApiError && parentQuery.error.status === 404
                      ? "No longer saved."
                      : "Status unavailable."}
                  </span>
                )}
              </div>
            )}
            {children && children.length > 0 && (
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-muted-foreground">
                  Child {children.length === 1 ? "run" : "runs"}
                </span>
                <ul className="flex flex-wrap items-center gap-2">
                  {children.map((child) => (
                    <li key={child.id} className="flex items-center gap-1.5">
                      <Link
                        to="/runs/$runId"
                        params={{ runId: child.id }}
                        search={detailSearch}
                        aria-label={`Child run ${child.id}`}
                        title={child.id}
                        className="font-mono font-medium text-foreground underline-offset-4 hover:underline"
                      >
                        {shortRunId(child.id)}
                      </Link>
                      <StatusLabel status={child.status} badge />
                      <span className="text-muted-foreground">{child.workflow_name}</span>
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {childrenError && (
              <div className="flex items-center gap-2 text-muted-foreground">
                <span>Could not check for child runs.</span>
                <Button variant="ghost" size="xs" onClick={retryChildren}>
                  <RefreshCwIcon aria-hidden />
                  Try again
                </Button>
              </div>
            )}
          </div>
        )}
      </div>
    </header>
  );
}

function RunDetailContent({
  run,
  catalog,
  search,
  streamLabel,
  streamTexts,
}: {
  run: RunDetail;
  catalog: readonly NodeDescriptor[];
  search: RunSearch;
  streamLabel: string | null;
  streamTexts: Readonly<Record<string, string>>;
}) {
  const [editor] = useState(() => createEditorStore(run.definition, catalog));
  const { selection } = editor.use();
  const selectedId = selection.nodes.at(-1) ?? null;
  const canvasRef = useRef<CanvasHandle>(null);
  const initialised = useRef(false);

  const failure = useMemo(() => failureOf(run), [run]);
  const canvasSteps = useMemo(() => toCanvasSteps(run.steps), [run.steps]);

  useEffect(() => {
    if (initialised.current) return;
    initialised.current = true;
    const target = defaultStepId(run);
    if (target) editor.select([target]);
  }, [editor, run]);

  const parentQuery = useQuery({
    queryKey: ["run", run.parent_run_id],
    queryFn: ({ signal }) => api.run(run.parent_run_id!, signal),
    enabled: Boolean(run.parent_run_id),
  });

  const hasChildStep = run.definition.nodes.some((node) => node.type === "action.run_workflow");
  const childrenQuery = useQuery({
    queryKey: ["run-children", run.id],
    queryFn: ({ signal }) =>
      findChildRuns(run, (after) =>
        api.runs(
          {
            ...(after ? { after_created_at: after.created_at, after_id: after.id } : {}),
            limit: 100,
          },
          signal,
        ),
      ),
    enabled: hasChildStep,
  });

  const failedId = failure?.nodeId ?? null;
  const canShowFailed = Boolean(
    failedId && run.definition.nodes.some((node) => node.id === failedId),
  );

  return (
    <div className="min-h-full">
      <RunHeader
        run={run}
        search={search}
        parentQuery={parentQuery}
        children={childrenQuery.data}
        childrenError={childrenQuery.error}
        retryChildren={() => void childrenQuery.refetch()}
        streamLabel={streamLabel}
      />
      <div className="mx-auto flex w-full max-w-7xl flex-col gap-4 px-4 py-4 sm:px-6 sm:py-6">
        {failure && (
          <div
            role="alert"
            className="flex flex-col gap-3 rounded-lg border border-failed/40 bg-failed/5 p-4 sm:flex-row sm:items-start"
          >
            <CircleXIcon aria-hidden className="mt-0.5 size-5 shrink-0 text-failed" />
            <div className="min-w-0 flex-1">
              <p className="font-semibold text-failed">
                {failure.name ? `Failed at ${failure.name}` : "Run failed"}
              </p>
              <p className="mt-0.5 text-sm break-words text-foreground">
                {failure.error.message}
              </p>
              <p className="mt-1 text-xs text-muted-foreground">
                <span className="font-mono">{failure.error.code}</span>
                {failure.error.retryable ? " · Can be retried" : ""}
              </p>
            </div>
            {canShowFailed && (
              <Button
                variant="outline"
                onClick={() => failedId && canvasRef.current?.focusStep(failedId)}
              >
                Show step
              </Button>
            )}
          </div>
        )}

        <div className="grid grid-cols-1 gap-4 lg:grid-cols-[minmax(0,1fr)_380px] xl:grid-cols-[minmax(0,1fr)_420px]">
          <div className="h-[320px] overflow-hidden rounded-lg border bg-panel sm:h-[400px] lg:h-[460px]">
            <WorkflowCanvas
              ref={canvasRef}
              editor={editor}
              readOnly
              steps={canvasSteps}
            />
          </div>
          <StepPanel
            run={run}
            catalog={catalog}
            selectedId={selectedId}
            streamText={selectedId ? streamTexts[selectedId] : undefined}
          />
        </div>

        <RunTimeline
          run={run}
          failure={failure}
          selectedId={selectedId}
          onSelect={(nodeId) => editor.select([nodeId])}
        />
      </div>
    </div>
  );
}

export function RunDetailPage({ runId }: { runId: string }) {
  const searchStr = useLocation({ select: (location) => location.searchStr });
  const search = parseRunSearch(searchStr);

  const runQuery = useQuery({
    queryKey: ["run", runId],
    queryFn: ({ signal }) => api.run(runId, signal),
    refetchOnWindowFocus: false,
  });

  const run = runQuery.data;
  const active = run ? isActiveStatus(run.status) : false;
  const { live, streamState } = useLiveRun(runId, active);

  const catalogQuery = useQuery({
    queryKey: ["node-types"],
    queryFn: ({ signal }) => api.nodeTypes(signal),
    staleTime: Infinity,
    enabled: Boolean(run),
  });

  const effective = useMemo(() => {
    if (!run) return undefined;
    if (isTerminalStatus(run.status)) return run;
    return mergeLiveRun(run, live);
  }, [run, live]);

  const listSearch = cleanSearch(listOnly(search));
  const catalog = catalogQuery.data;

  if (runQuery.error) {
    return (
      <div className="mx-auto w-full max-w-6xl px-4 py-8">
        <div className="mb-3 flex flex-wrap gap-3">
          <Link
            to="/runs"
            search={listSearch}
            className="inline-flex items-center gap-1 text-sm text-muted-foreground hover:text-foreground hover:underline"
          >
            <ArrowLeftIcon aria-hidden className="size-4" />
            All runs
          </Link>
        </div>
        <h1 className="mb-4 text-2xl font-semibold">Run details</h1>
        <div className="rounded-lg border bg-panel">
          <QueryError error={runQuery.error} onRetry={() => void runQuery.refetch()} />
        </div>
      </div>
    );
  }

  if (!effective || (catalog === undefined && !catalogQuery.isError)) {
    return (
      <div className="mx-auto w-full max-w-6xl px-4 py-8">
        <Loading label="Loading run" />
      </div>
    );
  }

  const streamLabel =
    streamState === "open"
      ? "Live updates on"
      : streamState === "connecting"
        ? "Connecting to live updates…"
        : streamState === "reconnecting"
          ? "Reconnecting to live updates…"
          : null;
  const showStream = isActiveStatus(effective.status) ? streamLabel : null;

  return (
    <RunDetailContent
      key={runId}
      run={effective}
      catalog={catalog ?? []}
      search={search}
      streamLabel={showStream}
      streamTexts={live.texts}
    />
  );
}
