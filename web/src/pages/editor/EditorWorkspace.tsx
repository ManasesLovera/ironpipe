import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useBlocker } from "@tanstack/react-router";
import {
  ArrowLeftIcon,
  CircleAlertIcon,
  HistoryIcon,
  MessageSquareIcon,
  PlayIcon,
  RocketIcon,
  SettingsIcon,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { ResizableHandle, ResizablePanel, ResizablePanelGroup } from "@/components/ui/resizable";
import { StatusLabel } from "@/components/ui/status-label";
import { Switch } from "@/components/ui/switch";
import { WorkflowCanvas, type CanvasHandle } from "@/features/canvas";
import {
  createEditorStore,
  findDescriptor,
  type EditorStore,
} from "@/features/editor-state";
import { Inspector } from "@/features/inspector";
import { RunLiveBanner, useLiveRun, type ListenSaveCheck, type StartOutcome } from "@/features/run-live";
import { PublishDialog, VersionHistorySheet, formatDateTime } from "@/features/versions";
import {
  api,
  type NodeDescriptor,
  type RunDetail,
  type WorkflowDetail,
  type WorkflowNode,
  type WorkflowSettings,
} from "@/lib/api";
import type { RunSummary } from "@/lib/api/types";
import { connectionLost } from "@/lib/status";
import { browserTimezone } from "@/lib/format";

import { createAutosave, type SaveState } from "./autosave";
import { ConflictDialog } from "./ConflictDialog";
import { ProblemsPopover } from "./ProblemsPopover";
import { PublicLinksMenu } from "./PublicLinks";
import { RunHistoryPanel, RunHistorySheet } from "./RunHistory";
import { SaveStatus } from "./SaveStatus";
import { TestChatPanel } from "./TestChatPanel";
import { TestRunDialog, type TriggerOption } from "./TestRunDialog";
import { WorkflowSettingsDialog } from "./WorkflowSettingsDialog";

const NARROW = "(max-width: 899px)";

function subscribeNarrow(notify: () => void) {
  const media = window.matchMedia(NARROW);
  media.addEventListener("change", notify);
  return () => media.removeEventListener("change", notify);
}

function useNarrow() {
  return useSyncExternalStore(subscribeNarrow, () => window.matchMedia(NARROW).matches);
}

interface TestDialogConfig {
  targetNodeId?: string;
  targetNodeName?: string;
  initialTarget?: "all" | "step";
  initialTriggerId?: string | null;
}

interface Meta {
  published_version_id: string | null;
  updated_at: string;
}

export function EditorWorkspace({
  detail,
  catalog,
}: {
  detail: WorkflowDetail;
  catalog: readonly NodeDescriptor[];
}) {
  const queryClient = useQueryClient();
  const narrow = useNarrow();
  const workflowId = detail.id;
  const nameId = useId();
  const activeId = useId();
  const canvasRef = useRef<CanvasHandle>(null);

  const [editor] = useState<EditorStore>(() => createEditorStore(structuredClone(detail.draft), catalog));
  const editorState = editor.use();
  const [meta, setMeta] = useState<Meta>(() => ({
    published_version_id: detail.published_version_id,
    updated_at: detail.updated_at,
  }));

  const autosave = useState(() =>
    createAutosave({
      workflowId,
      editor,
      revision: detail.revision,
      problems: detail.problems,
      onSaved: (saved) => {
        queryClient.setQueryData<WorkflowDetail>(["workflow", workflowId], saved);
        setMeta({ published_version_id: saved.published_version_id, updated_at: saved.updated_at });
        void queryClient.invalidateQueries({ queryKey: ["workflows"] });
      },
    }),
  )[0];
  useEffect(() => {
    autosave.attach();
    return () => autosave.detach();
  }, [autosave]);
  const saveState: SaveState = autosave.use();

  const live = useLiveRun(workflowId, {
    onFinished: () => {
      void queryClient.invalidateQueries({ queryKey: ["editor-runs", workflowId] });
    },
  });
  const liveState = live.state;

  const unsaved =
    editorState.dirty ||
    saveState.kind === "saving" ||
    saveState.kind === "error" ||
    saveState.kind === "conflict";
  const unsavedRef = useRef(unsaved);
  useEffect(() => {
    unsavedRef.current = unsaved;
  }, [unsaved]);

  useEffect(() => {
    if (!unsaved) return;
    const warn = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", warn);
    return () => window.removeEventListener("beforeunload", warn);
  }, [unsaved]);

  const blocker = useBlocker({
    shouldBlockFn: () => unsavedRef.current,
    disabled: !unsaved,
    enableBeforeUnload: false,
    withResolver: true,
  });
  const leaving = useRef(false);

  const lost = connectionLost.use();
  const wasLost = useRef(lost);
  useEffect(() => {
    if (wasLost.current && !lost && autosave.getState().kind === "error" && autosave.hasUnsaved()) {
      void autosave.retry();
    }
    wasLost.current = lost;
  }, [lost, autosave]);
  useEffect(() => {
    const online = () => {
      if (autosave.getState().kind === "error" && autosave.hasUnsaved()) void autosave.retry();
    };
    window.addEventListener("online", online);
    return () => window.removeEventListener("online", online);
  }, [autosave]);

  const [publishOpen, setPublishOpen] = useState(false);
  const [unpublishOpen, setUnpublishOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [testDialog, setTestDialog] = useState<TestDialogConfig | null>(null);
  const [chatOpen, setChatOpen] = useState(false);
  const [historySheetOpen, setHistorySheetOpen] = useState(false);
  const [viewRunId, setViewRunId] = useState<string | null>(null);
  const [nameDraft, setNameDraft] = useState<string | null>(null);

  const selectedId = editorState.selection.nodes.length === 1 ? editorState.selection.nodes[0]! : null;
  const selectedNode = selectedId ? editorState.workflow.nodes.find((n) => n.id === selectedId) ?? null : null;
  const selectedDescriptor = selectedNode ? findDescriptor(catalog, selectedNode) : undefined;

  const viewRun = useQuery({
    queryKey: ["editor-run", viewRunId],
    queryFn: ({ signal }) => api.run(viewRunId!, signal),
    enabled: Boolean(viewRunId),
  });
  const viewedRun = viewRunId ? viewRun.data : undefined;

  const settingsWorkflows = useQuery({
    queryKey: ["workflows", "editor-options"],
    queryFn: ({ signal }) => api.workflows({ limit: 200 }, signal),
    enabled: settingsOpen,
  });

  const selectedStep = selectedId ? liveState.steps.find((step) => step.node_id === selectedId) : undefined;
  const stepData = useQuery({
    queryKey: ["step-data", liveState.runId, selectedId],
    queryFn: ({ signal }) => api.stepData(liveState.runId!, selectedId!, signal),
    enabled: Boolean(
      liveState.runId &&
        selectedId &&
        selectedStep &&
        selectedStep.status !== "running" &&
        selectedStep.status !== "waiting",
    ),
    retry: false,
  });

  const nameOf = useCallback(
    (nodeId: string) =>
      editor.getState().workflow.nodes.find((node) => node.id === nodeId)?.name ?? nodeId,
    [editor],
  );

  const triggers = useMemo<TriggerOption[]>(
    () =>
      editorState.workflow.nodes.flatMap((node) => {
        const descriptor = findDescriptor(editorState.catalog, node);
        const isTrigger = descriptor?.group === "trigger" || node.type.startsWith("trigger.");
        if (!isTrigger) return [];
        const raw = node.params.path;
        return [
          {
            id: node.id,
            name: node.name,
            type: node.type,
            path: typeof raw === "string" ? raw.trim().replace(/^\/+|\/+$/g, "") : "",
          },
        ];
      }),
    [editorState.catalog, editorState.workflow.nodes],
  );

  const chatTrigger = useMemo(() => {
    const node = editorState.workflow.nodes.find((n) => n.type === "trigger.chat");
    if (!node) return null;
    const raw = node.params.path;
    return {
      id: node.id,
      name: node.name,
      path: typeof raw === "string" ? raw.trim().replace(/^\/+|\/+$/g, "") : "",
    };
  }, [editorState.workflow.nodes]);

  const publishDetail = useMemo<WorkflowDetail>(
    () => ({
      ...detail,
      draft: editorState.workflow,
      published_version_id: meta.published_version_id,
      updated_at: meta.updated_at,
      problems: editorState.problems,
    }),
    [detail, editorState.workflow, editorState.problems, meta.published_version_id, meta.updated_at],
  );

  const openPublish = useCallback(async () => {
    const outcome = await autosave.flush();
    if (!outcome.ok) return;
    setPublishOpen(true);
  }, [autosave, setPublishOpen]);

  const openTestDialog = useCallback(() => {
    setTestDialog({});
  }, [setTestDialog]);

  const openInspector = useCallback(
    (nodeId: string) => {
      editor.select([nodeId]);
    },
    [editor],
  );

  const openSingleStep = useCallback(
    (node: WorkflowNode) => {
      setTestDialog({ targetNodeId: node.id, targetNodeName: node.name, initialTarget: "step" });
    },
    [setTestDialog],
  );

  const startFromDialog = useCallback(
    async (request: Parameters<typeof live.start>[0]): Promise<StartOutcome> => {
      const outcome = await autosave.flush();
      if (!outcome.ok) {
        return {
          ok: false,
          message:
            outcome.reason === "conflict"
              ? "Resolve the save conflict before running."
              : `Couldn't save your changes. ${outcome.message}`,
        };
      }
      setViewRunId(null);
      return live.start(request);
    },
    [autosave, live, setViewRunId],
  );

  const ensureSaved = useCallback(async (): Promise<ListenSaveCheck> => {
    const outcome = await autosave.flush();
    if (outcome.ok) return { ok: true };
    return {
      ok: false,
      message:
        outcome.reason === "conflict"
          ? "Resolve the save conflict before listening."
          : `Couldn't save your changes. ${outcome.message}`,
    };
  }, [autosave]);

  const followTestRun = useCallback(
    (runId: string) => {
      setTestDialog(null);
      setViewRunId(null);
      live.follow(runId);
    },
    [live, setTestDialog, setViewRunId],
  );

  const sendChat = useCallback(
    async (text: string, triggerNode: string, session: string): Promise<StartOutcome> => {
      const outcome = await autosave.flush();
      if (!outcome.ok) {
        return {
          ok: false,
          message:
            outcome.reason === "conflict"
              ? "Resolve the save conflict before sending."
              : `Couldn't save your changes. ${outcome.message}`,
        };
      }
      setViewRunId(null);
      return live.start({
        trigger_node: triggerNode,
        input: [{ json: { message: text, session } }],
      });
    },
    [autosave, live, setViewRunId],
  );

  const handleNodeChange = useCallback(
    (next: WorkflowNode) => {
      const prev = editor.getState().workflow.nodes.find((node) => node.id === next.id);
      if (!prev) return;
      const keys = (Object.keys(next) as (keyof WorkflowNode)[]).filter(
        (key) => key !== "id" && key !== "type" && key !== "type_version" && next[key] !== prev[key],
      );
      if (keys.length === 0) return;
      const paramKeys =
        keys.includes("params") && next.params !== prev.params
          ? Object.keys(next.params).filter((key) => next.params[key] !== prev.params[key])
          : [];
      const merge = `${next.id}:${keys
        .map((key) => (key === "params" ? `params:${paramKeys.sort().join(",")}` : key))
        .join("+")}`;
      editor.updateNode(next.id, next, merge);
    },
    [editor],
  );

  const deleteSelected = useCallback(() => {
    if (!selectedNode) return;
    const name = selectedNode.name;
    editor.removeNodes([selectedNode.id]);
    const after = editor.getState().workflow;
    toast(`Deleted ${name}`, {
      action: {
        label: "Undo",
        onClick: () => {
          if (editor.getState().workflow === after) editor.undo();
        },
      },
    });
  }, [editor, selectedNode]);

  const duplicateSelected = useCallback(() => {
    if (!selectedNode) return;
    const ids = editor.duplicate([selectedNode.id]);
    if (ids.length) editor.select(ids);
  }, [editor, selectedNode]);

  const updateSettings = useCallback(
    (patch: Partial<WorkflowSettings>) => {
      const current = editor.getState().workflow.settings;
      editor.updateWorkflow({ settings: { ...current, ...patch } }, "workflow-settings");
    },
    [editor],
  );

  // Ctrl/Cmd+Enter opens the test run dialog unless a text field or dialog has focus.
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (!(event.ctrlKey || event.metaKey) || event.key !== "Enter" || event.defaultPrevented) return;
      const target = event.target;
      if (
        target instanceof HTMLElement &&
        (target.closest("input, textarea, select, [contenteditable=true], [role=dialog], [role=alertdialog]") ||
          target.isContentEditable)
      ) {
        return;
      }
      event.preventDefault();
      setTestDialog({});
    };
    document.addEventListener("keydown", handler);
    return () => document.removeEventListener("keydown", handler);
  }, []);

  const unpublish = async () => {
    await api.unpublishWorkflow(workflowId);
    setMeta((old) => ({ ...old, published_version_id: null }));
    queryClient.setQueryData<WorkflowDetail>(["workflow", workflowId], (old) =>
      old ? { ...old, published_version_id: null } : old,
    );
    void queryClient.invalidateQueries({ queryKey: ["workflows"] });
    void queryClient.invalidateQueries({ queryKey: ["workflow", workflowId] });
    toast.success(`Deactivated ${editorState.workflow.name}`);
  };

  const conflictState =
    saveState.kind === "conflict"
      ? { latest: saveState.latest, loading: saveState.loading, message: saveState.message }
      : null;

  const nameValue = nameDraft ?? editorState.workflow.name;
  const published = Boolean(meta.published_version_id);

  const canvas = (
    <div className="ip-canvas relative min-h-0 flex-1">
      {viewedRun ? (
        <>
          <RunViewCanvas run={viewedRun} catalog={catalog} />
          <RunViewBanner
            run={viewedRun}
            nameOf={(id) => viewedRun.definition.nodes.find((node) => node.id === id)?.name ?? id}
            onBack={() => setViewRunId(null)}
          />
        </>
      ) : (
        <>
          <WorkflowCanvas
            ref={canvasRef}
            editor={editor}
            readOnly={narrow}
            steps={liveState.steps}
            onOpenInspector={narrow ? undefined : openInspector}
            onTestRun={openTestDialog}
          />
          <RunLiveBanner state={liveState} nameOf={nameOf} onCancel={() => void live.cancel()} />
          {viewRunId && viewRun.isLoading ? (
            <div className="absolute inset-0 grid place-items-center bg-background/60 text-sm text-muted-foreground">
              Loading run…
            </div>
          ) : null}
          {viewRunId && viewRun.error ? (
            <div role="alert" className="absolute inset-x-4 bottom-4 flex items-center justify-between gap-2 rounded-lg border border-failed bg-card p-3 text-sm shadow-(--shadow-overlay)">
              <span className="flex items-center gap-2 text-failed">
                <CircleAlertIcon aria-hidden className="size-4 shrink-0" />
                {viewRun.error.message}
              </span>
              <Button variant="outline" size="sm" onClick={() => setViewRunId(null)}>
                Back to draft
              </Button>
            </div>
          ) : null}
        </>
      )}
    </div>
  );

  return (
    <div className="flex h-full min-h-0 flex-col bg-background">
      <h1 className="sr-only">{editorState.workflow.name} workflow editor</h1>
      <header className="flex h-[52px] shrink-0 items-center gap-2 border-b bg-panel px-2 sm:px-3">
        <Button asChild variant="ghost" size="icon">
          <Link to="/" aria-label="Back to workflows" title="Back to workflows">
            <ArrowLeftIcon aria-hidden />
          </Link>
        </Button>
        {narrow ? (
          <span className="min-w-0 flex-1 truncate text-base font-semibold">{editorState.workflow.name}</span>
        ) : (
          <div className="flex min-w-0 flex-1 items-center gap-2">
            <div className="min-w-0 max-w-xs flex-1">
              <label htmlFor={nameId} className="sr-only">
                Workflow name
              </label>
              <Input
                id={nameId}
                value={nameValue}
                aria-label="Workflow name"
                spellcheck={false}
                className="h-8 border-transparent bg-transparent px-1.5 font-semibold hover:border-input focus-visible:border-input"
                onChange={(event) => {
                  const value = event.currentTarget.value;
                  setNameDraft(value);
                  if (value.trim()) editor.updateWorkflow({ name: value }, "workflow-name");
                }}
                onBlur={() => {
                  if (nameDraft !== null) {
                    const trimmed = nameDraft.trim();
                    if (trimmed) editor.updateWorkflow({ name: trimmed }, "workflow-name");
                    setNameDraft(null);
                  }
                }}
              />
            </div>
            <SaveStatus state={saveState} />
          </div>
        )}

        <div className="flex shrink-0 items-center gap-1">
          {!narrow ? (
            <ProblemsPopover
              problems={editorState.problems}
              onSelect={(nodeId) => {
                if (!nodeId) return;
                setViewRunId(null);
                canvasRef.current?.focusStep(nodeId);
              }}
            />
          ) : null}
          <PublicLinksMenu nodes={editorState.workflow.nodes} />
          {chatTrigger ? (
            <Button
              variant="ghost"
              size="sm"
              aria-label="Test chat"
              title="Test chat"
              onClick={() => setChatOpen(true)}
            >
              <MessageSquareIcon aria-hidden />
              <span className="hidden lg:inline">Test chat</span>
            </Button>
          ) : null}
          {!narrow ? (
            <Button
              variant="ghost"
              size="icon"
              aria-label="Version history"
              title="Version history"
              onClick={() => setHistoryOpen(true)}
            >
              <HistoryIcon aria-hidden />
            </Button>
          ) : null}
          {!narrow ? (
            <span className="flex items-center gap-1.5 px-1">
              <Switch
                id={activeId}
                checked={published}
                aria-label="Active"
                title={published ? "Active: published" : "Draft only: not active"}
                onCheckedChange={(checked) => {
                  if (checked) void openPublish();
                  else setUnpublishOpen(true);
                }}
              />
              <Label htmlFor={activeId} className="hidden xl:inline">
                Active
              </Label>
            </span>
          ) : null}
          {narrow ? (
            <Button
              variant="ghost"
              size="icon"
              aria-label="Run history"
              title="Run history"
              onClick={() => setHistorySheetOpen(true)}
            >
              <HistoryIcon aria-hidden />
            </Button>
          ) : null}
          {narrow ? (
            <Button size="sm" loading={liveState.starting} onClick={() => setTestDialog({})}>
              <PlayIcon aria-hidden />
              Test run
            </Button>
          ) : (
            <Button variant="outline" size="sm" loading={liveState.starting} onClick={() => setTestDialog({})}>
              <PlayIcon aria-hidden />
              Test run
            </Button>
          )}
          {!narrow ? (
            <Button size="sm" variant="default" onClick={() => void openPublish()}>
              <RocketIcon aria-hidden />
              Publish
            </Button>
          ) : null}
          <Button
            variant="ghost"
            size="icon"
            aria-label="Workflow settings"
            title="Workflow settings"
            onClick={() => setSettingsOpen(true)}
          >
            <SettingsIcon aria-hidden />
          </Button>
        </div>
      </header>

      {saveState.kind === "error" ? (
        <div
          role="alert"
          className="flex flex-wrap items-center justify-between gap-2 border-b border-failed/40 bg-failed/5 px-3 py-2 text-sm text-failed"
        >
          <span className="flex min-w-0 items-center gap-2">
            <CircleAlertIcon aria-hidden className="size-4 shrink-0" />
            <span className="break-words">Not saved. {saveState.message}</span>
          </span>
          <Button variant="outline" size="sm" onClick={() => void autosave.retry()}>
            Retry save
          </Button>
        </div>
      ) : null}

      {narrow ? (
        <div className="flex min-h-0 flex-1 flex-col">
          {canvas}
          {!viewedRun ? (
            <p className="border-t bg-panel px-3 py-1.5 text-xs text-muted-foreground">
              Editing the workflow needs a tablet or larger screen. You can view it, test runs, and open run history here.
            </p>
          ) : null}
        </div>
      ) : (
        <ResizablePanelGroup orientation="horizontal" className="min-h-0 flex-1">
          <ResizablePanel id="canvas" className="flex min-h-0 min-w-0 flex-col" minSize="30%">
            {canvas}
            <RunHistoryPanel
              workflowId={workflowId}
              nameOf={nameOf}
              selectedRunId={viewRunId}
              onSelect={(run) => {
                setViewRunId(run.id);
                setHistorySheetOpen(false);
              }}
            />
          </ResizablePanel>
          {selectedNode && selectedDescriptor && !viewedRun ? (
            <>
              <ResizableHandle withHandle />
              <ResizablePanel
                id="inspector"
                defaultSize="320px"
                minSize="280px"
                maxSize="480px"
                className="flex min-h-0 flex-col bg-panel"
              >
                <Inspector
                  node={selectedNode}
                  descriptor={selectedDescriptor}
                  onChange={handleNodeChange}
                  onClose={() => editor.select([])}
                  timezone={editorState.workflow.settings.timezone || browserTimezone()}
                  issues={editorState.problems.errors}
                  input={stepData.data?.input ?? null}
                  output={stepData.data?.output ?? null}
                  onTest={() => openSingleStep(selectedNode)}
                  testing={liveState.starting}
                  onDuplicate={duplicateSelected}
                  onDelete={deleteSelected}
                />
              </ResizablePanel>
            </>
          ) : null}
        </ResizablePanelGroup>
      )}

      {narrow ? (
        <RunHistorySheet
          open={historySheetOpen}
          onOpenChange={setHistorySheetOpen}
          workflowId={workflowId}
          nameOf={nameOf}
          selectedRunId={viewRunId}
          onSelect={(run: RunSummary) => {
            setViewRunId(run.id);
            setHistorySheetOpen(false);
          }}
        />
      ) : null}

      {testDialog ? (
        <TestRunDialog
          key={`${testDialog.targetNodeId ?? "all"}-${testDialog.initialTarget ?? "all"}`}
          workflowId={workflowId}
          triggers={triggers}
          initialTriggerId={testDialog.initialTriggerId}
          targetNodeId={narrow ? null : testDialog.targetNodeId ?? selectedNode?.id ?? null}
          targetNodeName={narrow ? null : testDialog.targetNodeName ?? selectedNode?.name ?? null}
          initialTarget={testDialog.initialTarget ?? "all"}
          onStart={startFromDialog}
          ensureSaved={ensureSaved}
          onTestEvent={followTestRun}
          onClose={() => setTestDialog(null)}
        />
      ) : null}

      {chatOpen && chatTrigger ? (
        <TestChatPanel
          chatTrigger={chatTrigger}
          live={liveState}
          onSend={sendChat}
          onClose={() => setChatOpen(false)}
        />
      ) : null}

      {publishOpen ? (
        <PublishDialog
          workflowId={workflowId}
          workflowName={editorState.workflow.name}
          open
          onOpenChange={(open) => {
            if (!open) setPublishOpen(false);
          }}
          workflow={publishDetail}
          onPublished={(version) => {
            setMeta((old) => ({ ...old, published_version_id: version.id }));
          }}
        />
      ) : null}

      {historyOpen ? (
        <VersionHistorySheet
          workflowId={workflowId}
          workflowName={editorState.workflow.name}
          open
          onOpenChange={(open) => {
            if (!open) setHistoryOpen(false);
          }}
          workflow={publishDetail}
          onRestored={(updated) => {
            autosave.adopt(updated);
            setMeta({ published_version_id: updated.published_version_id, updated_at: updated.updated_at });
            setViewRunId(null);
          }}
        />
      ) : null}

      {settingsOpen ? (
        <WorkflowSettingsDialog
          workflowId={workflowId}
          workflowName={editorState.workflow.name}
          settings={editorState.workflow.settings}
          workflows={settingsWorkflows.data?.workflows ?? []}
          onChange={updateSettings}
          onClose={() => setSettingsOpen(false)}
          readOnly={narrow}
        />
      ) : null}

      {unpublishOpen ? (
        <ConfirmDialog
          open
          onOpenChange={(open) => {
            if (!open) setUnpublishOpen(false);
          }}
          title={`Deactivate ${editorState.workflow.name}?`}
          description="Published triggers stop responding. Active runs finish as usual and the draft is kept."
          confirmLabel="Deactivate workflow"
          onConfirm={async () => {
            await unpublish();
            setUnpublishOpen(false);
          }}
        />
      ) : null}

      {conflictState ? (
        <ConflictDialog
          conflict={conflictState}
          onResolve={(choice) => autosave.resolveConflict(choice)}
        />
      ) : null}

      {blocker?.status === "blocked" ? (
        <ConfirmDialog
          open
          onOpenChange={(open) => {
            if (open) return;
            if (leaving.current) leaving.current = false;
            else blocker.reset?.();
          }}
          title="Leave this page?"
          description="Your latest changes have not been saved yet. If you leave now, they will be lost."
          confirmLabel="Leave page"
          onConfirm={() => {
            leaving.current = true;
            blocker.proceed?.();
          }}
        />
      ) : null}
    </div>
  );
}

