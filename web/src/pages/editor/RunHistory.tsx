import { useQuery } from "@tanstack/react-query";
import { ChevronDownIcon, ChevronRightIcon, HistoryIcon } from "lucide-react";
import { useState } from "react";

import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { StatusLabel } from "@/components/ui/status-label";
import { formatDateTime, formatRelativeTime } from "@/features/versions";
import { api } from "@/lib/api";
import type { RunSummary } from "@/lib/api/types";
import { formatDuration } from "@/lib/format";
import { cn } from "@/lib/utils";

export function useEditorRuns(workflowId: string) {
  return useQuery({
    queryKey: ["editor-runs", workflowId],
    queryFn: ({ signal }) => api.runs({ workflow_id: workflowId, limit: 20 }, signal),
    staleTime: 0,
  });
}

function durationOf(run: RunSummary): string | null {
  if (!run.started_at || !run.ended_at) return null;
  const ms = Date.parse(run.ended_at) - Date.parse(run.started_at);
  return Number.isFinite(ms) && ms >= 0 ? formatDuration(ms) : null;
}

export interface RunHistoryListProps {
  workflowId: string;
  nameOf: (nodeId: string) => string;
  selectedRunId?: string | null;
  onSelect: (run: RunSummary) => void;
}

export function RunHistoryList({ workflowId, nameOf, selectedRunId, onSelect }: RunHistoryListProps) {
  const runs = useEditorRuns(workflowId);
  if (runs.error) {
    return (
      <div role="alert" className="flex flex-col items-start gap-2 p-3 text-sm">
        <span>{runs.error.message}</span>
        <Button variant="outline" size="sm" onClick={() => void runs.refetch()}>
          Try again
        </Button>
      </div>
    );
  }
  if (runs.isLoading) {
    return <p className="p-3 text-sm text-muted-foreground">Loading runs…</p>;
  }
  const list = runs.data?.runs ?? [];
  if (list.length === 0) {
    return <p className="p-3 text-sm text-muted-foreground">No runs yet. Test run the workflow to see it here.</p>;
  }
  return (
    <ul aria-label="Run history" className="flex min-h-0 flex-col divide-y overflow-y-auto">
      {list.map((run) => {
        const duration = durationOf(run);
        const selected = run.id === selectedRunId;
        return (
          <li key={run.id}>
            <button
              type="button"
              aria-current={selected ? "true" : undefined}
              onClick={() => onSelect(run)}
              className={cn(
                "flex w-full items-center gap-3 px-3 py-1.5 text-left text-sm hover:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring",
                selected && "bg-muted",
              )}
            >
              <StatusLabel status={run.status} className="w-24 shrink-0" />
              <span className="min-w-0 flex-1 truncate">{nameOf(run.trigger_node)}</span>
              <span className="hidden shrink-0 text-xs text-muted-foreground sm:inline">
                {run.mode === "manual" ? "Test" : run.mode}
              </span>
              <span
                className="shrink-0 text-xs text-muted-foreground tabular-nums"
                title={run.started_at ? formatDateTime(run.started_at) : run.created_at}
              >
                {formatRelativeTime(run.started_at ?? run.created_at)}
              </span>
              <span className="w-14 shrink-0 text-right text-xs text-muted-foreground tabular-nums">
                {duration ?? "—"}
              </span>
            </button>
          </li>
        );
      })}
    </ul>
  );
}

export interface RunHistoryPanelProps extends RunHistoryListProps {
  defaultOpen?: boolean;
}

/** The collapsible run history under the canvas, 140px tall when open. */
export function RunHistoryPanel({ defaultOpen = true, ...props }: RunHistoryPanelProps) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <section aria-label="Run history panel" className="shrink-0 border-t bg-panel">
      <div className="flex h-[34px] items-center justify-between px-2">
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="inline-flex h-7 items-center gap-1.5 rounded-md px-1.5 text-sm font-medium hover:bg-muted"
        >
          {open ? <ChevronDownIcon aria-hidden className="size-4" /> : <ChevronRightIcon aria-hidden className="size-4" />}
          <HistoryIcon aria-hidden className="size-4" />
          Run history
        </button>
      </div>
      {open ? (
        <div className="h-[106px] overflow-y-auto">
          <RunHistoryList {...props} />
        </div>
      ) : null}
    </section>
  );
}

export function RunHistorySheet({
  open,
  onOpenChange,
  ...props
}: RunHistoryListProps & { open: boolean; onOpenChange: (open: boolean) => void }) {
  return (
    <Sheet open={open} onOpenChange={onOpenChange}>
      <SheetContent side="right" className="gap-0 data-[side=right]:w-full data-[side=right]:sm:max-w-md">
        <SheetHeader className="border-b px-4 py-4">
          <SheetTitle>Run history</SheetTitle>
          <SheetDescription>Recent runs of this workflow, newest first.</SheetDescription>
        </SheetHeader>
        <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
          <RunHistoryList {...props} />
        </div>
      </SheetContent>
    </Sheet>
  );
}
