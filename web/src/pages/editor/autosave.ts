import type { EditorStore } from "@/features/editor-state";
import { api, ApiError } from "@/lib/api";
import type { ValidationReport, Workflow, WorkflowDetail } from "@/lib/api/types";
import { createStore } from "@/lib/store";

/** What the editor tells the person about saving. */
export type SaveState =
  | { kind: "saved"; revision: number }
  | { kind: "unsaved" }
  | { kind: "saving"; revision: number }
  | { kind: "error"; message: string }
  | {
      kind: "conflict";
      /** The server's current workflow, once loaded. */
      latest: WorkflowDetail | null;
      loading: boolean;
      message: string;
    };

export type SaveOutcome =
  | { ok: true }
  | { ok: false; reason: "conflict" | "error"; message: string };

export interface AutosaveOptions {
  workflowId: string;
  editor: EditorStore;
  revision: number;
  /** Server findings for the draft as loaded. */
  problems?: ValidationReport;
  debounceMs?: number;
  save?: (workflowId: string, revision: number, draft: Workflow) => Promise<WorkflowDetail>;
  load?: (workflowId: string) => Promise<WorkflowDetail>;
  onSaved?: (detail: WorkflowDetail, sent: Workflow) => void;
}

export const SAVE_DEBOUNCE_MS = 500;

/**
 * Saves the editor's draft automatically, keeping undo intact. A lost connection
 * keeps the changes unsaved with a retry; a revision conflict stops saving until
 * the person chooses which copy wins, so one tab never silently overwrites another.
 */
