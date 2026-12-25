import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { Link, useLocation, useNavigate } from "@tanstack/react-router";
import {
  ChevronRightIcon,
  ExternalLinkIcon,
  HistoryIcon,
  RefreshCwIcon,
  SearchXIcon,
  XIcon,
} from "lucide-react";
import { useState } from "react";

import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import { DataTable, type Column } from "@/components/ui/data-table";
import { EmptyState } from "@/components/ui/empty-state";
import { Label } from "@/components/ui/label";
import { PageHeader } from "@/components/ui/page-header";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Loading } from "@/components/ui/spinner";
import { StatusLabel } from "@/components/ui/status-label";
import { formatDateTime, formatRelativeTime } from "@/features/versions";
import { api } from "@/lib/api";
import type { RunCursor, RunMode, RunStatus, RunSummary } from "@/lib/api/types";

import {
  cleanSearch,
  formatSpan,
  hasActiveRun,
  hasFilters,
  IDLE_POLL_MS,
  LIVE_POLL_MS,
  matchesFilters,
  MODE_LABELS,
  parseRunSearch,
  RUN_MODES,
  RUN_PAGE_SIZE,
  RUN_STATUSES,
  runDurationMs,
  shortRunId,
  STATUS_LABELS,
  type RunFilters,
} from "./lib";
import { goToList, runLinkSearch } from "./nav";

function RunTable({
  rows,
  workflowId,
  rowSearch,
  workflowSearch,
}: {
  rows: RunSummary[];
  workflowId?: string;
  rowSearch: Record<string, string>;
  workflowSearch: Record<string, string>;
}) {
  const columns: Column<RunSummary>[] = (() => {
    const base: Column<RunSummary>[] = [
      {
        id: "run",
        header: "Run",
        cell: (row) => (
          <Link
            to="/runs/$runId"
            params={{ runId: row.id }}
            search={rowSearch}
            aria-label={`Open run ${row.id}`}
            title={row.id}
            className="font-mono text-xs font-medium text-foreground underline-offset-4 hover:underline"
          >
            {shortRunId(row.id)}
          </Link>
        ),
      },
      {
        id: "status",
        header: "Status",
        cell: (row) => <StatusLabel status={row.status} badge />,
      },
      {
        id: "start",
        header: "Start",
        cell: (row) => {
          const started = row.started_at ?? row.created_at;
          return (
            <time
              dateTime={started}
              title={formatDateTime(started)}
              className="text-xs text-muted-foreground tabular-nums"
            >
              {formatRelativeTime(started)}
            </time>
          );
        },
      },
      {
        id: "duration",
        header: "Duration",
        cell: (row) => {
          const ms = runDurationMs(row);
          return (
            <span
              className="text-xs text-muted-foreground tabular-nums"
              title={ms === null ? "Run has not ended yet" : formatDateTime(row.ended_at ?? row.created_at)}
            >
              {ms === null ? "—" : formatSpan(ms)}
            </span>
          );
        },
      },
    ];
    if (!workflowId) {
      base.push({
        id: "workflow",
        header: "Workflow",
        cell: (row) => (
          <Link
            to="/workflows/$workflowId/runs"
            params={{ workflowId: row.workflow_id }}
            search={workflowSearch}
            className="font-medium text-foreground underline-offset-4 hover:underline"
          >
            {row.workflow_name}
          </Link>
        ),
      });
    }
    base.push(
      {
        id: "trigger",
        header: "Trigger",
        cell: (row) => (
          <span className="font-mono text-xs text-muted-foreground" title="Trigger step">
            {row.trigger_node}
          </span>
        ),
      },
      {
        id: "mode",
        header: "Mode",
        cell: (row) => (
          <span className="text-xs text-muted-foreground">{MODE_LABELS[row.mode]}</span>
        ),
      },
    );
    return base;
  })();

  return (
    <DataTable
      label="Runs"
      columns={columns}
      rows={rows}
      rowKey={(row) => row.id}
      empty={null}
    />
  );
}

