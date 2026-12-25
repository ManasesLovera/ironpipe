import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CircleAlertIcon, TriangleAlertIcon } from "lucide-react";
import { useState, type FormEvent } from "react";
import { toast } from "sonner";

import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { Textarea } from "@/components/ui/textarea";
import { api, ApiError } from "@/lib/api";
import type { Issue, VersionSummary, WorkflowDetail } from "@/lib/api/types";

export interface PublishDialogProps {
  workflowId: string;
  workflowName: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** Optional preloaded workflow detail to skip refetching. */
  workflow?: WorkflowDetail;
  onPublished?: (version: VersionSummary) => void;
}

function IssueList({
  issues,
  tone,
  workflow,
}: {
  issues: Issue[];
  tone: "error" | "warning";
  workflow?: WorkflowDetail;
}) {
  if (issues.length === 0) return null;
  const isError = tone === "error";
  const Icon = isError ? CircleAlertIcon : TriangleAlertIcon;
  const stepName = (nodeId: string | null) =>
    nodeId ? workflow?.draft.nodes.find((n) => n.id === nodeId)?.name ?? nodeId : null;

  return (
    <div
      role={isError ? "alert" : "status"}
      className={
        isError
          ? "rounded-md border border-destructive/40 bg-destructive/5 p-3 text-sm"
          : "rounded-md border border-waiting/40 bg-waiting/5 p-3 text-sm"
      }
    >
      <div className={`mb-2 flex items-center gap-2 font-medium ${isError ? "text-failed" : "text-waiting"}`}>
        <Icon aria-hidden className="size-4 shrink-0" />
        <span>
          {isError
            ? `${issues.length} ${issues.length === 1 ? "problem blocks" : "problems block"} publishing`
            : `${issues.length} ${issues.length === 1 ? "warning" : "warnings"}`}
        </span>
      </div>
      <ul className="flex flex-col gap-1.5 pl-6 text-xs text-foreground">
        {issues.map((issue, index) => {
          const step = stepName(issue.node_id);
          return (
            <li key={`${issue.path}-${index}`} className="list-disc break-words">
              {step ? <span className="font-medium">{step}: </span> : null}
              <span>{issue.message}</span>
              {issue.path ? (
                <span className="ml-1 font-mono text-muted-foreground">({issue.path})</span>
              ) : null}
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/**
 * Dialog for publishing the current workflow draft as a named version.
 * Displays validation errors and warnings and blocks publishing when errors exist.
 */
export function PublishDialog({
  workflowId,
  workflowName,
  open,
  onOpenChange,
  workflow: workflowProp,
  onPublished,
}: PublishDialogProps) {
  const queryClient = useQueryClient();
  const [name, setName] = useState("");
  const [nameTouched, setNameTouched] = useState(false);
  const [description, setDescription] = useState("");
  const [nameError, setNameError] = useState<string>();
  const [serverError, setServerError] = useState<string>();
  const [serverIssues, setServerIssues] = useState<Issue[]>([]);

  const workflowQuery = useQuery({
    queryKey: ["workflow", workflowId],
    queryFn: ({ signal }) => api.workflow(workflowId, signal),
    enabled: open && !workflowProp,
  });

  const versionsQuery = useQuery({
    queryKey: ["versions", workflowId],
    queryFn: ({ signal }) => api.versions(workflowId, signal),
    enabled: open,
  });

  const workflow = workflowProp ?? workflowQuery.data;
  const nextNumber = (versionsQuery.data?.[0]?.number ?? 0) + 1;

  const errors = workflow?.problems.errors ?? [];
  const warnings = workflow?.problems.warnings ?? [];
  const allErrors = serverIssues.length > 0 ? serverIssues : errors;
  const blocked = allErrors.length > 0;

  const publish = useMutation({
    mutationFn: () => api.publishWorkflow(workflowId, name.trim(), description.trim()),
    onSuccess: (version) => {
      void queryClient.invalidateQueries({ queryKey: ["workflows"] });
      void queryClient.invalidateQueries({ queryKey: ["workflow", workflowId] });
      void queryClient.invalidateQueries({ queryKey: ["versions", workflowId] });
      toast.success(`Published ${version.name || `v${version.number}`}`);
      setName("");
      setNameTouched(false);
      setDescription("");
      setNameError(undefined);
      setServerError(undefined);
      setServerIssues([]);
      onOpenChange(false);
      onPublished?.(version);
    },
    onError: (cause) => {
      if (cause instanceof ApiError) {
        setServerError(cause.message);
        setServerIssues(cause.issues);
      } else {
        setServerError(cause instanceof Error ? cause.message : "Could not publish workflow. Try again.");
      }
    },
  });

  function validateName(value: string): string | undefined {
    if (!value.trim()) return "Enter a version name.";
    return undefined;
  }

  function handleOpenChange(next: boolean) {
    if (publish.isPending) return;
    if (!next) {
      setNameTouched(false);
      setNameError(undefined);
      setServerError(undefined);
      setServerIssues([]);
    }
    onOpenChange(next);
  }

  function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (blocked || publish.isPending) return;
    setNameTouched(true);
    const error = validateName(name);
    setNameError(error);
    if (error) return;
    setServerError(undefined);
    setServerIssues([]);
    publish.mutate();
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-[480px]">
        <DialogHeader>
          <DialogTitle>Publish {workflowName}</DialogTitle>
          <DialogDescription>
            Save the current draft as version {nextNumber}. Published workflows respond to their triggers.
          </DialogDescription>
        </DialogHeader>

        {!workflow && workflowQuery.isLoading ? (
          <Loading label="Checking workflow" />
        ) : !workflow && workflowQuery.error ? (
          <QueryError error={workflowQuery.error} onRetry={() => void workflowQuery.refetch()} />
        ) : (
          <form onSubmit={handleSubmit} className="flex flex-col gap-4" noValidate>
            <IssueList issues={allErrors} tone="error" workflow={workflow} />
            <IssueList issues={warnings} tone="warning" workflow={workflow} />

            {serverError && serverIssues.length === 0 && (
              <p role="alert" className="text-sm text-destructive">
                {serverError}
              </p>
            )}

            <Field
              label="Version name"
              hint={`For example, "Version ${nextNumber}" or "Add urgent escalation".`}
              error={nameError}
            >
              {(control) => (
                <Input
                  {...control}
                  autoFocus
                  value={name}
                  placeholder={`Version ${nextNumber}`}
                  onChange={(event) => {
                    setName(event.target.value);
                    setNameTouched(true);
                    if (nameError) setNameError(undefined);
                  }}
                  onBlur={() => {
                    if (nameTouched) setNameError(validateName(name));
                  }}
                />
              )}
            </Field>

            <Field label="Description" hint="Optional summary of what changed in this version.">
              {(control) => (
                <Textarea
                  {...control}
                  value={description}
                  placeholder="Describe what changed and why."
                  rows={3}
                  onChange={(event) => setDescription(event.target.value)}
                />
              )}
            </Field>

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                disabled={publish.isPending}
                onClick={() => handleOpenChange(false)}
              >
                Cancel
              </Button>
              <Button type="submit" disabled={blocked} loading={publish.isPending}>
                Publish workflow
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