function RunViewCanvas({ run, catalog }: { run: RunDetail; catalog: readonly NodeDescriptor[] }) {
  const editor = useMemo(() => createEditorStore(run.definition, catalog), [run, catalog]);
  return <WorkflowCanvas editor={editor} readOnly steps={run.steps} />;
}

function RunViewBanner({
  run,
  nameOf,
  onBack,
}: {
  run: RunDetail;
  nameOf: (nodeId: string) => string;
  onBack: () => void;
}) {
  const errors: string[] = [];
  if (run.error) {
    const label = run.error.node_id ? `${nameOf(run.error.node_id)}: ` : "";
    errors.push(`${label}${run.error.error.message}`);
  }
  for (const step of run.steps) {
    if (step.error) {
      const message = `${nameOf(step.node_id)}: ${step.error.message}`;
      if (!errors.includes(message)) errors.push(message);
    }
  }
  return (
    <div role="status" className="pointer-events-none absolute inset-x-2 top-2 z-10 flex justify-center">
      <div className="pointer-events-auto flex max-w-xl min-w-0 flex-col gap-1.5 rounded-lg border bg-card px-3 py-2 text-sm shadow-(--shadow-overlay)">
        <div className="flex flex-wrap items-center gap-2">
          <StatusLabel status={run.status} badge />
          <span className="text-xs text-muted-foreground">
            Viewing run from {formatDateTime(run.started_at ?? run.created_at)}
          </span>
          <Button variant="outline" size="sm" className="ml-auto" onClick={onBack}>
            Back to draft
          </Button>
        </div>
        {errors.length > 0 ? (
          <ul aria-label="Run errors" className="flex flex-col gap-0.5 text-xs text-failed">
            {errors.map((error) => (
              <li key={error} className="flex items-start gap-1.5">
                <CircleAlertIcon aria-hidden className="mt-0.5 size-3.5 shrink-0" />
                <span className="break-words">{error}</span>
              </li>
            ))}
          </ul>
        ) : null}
      </div>
    </div>
  );
}
