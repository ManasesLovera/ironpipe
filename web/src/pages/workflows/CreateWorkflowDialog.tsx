import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import {
  CircleAlertIcon,
  CircleCheckIcon,
  FileJsonIcon,
  KeyRoundIcon,
  SparklesIcon,
  UploadIcon,
} from "lucide-react";
import { useRef, useState, type ChangeEvent, type FormEvent } from "react";
import { toast } from "sonner";

import { Badge } from "@/components/ui/badge";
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
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { api, ApiError } from "@/lib/api";
import type { ImportResult, Issue, Json, Workflow } from "@/lib/api/types";
import { browserTimezone } from "@/lib/format";

import { BUNDLED_EXAMPLES, createBlankWorkflow, type WorkflowExample } from "./examples";

export interface CreateWorkflowDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  defaultTab?: "blank" | "import" | "examples";
}

const CREDENTIAL_LABELS: Record<string, string> = {
  basic: "Basic sign-in",
  bearer: "Bearer token",
  header: "Header",
  ai: "AI provider",
  telegram: "Telegram bot",
};

function credentialLabel(type: string): string {
  return CREDENTIAL_LABELS[type] ?? type;
}

/**
 * Dialog to create a new workflow from scratch, import an exported JSON file,
 * or start from a bundled example. Shows validation errors without creating
 * anything on invalid files, and lists required credentials after a valid import.
 */
