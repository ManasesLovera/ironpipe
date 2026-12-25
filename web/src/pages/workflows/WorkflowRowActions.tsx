import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import {
  ArchiveIcon,
  CopyIcon,
  DownloadIcon,
  ExternalLinkIcon,
  HistoryIcon,
  MoreHorizontalIcon,
  RocketIcon,
  SquareIcon,
} from "lucide-react";
import { useState } from "react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { api } from "@/lib/api";
import type { WorkflowSummary } from "@/lib/api/types";

export interface WorkflowRowActionsProps {
  workflow: WorkflowSummary;
  onPublish: (workflow: WorkflowSummary) => void;
  onOpenVersions: (workflow: WorkflowSummary) => void;
  onActionStart?: () => void;
  onActionError?: (message: string) => void;
}

function downloadJson(filename: string, data: unknown) {
  const blob = new Blob([JSON.stringify(data, null, 2)], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = filename;
  document.body.appendChild(link);
  link.click();
  link.remove();
  URL.revokeObjectURL(url);
}

function safeFilename(name: string): string {
  const slug = name
    .toLowerCase()
    .trim()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return `${slug || "workflow"}.json`;
}

export function WorkflowRowActions({
  workflow,
  onPublish,
  onOpenVersions,
  onActionStart,
  onActionError,
}: WorkflowRowActionsProps) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const [archiveOpen, setArchiveOpen] = useState(false);
  const [unpublishOpen, setUnpublishOpen] = useState(false);

  const isPublished = Boolean(workflow.published_version_id);

  const duplicate = useMutation({
    mutationFn: () => {
      onActionStart?.();
      return api.duplicateWorkflow(workflow.id);
    },
    onSuccess: (copy) => {
      void queryClient.invalidateQueries({ queryKey: ["workflows"] });
      toast.success(`Duplicated as ${copy.draft.name}`);
    },
    onError: (cause) => {
      const message = cause instanceof Error ? cause.message : "Could not duplicate workflow. Try again.";
      if (onActionError) {
        onActionError(message);
      } else {
        toast.error(message);
      }
    },
  });

  const exportFile = useMutation({
    mutationFn: () => {
      onActionStart?.();
      return api.exportWorkflow(workflow.id);
    },
    onSuccess: (exported) => {
      downloadJson(safeFilename(workflow.name), exported);
      toast.success(`Exported ${workflow.name}`);
    },
    onError: (cause) => {
      const message = cause instanceof Error ? cause.message : "Could not export workflow. Try again.";
      if (onActionError) {
        onActionError(message);
      } else {
        toast.error(message);
      }
    },
  });

  const unpublish = useMutation({
    mutationFn: () => api.unpublishWorkflow(workflow.id),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ["workflows"] });
      void queryClient.invalidateQueries({ queryKey: ["workflow", workflow.id] });
      toast.success(`Unpublished ${workflow.name}`);
    },
  });

  const archive = useMutation({
    mutationFn: () => api.archiveWorkflow(workflow.id),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ["workflows"] });
      toast.success(`Archived ${workflow.name}`);
    },
  });

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            aria-label={`Actions for ${workflow.name}`}
          >
            <MoreHorizontalIcon aria-hidden />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end" className="w-48">
          <DropdownMenuItem
            onSelect={() =>
              void navigate({ to: "/workflows/$workflowId", params: { workflowId: workflow.id } })
            }
          >
            <ExternalLinkIcon aria-hidden />
            Open
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={duplicate.isPending}
            onSelect={() => duplicate.mutate()}
          >
            <CopyIcon aria-hidden />
            Duplicate
          </DropdownMenuItem>
          <DropdownMenuItem
            disabled={exportFile.isPending}
            onSelect={() => exportFile.mutate()}
          >
            <DownloadIcon aria-hidden />
            Export JSON
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          {isPublished ? (
            <DropdownMenuItem onSelect={() => setUnpublishOpen(true)}>
              <SquareIcon aria-hidden />
              Unpublish
            </DropdownMenuItem>
          ) : (
            <DropdownMenuItem onSelect={() => onPublish(workflow)}>
              <RocketIcon aria-hidden />
              Publish
            </DropdownMenuItem>
          )}
          <DropdownMenuItem onSelect={() => onOpenVersions(workflow)}>
            <HistoryIcon aria-hidden />
            Version history
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem variant="destructive" onSelect={() => setArchiveOpen(true)}>
            <ArchiveIcon aria-hidden />
            Archive
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>

      <ConfirmDialog
        open={unpublishOpen}
        onOpenChange={setUnpublishOpen}
        title={`Unpublish ${workflow.name}?`}
        description="Its triggers stop responding immediately. Your draft and version history stay safe."
        confirmLabel="Unpublish workflow"
        destructive={false}
        onConfirm={() => unpublish.mutateAsync()}
      />

      <ConfirmDialog
        open={archiveOpen}
        onOpenChange={setArchiveOpen}
        title={`Archive ${workflow.name}?`}
        description="Its triggers stop and it leaves the workflow list."
        confirmLabel="Archive workflow"
        destructive
        onConfirm={() => archive.mutateAsync()}
      />
    </>
  );
}
