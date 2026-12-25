import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CircleCheckIcon,
  HistoryIcon,
  MinusIcon,
  PencilIcon,
  PlusIcon,
  RotateCcwIcon,
  TriangleAlertIcon,
} from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import { QueryError } from "@/components/app/QueryError";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { EmptyState } from "@/components/ui/empty-state";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import { Loading } from "@/components/ui/spinner";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { api } from "@/lib/api";
import type { WorkflowDetail } from "@/lib/api/types";

import {
  formatDateTime,
  formatDiffHeadline,
  formatRelativeTime,
  hasUnpublishedChanges,
  summarizeWorkflowDiff,
  type VersionWithOptionalDefinition,
  type WorkflowDiff,
} from "./diff";

export interface VersionHistorySheetProps {
  workflowId: string;
  workflowName: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Optional preloaded workflow detail to compute draft diffs and unpublished state. */
  workflow?: WorkflowDetail;
  /** Optional explicit override for whether the current draft has unpublished changes. */
  unpublishedChanges?: boolean;
  onRestored?: (workflow: WorkflowDetail) => void;
}

type CompareMode = "previous" | "draft";

function DiffDetails({ diff }: { diff: WorkflowDiff }) {
  if (diff.isEmpty) {
    return <p className="text-xs text-muted-foreground">No step changes.</p>;
  }

  return (
    <div className="flex flex-col gap-2 text-xs">
      {diff.added.length > 0 && (
        <ul className="flex flex-col gap-1" aria-label="Added steps">
          {diff.added.map((step) => (
            <li key={step.id} className="flex items-center gap-1.5 text-success">
              <PlusIcon aria-hidden className="size-3.5 shrink-0" />
              <span className="font-medium">Added {step.name}</span>
            </li>
          ))}
        </ul>
      )}
      {diff.removed.length > 0 && (
        <ul className="flex flex-col gap-1" aria-label="Removed steps">
          {diff.removed.map((step) => (
            <li key={step.id} className="flex items-center gap-1.5 text-failed">
              <MinusIcon aria-hidden className="size-3.5 shrink-0" />
              <span className="font-medium">Removed {step.name}</span>
            </li>
          ))}
        </ul>
      )}
      {diff.changed.length > 0 && (
        <ul className="flex flex-col gap-1" aria-label="Changed steps">
          {diff.changed.map((step) => (
            <li key={step.id} className="flex items-start gap-1.5 text-foreground">
              <PencilIcon aria-hidden className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />
              <span>
                <span className="font-medium">Changed {step.name}:</span>{" "}
                <span className="text-muted-foreground">{step.changes.join(", ")}</span>
              </span>
            </li>
          ))}
        </ul>
      )}
      {(diff.connectionsAdded > 0 || diff.connectionsRemoved > 0) && (
        <p className="text-muted-foreground tabular-nums">
          Connections:{" "}
          {[
            diff.connectionsAdded > 0 ? `+${diff.connectionsAdded} added` : null,
            diff.connectionsRemoved > 0 ? `${diff.connectionsRemoved} removed` : null,
          ]
            .filter(Boolean)
            .join(", ")}
        </p>
      )}
      {diff.settingsChanged && (
        <p className="text-muted-foreground">Workflow settings updated.</p>
      )}
    </div>
  );
}

/**
 * Side sheet listing published versions of a workflow with readable step-level
 * diffs and restore-into-draft with a warning when unpublished changes exist.
 */
