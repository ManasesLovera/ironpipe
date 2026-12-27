import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  CircleAlertIcon,
  CircleCheckIcon,
  FilePenLineIcon,
  PlusIcon,
  SearchIcon,
  UploadIcon,
  WorkflowIcon,
  XIcon,
} from "lucide-react";
import { useMemo, useState } from "react";

import { QueryError } from "@/components/app/QueryError";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { DataTable, type Column } from "@/components/ui/data-table";
import { EmptyState } from "@/components/ui/empty-state";
import { Input } from "@/components/ui/input";
import { PageHeader } from "@/components/ui/page-header";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { StatusLabel } from "@/components/ui/status-label";
import {
  formatDateTime,
  formatRelativeTime,
  PublishDialog,
  VersionHistorySheet,
} from "@/features/versions";
import { api } from "@/lib/api";
import type { WorkflowSummary } from "@/lib/api/types";
import { useCommands } from "@/lib/commands";

import { CreateWorkflowDialog } from "./CreateWorkflowDialog";
import { WorkflowRowActions } from "./WorkflowRowActions";

type SortKey = "updated" | "created" | "name";

const SORT_LABELS: Record<SortKey, string> = {
  updated: "Recently updated",
  created: "Newest created",
  name: "Name (A–Z)",
};

function sortWorkflows(workflows: WorkflowSummary[], sort: SortKey): WorkflowSummary[] {
  const copy = [...workflows];
  switch (sort) {
    case "name":
      return copy.sort((a, b) => a.name.localeCompare(b.name));
    case "created":
      return copy.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
    case "updated":
    default:
      return copy.sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at));
  }
}