export function createAutosave(options: AutosaveOptions) {
  const { workflowId, editor, debounceMs = SAVE_DEBOUNCE_MS, onSaved } = options;
  const save = options.save ?? ((id, revision, draft) => api.saveWorkflow(id, revision, draft));
  const load = options.load ?? ((id) => api.workflow(id));

  const store = createStore<SaveState>({ kind: "saved", revision: options.revision });
  let revision = options.revision;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let inFlight: Promise<SaveOutcome> | null = null;
  let disposed = false;

  function clearTimer() {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
  }

  function set(next: SaveState) {
    if (!disposed) store.set(next);
  }

  if (options.problems) {
    const current = editor.getState().workflow;
    editor.setServerProblems(options.problems, current);
  }

  function schedule() {
    clearTimer();
    timer = setTimeout(() => {
      timer = undefined;
      void saveNow();
    }, debounceMs);
  }

  function check() {
    if (disposed) return;
    const { dirty } = editor.getState();
    if (!dirty) {
      clearTimer();
      const current = store.get();
      // Only a pending edit can become clean on its own. An error or conflict
      // stays until a save or reload confirms what the server holds.
      if (current.kind === "unsaved") set({ kind: "saved", revision });
      return;
    }
    const current = store.get();
    // A conflict or a failed save waits for the person to act.
    if (current.kind === "conflict" || current.kind === "error") return;
    if (current.kind === "saved" || current.kind === "unsaved") {
      if (current.kind !== "unsaved") set({ kind: "unsaved" });
      schedule();
    }
  }

  let unsubscribe = editor.subscribe(check);

  async function fetchLatest(): Promise<WorkflowDetail | null> {
    try {
      return await load(workflowId);
    } catch {
      return null;
    }
  }

  async function performSave(): Promise<SaveOutcome> {
    const snapshot = editor.getState().workflow;
    const current = store.get();
    // After a failed save the server's copy is unknown, so even a clean draft
    // is saved again to confirm it.
    if (!editor.getState().dirty && current.kind !== "error") {
      if (current.kind !== "saved") set({ kind: "saved", revision });
      return { ok: true };
    }
    const sentRevision = revision;
    set({ kind: "saving", revision: sentRevision });
    try {
      const detail = await save(workflowId, sentRevision, snapshot);
      revision = detail.revision;
      // The exact draft sent is the saved one, so edits made during the save stay dirty.
      editor.markSaved(snapshot);
      editor.setServerProblems(detail.problems, snapshot);
      onSaved?.(detail, snapshot);
      if (disposed) return { ok: true };
      if (editor.getState().dirty) {
        set({ kind: "unsaved" });
        schedule();
      } else {
        set({ kind: "saved", revision });
      }
      return { ok: true };
    } catch (cause) {
      if (cause instanceof ApiError && cause.status === 409) {
        const message = cause.message || "This workflow changed in another tab.";
        set({ kind: "conflict", latest: null, loading: true, message });
        const latest = await fetchLatest();
        if (!disposed && store.get().kind === "conflict") {
          set({ kind: "conflict", latest, loading: false, message });
        }
        return { ok: false, reason: "conflict", message };
      }
      const message = cause instanceof Error ? cause.message : "Couldn't save the workflow. Try again.";
      set({ kind: "error", message });
      return { ok: false, reason: "error", message };
    }
  }

  async function saveNow(): Promise<SaveOutcome> {
    clearTimer();
    if (disposed) return { ok: true };
    const current = store.get();
    if (current.kind === "conflict") {
      return { ok: false, reason: "conflict", message: current.message };
    }
    if (inFlight) {
      const prior = await inFlight;
      if (!prior.ok) return prior;
      if (disposed) return { ok: true };
      const after = store.get();
      if (after.kind === "conflict") {
        return { ok: false, reason: "conflict", message: after.message };
      }
      if (!editor.getState().dirty) return { ok: true };
      return saveNow();
    }
    const run = performSave();
    inFlight = run;
    try {
      return await run;
    } finally {
      if (inFlight === run) inFlight = null;
    }
  }

  /** Saves everything up to the latest change, or reports why it could not. */
  async function flush(): Promise<SaveOutcome> {
    for (let attempt = 0; attempt < 10; attempt++) {
      const outcome = await saveNow();
      if (!outcome.ok) return outcome;
      if (!editor.getState().dirty) return outcome;
      const current = store.get();
      if (current.kind === "conflict") return { ok: false, reason: "conflict", message: current.message };
      if (current.kind === "error") return { ok: false, reason: "error", message: current.message };
    }
    return { ok: false, reason: "error", message: "The workflow kept changing while saving. Try again." };
  }

  async function retry(): Promise<SaveOutcome> {
    const current = store.get();
    if (current.kind === "conflict") return { ok: false, reason: "conflict", message: current.message };
    return flush();
  }

  /** Resolves a revision conflict in the person's favour, explicitly. */
  async function resolveConflict(choice: "mine" | "theirs"): Promise<SaveOutcome> {
    clearTimer();
    const current = store.get();
    if (current.kind !== "conflict") return { ok: true };
    let latest = current.latest;
    if (!latest) {
      set({ ...current, loading: true });
      const loaded = await fetchLatest();
      if (disposed) return { ok: true };
      if (!loaded) {
        const message = "Couldn't load the latest version. Check your connection and try again.";
        set({ kind: "conflict", latest: null, loading: false, message });
        return { ok: false, reason: "error", message };
      }
      latest = loaded;
      set({ ...current, latest, loading: false });
    }

    if (choice === "theirs") {
      revision = latest.revision;
      editor.load(latest.draft);
      editor.setServerProblems(latest.problems, latest.draft);
      onSaved?.(latest, latest.draft);
      set({ kind: "saved", revision });
      return { ok: true };
    }

    const snapshot = editor.getState().workflow;
    set({ kind: "saving", revision: latest.revision });
    try {
      const detail = await save(workflowId, latest.revision, snapshot);
      revision = detail.revision;
      editor.markSaved(snapshot);
      editor.setServerProblems(detail.problems, snapshot);
      onSaved?.(detail, snapshot);
      if (disposed) return { ok: true };
      if (editor.getState().dirty) {
        set({ kind: "unsaved" });
        schedule();
      } else {
        set({ kind: "saved", revision });
      }
      return { ok: true };
    } catch (cause) {
      if (cause instanceof ApiError && cause.status === 409) {
        const newest = await fetchLatest();
        const message = cause.message || "This workflow changed in another tab.";
        set({ kind: "conflict", latest: newest, loading: false, message });
        return { ok: false, reason: "conflict", message };
      }
      const message = cause instanceof Error ? cause.message : "Couldn't save the workflow. Try again.";
      set({ kind: "conflict", latest, loading: false, message });
      return { ok: false, reason: "error", message };
    }
  }

  /** Replaces the draft with a server copy, such as after restoring a version. */
  function adopt(detail: WorkflowDetail) {
    clearTimer();
    revision = detail.revision;
    editor.load(detail.draft);
    editor.setServerProblems(detail.problems, detail.draft);
    onSaved?.(detail, detail.draft);
    set({ kind: "saved", revision });
  }

  /** True while the editor has changes the server does not have yet. */
  function hasUnsaved(): boolean {
    const current = store.get();
    if (current.kind === "saving" || current.kind === "error" || current.kind === "conflict") return true;
    return editor.getState().dirty;
  }

  /** Subscribes to the editor again; React StrictMode mounts effects twice. */
  function attach() {
    disposed = false;
    unsubscribe();
    unsubscribe = editor.subscribe(check);
    if (editor.getState().dirty) check();
  }

  /** Stops timers and subscriptions when the editor unmounts. */
  function detach() {
    disposed = true;
    clearTimer();
    unsubscribe();
  }

  function dispose() {
    detach();
  }

  return {
    use: store.use,
    getState: store.get,
    subscribe: store.subscribe,
    flush,
    retry,
    resolveConflict,
    adopt,
    hasUnsaved,
    saveNow,
    attach,
    detach,
    dispose,
  };
}

export type Autosave = ReturnType<typeof createAutosave>;