export function RunListPage({ workflowId }: { workflowId?: string }) {
  const navigate = useNavigate();
  const searchStr = useLocation({ select: (location) => location.searchStr });
  const search = parseRunSearch(searchStr);
  const { status, mode } = search;
  const [refreshing, setRefreshing] = useState(false);

  const workflowQuery = useQuery({
    queryKey: ["workflow", workflowId],
    queryFn: ({ signal }) => api.workflow(workflowId!, signal),
    enabled: Boolean(workflowId),
  });

  const runsQuery = useInfiniteQuery({
    queryKey: ["runs", { workflowId: workflowId ?? null, status: status ?? null, mode: mode ?? null }],
    queryFn: ({ pageParam, signal }) =>
      api.runs(
        {
          ...(workflowId ? { workflow_id: workflowId } : {}),
          ...(status ? { status } : {}),
          ...(mode ? { mode } : {}),
          ...(pageParam
            ? { after_created_at: pageParam.created_at, after_id: pageParam.id }
            : {}),
          limit: RUN_PAGE_SIZE,
        },
        signal,
      ),
    initialPageParam: null as RunCursor | null,
    getNextPageParam: (last) => last.next,
    // Keep polling while mounted (React Query pauses in background tabs), so
    // new runs appear and finishing runs update even when filters hide active ones.
    refetchInterval: (query) => {
      if (query.state.error) return false;
      const runs = query.state.data?.pages.flatMap((page) => page.runs) ?? [];
      return hasActiveRun(runs) ? LIVE_POLL_MS : IDLE_POLL_MS;
    },
  });

  const filters: RunFilters = { ...(status ? { status } : {}), ...(mode ? { mode } : {}) };
  const rows = (runsQuery.data?.pages ?? [])
    .flatMap((page) => page.runs)
    .filter((run) => matchesFilters(run, filters, workflowId));
  const rowSearch = runLinkSearch(filters, workflowId);
  const workflowSearch = cleanSearch(filters);

  async function refresh() {
    setRefreshing(true);
    try {
      await runsQuery.refetch();
    } finally {
      setRefreshing(false);
    }
  }

  function setFilter(patch: Partial<RunFilters>) {
    goToList(navigate, { ...filters, ...patch }, workflowId);
  }

  function clearFilters() {
    goToList(navigate, {}, workflowId);
  }

  const workflowName = workflowId ? workflowQuery.data?.draft.name : undefined;
  const pageDescription = workflowId
    ? workflowName
      ? `Run history for ${workflowName}.`
      : "Run history for this workflow."
    : "Run history for every workflow.";

  if (workflowId && workflowQuery.isLoading) {
    return (
      <div className="mx-auto w-full max-w-6xl px-4 py-8">
        <Loading label="Loading workflow" />
      </div>
    );
  }

  if (workflowId && workflowQuery.error) {
    return (
      <div className="mx-auto w-full max-w-6xl px-4 py-8">
        <PageHeader title="Runs" description={pageDescription} />
        <div className="rounded-lg border bg-panel">
          <QueryError error={workflowQuery.error} onRetry={() => void workflowQuery.refetch()} />
        </div>
        <div className="mt-4">
          <Button asChild variant="outline">
            <Link to="/runs">All runs</Link>
          </Button>
        </div>
      </div>
    );
  }

  const filtered = hasFilters(filters);
  const hasNext = Boolean(runsQuery.hasNextPage);
  const countLabel =
    rows.length === 1 ? "run" : "runs";
  const empty = (
    <div className="rounded-lg border bg-panel">
      {filtered ? (
        <EmptyState
          icon={SearchXIcon}
          title="No matching runs"
          description="No runs match these filters."
          action={
            <Button variant="outline" onClick={clearFilters}>
              Clear filters
            </Button>
          }
        />
      ) : workflowId ? (
        <EmptyState
          icon={HistoryIcon}
          title="No runs yet"
          description="Run this workflow to see its history here."
          action={
            <Button asChild variant="outline">
              <Link to="/workflows/$workflowId" params={{ workflowId: workflowId! }}>
                Open workflow
              </Link>
            </Button>
          }
        />
      ) : (
        <EmptyState
          icon={HistoryIcon}
          title="No runs yet"
          description="Start a workflow from the editor or with a trigger to see its runs here."
          action={
            <Button asChild variant="outline">
              <Link to="/">Browse workflows</Link>
            </Button>
          }
        />
      )}
    </div>
  );

  return (
    <div className="mx-auto w-full max-w-6xl px-4 py-6 sm:py-8">
      {workflowId && workflowName && (
        <nav
          aria-label="Breadcrumb"
          className="mb-3 flex flex-wrap items-center gap-1 text-xs text-muted-foreground"
        >
          <Link to="/" className="hover:text-foreground hover:underline">
            Workflows
          </Link>
          <ChevronRightIcon aria-hidden className="size-3" />
          <Link
            to="/workflows/$workflowId"
            params={{ workflowId: workflowId! }}
            className="hover:text-foreground hover:underline"
          >
            {workflowName}
          </Link>
          <ChevronRightIcon aria-hidden className="size-3" />
          <span aria-current="page" className="text-foreground">
            Runs
          </span>
        </nav>
      )}
      <PageHeader
        title="Runs"
        description={pageDescription}
        actions={
          <>
            <Button variant="outline" loading={refreshing} onClick={() => void refresh()}>
              {!refreshing && <RefreshCwIcon aria-hidden />}
              Refresh runs
            </Button>
            {workflowId && (
              <Button asChild variant="outline">
                <Link to="/workflows/$workflowId" params={{ workflowId: workflowId! }}>
                  <ExternalLinkIcon aria-hidden />
                  Open workflow
                </Link>
              </Button>
            )}
          </>
        }
      />

      <div className="mb-4 flex flex-wrap items-end gap-3">
        <div className="flex min-w-[150px] flex-1 flex-col gap-1.5 sm:max-w-44">
          <Label htmlFor="run-filter-status">Status</Label>
          <Select
            value={filters.status ?? "all"}
            onValueChange={(value) =>
              setFilter({ status: value === "all" ? undefined : (value as RunStatus) })
            }
          >
            <SelectTrigger id="run-filter-status" className="w-full">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">All statuses</SelectItem>
              {RUN_STATUSES.map((value) => (
                <SelectItem key={value} value={value}>
                  {STATUS_LABELS[value]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        <div className="flex min-w-[150px] flex-1 flex-col gap-1.5 sm:max-w-44">
          <Label htmlFor="run-filter-mode">Mode</Label>
          <Select
            value={filters.mode ?? "all"}
            onValueChange={(value) =>
              setFilter({ mode: value === "all" ? undefined : (value as RunMode) })
            }
          >
            <SelectTrigger id="run-filter-mode" className="w-full">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">All modes</SelectItem>
              {RUN_MODES.map((value) => (
                <SelectItem key={value} value={value}>
                  {MODE_LABELS[value]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
        {filtered && (
          <Button variant="ghost" onClick={clearFilters}>
            <XIcon aria-hidden />
            Clear filters
          </Button>
        )}
      </div>

      {runsQuery.error ? (
        <div className="rounded-lg border bg-panel">
          <QueryError error={runsQuery.error} onRetry={() => void runsQuery.refetch()} />
        </div>
      ) : (
        <>
          {runsQuery.isLoading ? (
            <Loading label="Loading runs" />
          ) : rows.length === 0 ? (
            empty
          ) : (
            <>
              <RunTable
                rows={rows}
                workflowId={workflowId}
                rowSearch={rowSearch}
                workflowSearch={workflowSearch}
              />
              <div className="mt-4 flex flex-col items-start gap-3 sm:flex-row sm:items-center sm:justify-between">
                <p
                  aria-live="polite"
                  className="text-xs text-muted-foreground tabular-nums"
                >
                  {hasNext
                    ? `Showing ${rows.length} ${countLabel}`
                    : `Showing all ${rows.length} ${countLabel}`}
                </p>
                {hasNext && (
                  <Button
                    variant="outline"
                    loading={runsQuery.isFetchingNextPage}
                    onClick={() => void runsQuery.fetchNextPage()}
                  >
                    Load more runs
                  </Button>
                )}
              </div>
            </>
          )}
        </>
      )}
    </div>
  );
}