export function VersionHistorySheet({
  workflowId,
  workflowName,
  open,
  onOpenChange,
  workflow: workflowProp,
  unpublishedChanges: unpublishedProp,
  onRestored,
}: VersionHistorySheetProps) {
  const queryClient = useQueryClient();
  const [compareMode, setCompareMode] = useState<CompareMode>("previous");
  const [confirmVersion, setConfirmVersion] = useState<VersionWithOptionalDefinition | null>(null);

  const workflowQuery = useQuery({
    queryKey: ["workflow", workflowId],
    queryFn: ({ signal }) => api.workflow(workflowId, signal),
    enabled: open && !workflowProp,
  });

  const versionsQuery = useQuery({
    queryKey: ["versions", workflowId],
    queryFn: ({ signal }) => api.versions(workflowId, signal) as Promise<VersionWithOptionalDefinition[]>,
    enabled: open,
  });

  const workflow = workflowProp ?? workflowQuery.data;
  const versions = versionsQuery.data ?? [];
  const draftHasUnpublishedChanges =
    unpublishedProp ?? (workflow ? hasUnpublishedChanges(workflow, versions) : false);

  const restore = useMutation({
    mutationFn: (versionId: string) => api.restoreVersion(workflowId, versionId),
    onSuccess: (updated) => {
      void queryClient.invalidateQueries({ queryKey: ["workflows"] });
      void queryClient.invalidateQueries({ queryKey: ["workflow", workflowId] });
      void queryClient.invalidateQueries({ queryKey: ["versions", workflowId] });
      toast.success("Version restored to draft");
      setConfirmVersion(null);
      onRestored?.(updated);
    },
    onError: (cause) => {
      toast.error(cause instanceof Error ? cause.message : "Could not restore version. Try again.");
    },
  });

  function handleRestoreClick(version: VersionWithOptionalDefinition) {
    if (draftHasUnpublishedChanges) {
      setConfirmVersion(version);
      return;
    }
    restore.mutate(version.id);
  }

  return (
    <>
      <Sheet open={open} onOpenChange={onOpenChange}>
        <SheetContent side="right" className="w-full gap-0 sm:max-w-lg">
          <SheetHeader className="border-b px-6 py-4">
            <SheetTitle>Version history</SheetTitle>
            <SheetDescription>
              {workflowName} · {versions.length} {versions.length === 1 ? "version" : "versions"}
            </SheetDescription>
          </SheetHeader>

          <div className="flex min-h-0 flex-1 flex-col">
            {draftHasUnpublishedChanges && (
              <div className="flex items-start gap-2 border-b bg-waiting/5 px-6 py-3 text-xs text-waiting">
                <TriangleAlertIcon aria-hidden className="mt-0.5 size-4 shrink-0" />
                <span>
                  This draft has unpublished changes. Restoring a version replaces the current draft.
                </span>
              </div>
            )}

            {versions.length > 0 && (
              <div className="flex flex-col gap-2 border-b px-6 py-3 sm:flex-row sm:items-center sm:justify-between">
                <span className="text-xs font-medium text-muted-foreground">Compare each version with</span>
                <Tabs
                  value={compareMode}
                  onValueChange={(value) => setCompareMode(value as CompareMode)}
                >
                  <TabsList aria-label="Compare versions">
                    <TabsTrigger value="previous">Previous</TabsTrigger>
                    <TabsTrigger value="draft">Current draft</TabsTrigger>
                  </TabsList>
                </Tabs>
              </div>
            )}

            <div className="min-h-0 flex-1 overflow-y-auto px-6 py-4">
              {versionsQuery.isLoading || (!workflow && workflowQuery.isLoading) ? (
                <Loading label="Loading version history" />
              ) : versionsQuery.error ? (
                <QueryError error={versionsQuery.error} onRetry={() => void versionsQuery.refetch()} />
              ) : versions.length === 0 ? (
                <EmptyState
                  icon={HistoryIcon}
                  title="No versions yet"
                  description="Publish this workflow to create your first saved version."
                />
              ) : (
                <ol className="flex flex-col gap-3" aria-label="Published versions">
                  {versions.map((version, index) => {
                    const isPublished = workflow?.published_version_id === version.id;
                    const previous = versions[index + 1];
                    const canComparePrevious = Boolean(version.definition);
                    const canCompareDraft = Boolean(version.definition && workflow?.draft);

                    const diff =
                      compareMode === "draft" && canCompareDraft && workflow
                        ? summarizeWorkflowDiff(version.definition, workflow.draft)
                        : compareMode === "previous" && canComparePrevious && version.definition
                          ? summarizeWorkflowDiff(previous?.definition ?? null, version.definition)
                          : null;

                    return (
                      <li
                        key={version.id}
                        className="flex flex-col gap-3 rounded-lg border bg-card p-4"
                      >
                        <div className="flex flex-wrap items-start justify-between gap-2">
                          <div className="min-w-0">
                            <div className="flex flex-wrap items-center gap-2">
                              <span className="font-mono text-xs text-muted-foreground tabular-nums">
                                v{version.number}
                              </span>
                              <span className="font-medium break-words">
                                {version.name || `Version ${version.number}`}
                              </span>
                              {isPublished && (
                                <Badge variant="outline" className="border-success/40 text-success">
                                  <CircleCheckIcon aria-hidden />
                                  Published
                                </Badge>
                              )}
                            </div>
                            <p
                              className="mt-0.5 text-xs text-muted-foreground tabular-nums"
                              title={formatDateTime(version.created_at)}
                            >
                              {formatRelativeTime(version.created_at)}
                            </p>
                          </div>

                          <Button
                            variant="outline"
                            size="sm"
                            loading={restore.isPending && restore.variables === version.id}
                            disabled={restore.isPending}
                            onClick={() => handleRestoreClick(version)}
                          >
                            <RotateCcwIcon aria-hidden />
                            Restore to draft
                          </Button>
                        </div>

                        {version.description && (
                          <p className="text-sm text-muted-foreground">{version.description}</p>
                        )}

                        <div className="rounded-md border bg-background p-3">
                          {diff ? (
                            <>
                              <p className="mb-1.5 text-xs font-medium text-muted-foreground">
                                {compareMode === "draft"
                                  ? `Current draft vs v${version.number}: ${formatDiffHeadline(diff)}`
                                  : previous
                                    ? `Changes from v${previous.number}: ${formatDiffHeadline(diff)}`
                                    : `Initial release: ${diff.added.length} ${diff.added.length === 1 ? "step" : "steps"}`}
                              </p>
                              <DiffDetails diff={diff} />
                            </>
                          ) : (
                            <p className="text-xs text-muted-foreground">
                              Step comparison is unavailable for this version summary.
                            </p>
                          )}
                        </div>
                      </li>
                    );
                  })}
                </ol>
              )}
            </div>
          </div>
        </SheetContent>
      </Sheet>

      <ConfirmDialog
        open={Boolean(confirmVersion)}
        onOpenChange={(next) => {
          if (!next) setConfirmVersion(null);
        }}
        title={
          confirmVersion
            ? `Restore ${confirmVersion.name || `v${confirmVersion.number}`}?`
            : "Restore version?"
        }
        description="This draft has unpublished changes. Restoring this version replaces your current draft. You can publish again when ready."
        confirmLabel="Restore version"
        destructive
        onConfirm={async () => {
          if (!confirmVersion) return;
          await restore.mutateAsync(confirmVersion.id);
        }}
      />
    </>
  );
}