export function CreateWorkflowDialog({
  open,
  onOpenChange,
  defaultTab = "blank",
}: CreateWorkflowDialogProps) {
  const navigate = useNavigate();
  const queryClient = useQueryClient();
  const fileInputRef = useRef<HTMLInputElement>(null);

  const [tab, setTab] = useState<"blank" | "import" | "examples">(defaultTab);
  const [wasOpen, setWasOpen] = useState(open);
  if (open !== wasOpen) {
    setWasOpen(open);
    if (open) {
      setTab(defaultTab);
    }
  }
  const [name, setName] = useState("");
  const [nameError, setNameError] = useState<string>();
  const [timezone, setTimezone] = useState(() => browserTimezone());

  const [selectedFile, setSelectedFile] = useState<File | null>(null);
  const [parsedFile, setParsedFile] = useState<Json | null>(null);
  const [importError, setImportError] = useState<string>();
  const [importIssues, setImportIssues] = useState<Issue[]>([]);
  const [importSuccess, setImportSuccess] = useState<ImportResult | null>(null);

  const [exampleError, setExampleError] = useState<string>();
  const [activeExampleId, setActiveExampleId] = useState<string | null>(null);

  const createMutation = useMutation({
    mutationFn: (draft: Workflow) => api.createWorkflow(draft),
    onSuccess: (workflow) => {
      void queryClient.invalidateQueries({ queryKey: ["workflows"] });
      toast.success(`Created ${workflow.draft.name}`);
      resetState();
      onOpenChange(false);
      void navigate({ to: "/workflows/$workflowId", params: { workflowId: workflow.id } });
    },
    onError: (cause) => {
      const message = cause instanceof Error ? cause.message : "Could not create workflow. Try again.";
      if (tab === "examples") {
        setExampleError(message);
      } else {
        setNameError(message);
      }
      setActiveExampleId(null);
    },
  });

  const importMutation = useMutation({
    mutationFn: (payload: Json) => api.importWorkflow(payload),
    onSuccess: (result) => {
      void queryClient.invalidateQueries({ queryKey: ["workflows"] });
      setImportError(undefined);
      setImportIssues([]);
      if (result.required_credential_types.length > 0) {
        // Keep the dialog open so the user sees which credentials must be connected.
        setImportSuccess(result);
        toast.success(`Imported ${result.workflow.draft.name}`);
        return;
      }
      toast.success(`Imported ${result.workflow.draft.name}`);
      const id = result.workflow.id;
      resetState();
      onOpenChange(false);
      void navigate({ to: "/workflows/$workflowId", params: { workflowId: id } });
    },
    onError: (cause) => {
      if (cause instanceof ApiError) {
        setImportError(cause.message);
        setImportIssues(cause.issues);
      } else {
        setImportError(
          cause instanceof Error ? cause.message : "The file could not be imported. Try again.",
        );
        setImportIssues([]);
      }
    },
  });

  const busy = createMutation.isPending || importMutation.isPending;

  function resetState() {
    setName("");
    setNameError(undefined);
    setSelectedFile(null);
    setParsedFile(null);
    setImportError(undefined);
    setImportIssues([]);
    setImportSuccess(null);
    setExampleError(undefined);
    setActiveExampleId(null);
    if (fileInputRef.current) fileInputRef.current.value = "";
  }

  function handleOpenChange(next: boolean) {
    if (busy) return;
    if (!next) {
      resetState();
    } else {
      setTab(defaultTab);
    }
    onOpenChange(next);
  }

  function validateName(value: string): string | undefined {
    if (!value.trim()) return "Enter a workflow name.";
    return undefined;
  }

  function handleCreateBlank(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    const error = validateName(name);
    setNameError(error);
    if (error) return;
    createMutation.mutate(createBlankWorkflow(name, timezone));
  }

  async function handleFileChange(event: ChangeEvent<HTMLInputElement>) {
    const file = event.currentTarget.files?.[0] ?? null;
    setSelectedFile(file);
    setParsedFile(null);
    setImportError(undefined);
    setImportIssues([]);
    setImportSuccess(null);

    if (!file) return;

    try {
      const text = await file.text();
      const json = JSON.parse(text) as Json;
      if (json === null || typeof json !== "object" || Array.isArray(json)) {
        setImportError("This file is not a workflow object. Choose an exported ironpipe JSON file.");
        return;
      }
      setParsedFile(json);
    } catch {
      setImportError("This file is not valid JSON. Choose an exported ironpipe workflow file.");
    }
  }

  function handleImportSubmit(event: FormEvent) {
    event.preventDefault();
    if (busy || !parsedFile) return;
    setImportError(undefined);
    setImportIssues([]);
    importMutation.mutate(parsedFile);
  }

  function handleUseExample(example: WorkflowExample) {
    if (busy) return;
    setExampleError(undefined);
    setActiveExampleId(example.id);
    createMutation.mutate(example.workflow(timezone));
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>New workflow</DialogTitle>
          <DialogDescription>
            Start blank, import an exported JSON file, or choose a bundled example.
          </DialogDescription>
        </DialogHeader>

        {importSuccess ? (
          <div className="flex flex-col gap-4">
            <div className="rounded-md border border-success/40 bg-success/5 p-3 text-sm">
              <div className="flex items-center gap-2 font-medium text-success">
                <CircleCheckIcon aria-hidden className="size-4 shrink-0" />
                <span>Imported {importSuccess.workflow.draft.name}</span>
              </div>
              <p className="mt-1 text-xs text-muted-foreground">
                The workflow draft is saved. Connect the credentials below before you publish or run it.
              </p>
            </div>

            <div className="rounded-md border border-waiting/40 bg-waiting/5 p-3 text-sm" role="status">
              <div className="mb-2 flex items-center gap-2 font-medium text-waiting">
                <KeyRoundIcon aria-hidden className="size-4 shrink-0" />
                <span>Credentials to connect</span>
              </div>
              <ul className="flex flex-wrap gap-2">
                {importSuccess.required_credential_types.map((type) => (
                  <li key={type}>
                    <Badge variant="outline">{credentialLabel(type)}</Badge>
                  </li>
                ))}
              </ul>
            </div>

            <DialogFooter>
              <Button
                type="button"
                variant="outline"
                onClick={() => {
                  resetState();
                  onOpenChange(false);
                  void navigate({ to: "/credentials" });
                }}
              >
                Connect credentials
              </Button>
              <Button
                type="button"
                onClick={() => {
                  const id = importSuccess.workflow.id;
                  resetState();
                  onOpenChange(false);
                  void navigate({ to: "/workflows/$workflowId", params: { workflowId: id } });
                }}
              >
                Open workflow
              </Button>
            </DialogFooter>
          </div>
        ) : (
          <Tabs value={tab} onValueChange={(next) => setTab(next as "blank" | "import" | "examples")}>
            <TabsList aria-label="Create workflow method" className="w-full">
              <TabsTrigger value="blank" className="flex-1">
                Blank
              </TabsTrigger>
              <TabsTrigger value="import" className="flex-1">
                Import file
              </TabsTrigger>
              <TabsTrigger value="examples" className="flex-1">
                Examples
              </TabsTrigger>
            </TabsList>

            <TabsContent value="blank" className="mt-4">
              <form onSubmit={handleCreateBlank} className="flex flex-col gap-4" noValidate>
                <Field label="Workflow name" error={nameError}>
                  {(control) => (
                    <Input
                      {...control}
                      autoFocus
                      value={name}
                      placeholder="Order webhook"
                      onChange={(event) => {
                        setName(event.currentTarget.value);
                        if (nameError) setNameError(undefined);
                      }}
                      onBlur={() => setNameError(validateName(name))}
                    />
                  )}
                </Field>

                <Field label="Timezone" hint="Used for schedule triggers and $now expressions.">
                  {(control) => (
                    <Input
                      {...control}
                      value={timezone}
                      onChange={(event) => setTimezone(event.currentTarget.value)}
                    />
                  )}
                </Field>

                <DialogFooter>
                  <Button
                    type="button"
                    variant="outline"
                    disabled={busy}
                    onClick={() => handleOpenChange(false)}
                  >
                    Cancel
                  </Button>
                  <Button type="submit" loading={createMutation.isPending}>
                    Create workflow
                  </Button>
                </DialogFooter>
              </form>
            </TabsContent>

            <TabsContent value="import" className="mt-4">
              <form onSubmit={handleImportSubmit} className="flex flex-col gap-4" noValidate>
                <Field
                  label="Workflow JSON file"
                  hint="Exported workflows never include credential secrets."
                >
                  {(control) => (
                    <div className="flex flex-col gap-2">
                      <input
                        {...control}
                        ref={fileInputRef}
                        type="file"
                        accept=".json,application/json"
                        onChange={(event) => void handleFileChange(event)}
                        className="sr-only"
                      />
                      <button
                        type="button"
                        onClick={() => fileInputRef.current?.click()}
                        className="flex flex-col items-center justify-center gap-2 rounded-lg border border-dashed border-input bg-card px-4 py-6 text-center transition-colors hover:bg-muted"
                      >
                        <span className="flex size-9 items-center justify-center rounded-sm bg-muted">
                          {selectedFile ? (
                            <FileJsonIcon aria-hidden className="size-4" />
                          ) : (
                            <UploadIcon aria-hidden className="size-4" />
                          )}
                        </span>
                        <span className="text-sm font-medium">
                          {selectedFile ? selectedFile.name : "Choose a JSON file"}
                        </span>
                        <span className="text-xs text-muted-foreground">
                          {selectedFile
                            ? "Click to choose a different file."
                            : "Select an ironpipe workflow export (.json)."}
                        </span>
                      </button>
                    </div>
                  )}
                </Field>

                {importError && (
                  <div
                    role="alert"
                    className="rounded-md border border-destructive/40 bg-destructive/5 p-3 text-sm"
                  >
                    <div className="flex items-center gap-2 font-medium text-failed">
                      <CircleAlertIcon aria-hidden className="size-4 shrink-0" />
                      <span>{importError}</span>
                    </div>
                    {importIssues.length > 0 && (
                      <ul className="mt-2 flex flex-col gap-1 pl-6 text-xs text-foreground">
                        {importIssues.map((issue, index) => (
                          <li key={`${issue.path}-${index}`} className="list-disc break-words">
                            <span>{issue.message}</span>
                            {issue.path && (
                              <span className="ml-1 font-mono text-muted-foreground">
                                ({issue.path})
                              </span>
                            )}
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                )}

                <DialogFooter>
                  <Button
                    type="button"
                    variant="outline"
                    disabled={busy}
                    onClick={() => handleOpenChange(false)}
                  >
                    Cancel
                  </Button>
                  <Button
                    type="submit"
                    disabled={!parsedFile}
                    loading={importMutation.isPending}
                  >
                    Import workflow
                  </Button>
                </DialogFooter>
              </form>
            </TabsContent>

            <TabsContent value="examples" className="mt-4">
              <div className="flex flex-col gap-3">
                {exampleError && (
                  <p role="alert" className="text-sm text-destructive">
                    {exampleError}
                  </p>
                )}

                <ul className="flex flex-col gap-2" aria-label="Bundled examples">
                  {BUNDLED_EXAMPLES.map((example) => (
                    <li
                      key={example.id}
                      className="flex flex-col gap-3 rounded-lg border bg-card p-3 sm:flex-row sm:items-center sm:justify-between"
                    >
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="font-medium">{example.name}</span>
                          <Badge variant="outline">{example.trigger}</Badge>
                          <span className="text-xs text-muted-foreground tabular-nums">
                            {example.stepCount} steps
                          </span>
                        </div>
                        <p className="mt-1 text-xs text-muted-foreground">{example.description}</p>
                        {example.requiredCredentials.length > 0 && (
                          <p className="mt-1.5 flex items-center gap-1 text-xs text-waiting">
                            <KeyRoundIcon aria-hidden className="size-3.5 shrink-0" />
                            <span>
                              Requires{" "}
                              {example.requiredCredentials.map(credentialLabel).join(", ")} credential
                            </span>
                          </p>
                        )}
                      </div>
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        className="shrink-0"
                        loading={createMutation.isPending && activeExampleId === example.id}
                        disabled={busy}
                        onClick={() => handleUseExample(example)}
                      >
                        <SparklesIcon aria-hidden />
                        Use example
                      </Button>
                    </li>
                  ))}
                </ul>

                <DialogFooter>
                  <Button
                    type="button"
                    variant="outline"
                    disabled={busy}
                    onClick={() => handleOpenChange(false)}
                  >
                    Cancel
                  </Button>
                </DialogFooter>
              </div>
            </TabsContent>
          </Tabs>
        )}
      </DialogContent>
    </Dialog>
  );
}