export function WorkflowsPage() {
  const [search, setSearch] = useState("");
  const [sort, setSort] = useState<SortKey>("updated");
  const [createOpen, setCreateOpen] = useState(false);
  const [createTab, setCreateTab] = useState<"blank" | "import" | "examples">("blank");
  const [publishTarget, setPublishTarget] = useState<WorkflowSummary | null>(null);
  const [historyTarget, setHistoryTarget] = useState<WorkflowSummary | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const trimmedSearch = search.trim();
  const query = useQuery({
    queryKey: ["workflows", { search: trimmedSearch, sort }],
    queryFn: ({ signal }) => api.workflows({ search: trimmedSearch || undefined, sort }, signal),
    // Runs change the list without a mutation here, so refresh it on every visit.
    staleTime: 0,
  });

  const commands = useMemo(
    () => [
      {
        id: "workflows:new",
        label: "New workflow",
        icon: PlusIcon,
        group: "Workflows",
        run: () => {
          setCreateTab("blank");
          setCreateOpen(true);
        },
      },
      {
        id: "workflows:import",
        label: "Import workflow JSON",
        icon: UploadIcon,
        group: "Workflows",
        run: () => {
          setCreateTab("import");
          setCreateOpen(true);
        },
      },
    ],
    [],
  );
  useCommands(commands);

  const rows = useMemo(() => {
    const list = query.data?.workflows ?? [];
    // Apply client-side filter + sort as well so mock/simple servers stay accurate.
    const filtered = trimmedSearch
      ? list.filter((w) => w.name.toLowerCase().includes(trimmedSearch.toLowerCase()))
      : list;
    return sortWorkflows(filtered, sort);
  }, [query.data?.workflows, trimmedSearch, sort]);

  const total = query.data?.total ?? rows.length;

  const columns = useMemo<Column<WorkflowSummary>[]>(
    () => [
      {
        id: "name",
        header: "Workflow",
        cell: (row) => (
          <div className="min-w-0">
            <Link
              to="/workflows/$workflowId"
              params={{ workflowId: row.id }}
              className="font-medium text-foreground hover:underline"
            >
              {row.name}
            </Link>
          </div>
        ),
      },
      {
        id: "status",
        header: "Status",
        cell: (row) =>
          row.published_version_id ? (
            <Badge variant="outline" className="border-success/40 text-success">
              <CircleCheckIcon aria-hidden />
              Published
            </Badge>
          ) : (
            <Badge variant="outline" className="text-muted-foreground">
              <FilePenLineIcon aria-hidden />
              Draft
            </Badge>
          ),
      },
      {
        id: "last_run",
        header: "Last run",
        cell: (row) =>
          row.last_run ? (
            <div className="flex flex-wrap items-center gap-2">
              <StatusLabel status={row.last_run.status} />
              {row.last_run.started_at && (
                <span
                  className="text-xs text-muted-foreground tabular-nums"
                  title={formatDateTime(row.last_run.started_at)}
                >
                  {formatRelativeTime(row.last_run.started_at)}
                </span>
              )}
            </div>
          ) : (
            <span className="text-xs text-muted-foreground">No runs yet</span>
          ),
      },
      {
        id: "updated",
        header: "Updated",
        cell: (row) => (
          <span
            className="text-xs text-muted-foreground tabular-nums"
            title={formatDateTime(row.updated_at)}
          >
            {formatRelativeTime(row.updated_at)}
          </span>
        ),
      },
      {
        id: "actions",
        header: "Actions",
        cell: (row) => (
          <div className="flex justify-start">
            <WorkflowRowActions
              workflow={row}
              onPublish={(target) => setPublishTarget(target)}
              onOpenVersions={(target) => setHistoryTarget(target)}
              onActionStart={() => setActionError(null)}
              onActionError={(message) => setActionError(message)}
            />
          </div>
        ),
      },
    ],
    [],
  );

  function openCreate(tab: "blank" | "import" | "examples" = "blank") {
    setCreateTab(tab);
    setCreateOpen(true);
  }

  return (
    <div className="mx-auto max-w-6xl px-4 py-8">
      <PageHeader
        title="Workflows"
        description="Find, create, and manage your workflows."
        actions={
          <Button onClick={() => openCreate("blank")}>
            <PlusIcon aria-hidden />
            New workflow
          </Button>
        }
      />

      <div className="mb-4 flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between">
        <div className="relative flex-1 sm:max-w-sm">
          <label htmlFor="workflow-search" className="sr-only">
            Search workflows
          </label>
          <SearchIcon
            aria-hidden
            className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground"
          />
          <Input
            id="workflow-search"
            type="search"
            value={search}
            placeholder="Search workflows"
            onChange={(event) => setSearch(event.currentTarget.value)}
            className="pl-8 pr-8"
          />
          {search && (
            <Button
              variant="ghost"
              size="icon-xs"
              aria-label="Clear search"
              className="absolute top-1/2 right-1.5 -translate-y-1/2"
              onClick={() => setSearch("")}
            >
              <XIcon aria-hidden />
            </Button>
          )}
        </div>

        <div className="flex items-center gap-2">
          <label htmlFor="workflow-sort" className="text-sm text-muted-foreground whitespace-nowrap">
            Sort by
          </label>
          <Select value={sort} onValueChange={(value) => setSort(value as SortKey)}>
            <SelectTrigger id="workflow-sort" className="w-44">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              {(Object.keys(SORT_LABELS) as SortKey[]).map((key) => (
                <SelectItem key={key} value={key}>
                  {SORT_LABELS[key]}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </div>

      {actionError && (
        <div
          role="alert"
          className="mb-4 flex items-center justify-between gap-3 rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2 text-sm text-failed"
        >
          <div className="flex items-center gap-2">
            <CircleAlertIcon aria-hidden className="size-4 shrink-0" />
            <span>{actionError}</span>
          </div>
          <Button
            variant="ghost"
            size="icon-xs"
            aria-label="Dismiss error"
            onClick={() => setActionError(null)}
          >
            <XIcon aria-hidden />
          </Button>
        </div>
      )}

      {query.error ? (
        <div className="rounded-lg border bg-panel">
          <QueryError error={query.error} onRetry={() => void query.refetch()} />
        </div>
      ) : (
        <>
          <DataTable
            label="Workflows"
            columns={columns}
            rows={rows}
            rowKey={(row) => row.id}
            loading={query.isLoading}
            empty={
              <div className="rounded-lg border bg-panel">
                {trimmedSearch ? (
                  <EmptyState
                    icon={SearchIcon}
                    title="No matching workflows"
                    description={`No workflows match "${trimmedSearch}".`}
                    action={
                      <Button variant="outline" onClick={() => setSearch("")}>
                        Clear search
                      </Button>
                    }
                  />
                ) : (
                  <EmptyState
                    icon={WorkflowIcon}
                    title="No workflows yet"
                    description="Create a workflow from scratch, import a JSON file, or start from an example."
                    action={
                      <Button variant="outline" onClick={() => openCreate("blank")}>
                        New workflow
                      </Button>
                    }
                  />
                )}
              </div>
            }
          />
          {!query.isLoading && rows.length > 0 && (
            <p className="mt-3 text-xs text-muted-foreground tabular-nums">
              Showing {rows.length} of {total} {total === 1 ? "workflow" : "workflows"}
            </p>
          )}
        </>
      )}

      <CreateWorkflowDialog open={createOpen} onOpenChange={setCreateOpen} defaultTab={createTab} />

      {publishTarget && (
        <PublishDialog
          workflowId={publishTarget.id}
          workflowName={publishTarget.name}
          open={Boolean(publishTarget)}
          onOpenChange={(next) => {
            if (!next) setPublishTarget(null);
          }}
        />
      )}

      {historyTarget && (
        <VersionHistorySheet
          workflowId={historyTarget.id}
          workflowName={historyTarget.name}
          open={Boolean(historyTarget)}
          onOpenChange={(next) => {
            if (!next) setHistoryTarget(null);
          }}
        />
      )}
    </div>
  );
}
