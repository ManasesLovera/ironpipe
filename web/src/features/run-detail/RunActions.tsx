import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import {
  BugIcon,
  RotateCcwIcon,
  SquareIcon,
  Trash2Icon,
} from "lucide-react";
import { useRef, useState } from "react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { api, ApiError } from "@/lib/api";
import type { RunDetail, StepData } from "@/lib/api/types";

import {
  applyRunMockData,
  isActiveStatus,
  mockDataCandidates,
  type RunSearch,
} from "./lib";
import { goBackFromRun, goToRun } from "./nav";

export function RunActions({ run, search }: { run: RunDetail; search: RunSearch }) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const [cancelOpen, setCancelOpen] = useState(false);
  const [retryOpen, setRetryOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [debugOpen, setDebugOpen] = useState(false);
  const retryOpener = useRef<HTMLElement | null>(null);
  const active = isActiveStatus(run.status);

  const retry = useMutation({
    mutationFn: (version: "original" | "current") => api.retryRun(run.id, version),
    onSuccess: ({ run_id }) => {
      void queryClient.invalidateQueries({ queryKey: ["runs"] });
      setRetryOpen(false);
      toast.success("Retry started");
      goToRun(navigate, run_id, search);
    },
  });

  function openRetry() {
    retry.reset();
    retryOpener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    setRetryOpen(true);
  }

  async function loadMockData() {
    const current = await api.workflow(run.workflow_id);
    const candidates = mockDataCandidates(current.draft, run);
    const fetched = await Promise.all(
      candidates.map(async (nodeId) => {
        try {
          return [nodeId, await api.stepData(run.id, nodeId)] as const;
        } catch (cause) {
          if (cause instanceof ApiError && cause.status === 404) return null;
          throw cause;
        }
      }),
    );
    const dataByNode = new Map<string, StepData>();
    for (const entry of fetched) {
      if (entry) dataByNode.set(entry[0], entry[1]);
    }
    const result = applyRunMockData(current.draft, run, dataByNode);
    if (result.loaded.length === 0) {
      throw new Error("This run has no saved step data to load into the draft.");
    }
    const saved = await api.saveWorkflow(run.workflow_id, current.revision, result.draft);
    queryClient.setQueryData(["workflow", run.workflow_id], saved);
    void queryClient.invalidateQueries({ queryKey: ["workflows"] });
    void queryClient.invalidateQueries({ queryKey: ["versions", run.workflow_id] });
    const count = result.loaded.length;
    toast.success(`Loaded mock data into ${count} ${count === 1 ? "step" : "steps"}`, {
      description:
        result.skipped.length > 0
          ? `${result.skipped.length} ${result.skipped.length === 1 ? "step" : "steps"} had no output on the first branch and kept their existing mock data.`
          : undefined,
    });
    void navigate({ to: "/workflows/$workflowId", params: { workflowId: run.workflow_id } });
  }

  return (
    <>
      <div className="flex flex-wrap items-center gap-2">
        {active ? (
          <Button variant="destructive" onClick={() => setCancelOpen(true)}>
            <SquareIcon aria-hidden />
            Cancel run
          </Button>
        ) : (
          <>
            <Button onClick={openRetry}>
              <RotateCcwIcon aria-hidden />
              Retry run
            </Button>
            <Button variant="outline" onClick={() => setDebugOpen(true)}>
              <BugIcon aria-hidden />
              Debug in editor
            </Button>
            <Button variant="destructive" onClick={() => setDeleteOpen(true)}>
              <Trash2Icon aria-hidden />
              Delete run
            </Button>
          </>
        )}
      </div>

      <ConfirmDialog
        open={cancelOpen}
        onOpenChange={setCancelOpen}
        title={`Cancel run ${run.id}?`}
        description="Running steps stop and the run ends as cancelled. This cannot be undone."
        confirmLabel="Cancel run"
        onConfirm={async () => {
          await api.cancelRun(run.id);
          void queryClient.invalidateQueries({ queryKey: ["run", run.id] });
          void queryClient.invalidateQueries({ queryKey: ["runs"] });
          void queryClient.invalidateQueries({ queryKey: ["run-children"] });
          toast.success("Run cancelled");
        }}
      />

      <ConfirmDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        title={`Delete run ${run.id}?`}
        description="This permanently deletes the run, its timeline, and saved step data. This cannot be undone."
        confirmLabel="Delete run"
        onConfirm={async () => {
          await api.deleteRun(run.id);
          void queryClient.invalidateQueries({ queryKey: ["runs"] });
          void queryClient.removeQueries({ queryKey: ["run", run.id] });
          void queryClient.removeQueries({ queryKey: ["run-children"] });
          toast.success("Run deleted");
          goBackFromRun(navigate, search, run.workflow_id);
        }}
      />

      <ConfirmDialog
        open={debugOpen}
        onOpenChange={setDebugOpen}
        title={`Load mock data from run ${run.id}?`}
        description={`This replaces existing mock data in the draft of ${run.workflow_name} with this run's saved step output and saves the draft.`}
        confirmLabel="Load mock data"
        onConfirm={loadMockData}
      />

      <Dialog
        open={retryOpen}
        onOpenChange={(open) => {
          if (!open && retry.isPending) return;
          if (!open) retry.reset();
          setRetryOpen(open);
        }}
      >
        <DialogContent
          showCloseButton={false}
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            (event.currentTarget as HTMLElement | null)?.querySelector<HTMLButtonElement>("button")?.focus();
          }}
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            retryOpener.current?.focus();
          }}
        >
          <DialogHeader>
            <DialogTitle>Retry run {run.id}?</DialogTitle>
            <DialogDescription>
              Start a new run with this run&apos;s original trigger data. Choose which workflow
              version to use.
            </DialogDescription>
          </DialogHeader>

          {retry.error && (
            <p role="alert" className="text-sm text-destructive">
              {retry.error.message}
            </p>
          )}

          <div className="flex flex-col gap-2">
            <Button
              variant="outline"
              className="h-auto justify-start py-2 text-left whitespace-normal"
              disabled={retry.isPending}
              loading={retry.isPending && retry.variables === "original"}
              onClick={() => retry.mutate("original")}
            >
              <span className="flex flex-col items-start gap-0.5">
                <span className="font-medium">Original version</span>
                <span className="text-xs font-normal text-muted-foreground">
                  The workflow as it ran for this run.
                </span>
              </span>
            </Button>
            <Button
              variant="outline"
              className="h-auto justify-start py-2 text-left whitespace-normal"
              disabled={retry.isPending}
              loading={retry.isPending && retry.variables === "current"}
              onClick={() => retry.mutate("current")}
            >
              <span className="flex flex-col items-start gap-0.5">
                <span className="font-medium">Current version</span>
                <span className="text-xs font-normal text-muted-foreground">
                  {run.version_id
                    ? "The workflow's current published version."
                    : "The workflow's current draft."}
                </span>
              </span>
            </Button>
          </div>

          <DialogFooter>
            <DialogClose asChild>
              <Button variant="outline" disabled={retry.isPending}>
                Cancel
              </Button>
            </DialogClose>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}
