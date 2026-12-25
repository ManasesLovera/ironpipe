import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createEditorStore } from "@/features/editor-state";
import { ApiError } from "@/lib/api/http";
import type { Workflow, WorkflowDetail } from "@/lib/api/types";
import { createData } from "@/mocks/data";

import { createAutosave, type Autosave } from "./autosave";

const { nodeTypes, workflows } = createData();
const draft = (): Workflow => structuredClone(workflows[0]!.draft);

function detail(draftValue: Workflow, revision: number): WorkflowDetail {
  return {
    id: "wf_chat",
    draft: draftValue,
    revision,
    published_version_id: null,
    archived: false,
    created_at: "2026-12-24T15:00:00.000Z",
    updated_at: "2026-12-24T15:00:00.000Z",
    problems: { errors: [], warnings: [] },
  };
}

const conflict = () =>
  new ApiError(409, { code: "revision_conflict", message: "Someone else saved revision 4.", run_id: null, issues: [] });
const offline = () =>
  new ApiError(0, {
    code: "network_error",
    message: "The server can't be reached. Check your connection and try again.",
    run_id: null,
    issues: [],
  });

function setup(options: { debounceMs?: number } = {}) {
  const editor = createEditorStore(draft(), nodeTypes);
  let revision = 3;
  const save = vi.fn(async (_id: string, rev: number, next: Workflow) => {
    if (rev !== revision) throw conflict();
    revision++;
    return detail(next, revision);
  });
  const load = vi.fn(async () => detail(draft(), revision));
  const onSaved = vi.fn();
  const autosave: Autosave = createAutosave({
    workflowId: "wf_chat",
    editor,
    revision,
    debounceMs: options.debounceMs,
    save,
    load,
    onSaved,
  });
  return { editor, autosave, save, load, onSaved, currentRevision: () => revision };
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.restoreAllMocks();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("automatic saving", () => {
  it("waits for a pause, then saves and keeps undo working", async () => {
    const { editor, autosave, save, onSaved, currentRevision } = setup();
    editor.rename("urgent", "AB");
    expect(editor.getState().dirty).toBe(true);
    expect(autosave.getState()).toEqual({ kind: "unsaved" });
    expect(save).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(500);
    expect(save).toHaveBeenCalledTimes(1);
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 4 });
    expect(currentRevision()).toBe(4);
    expect(editor.getState().dirty).toBe(false);
    expect(onSaved).toHaveBeenCalledWith(expect.objectContaining({ revision: 4 }), expect.anything());

    // Undo still reaches the draft before the automatic save.
    expect(editor.getState().canUndo).toBe(true);
    editor.undo();
    expect(editor.getState().workflow.nodes[1]!.name).toBe("Is it urgent?");
    expect(editor.getState().dirty).toBe(true);

    await vi.advanceTimersByTimeAsync(500);
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[1]![1]).toBe(4);
    expect(save.mock.calls[1]![2].nodes[1]!.name).toBe("Is it urgent?");
    expect(editor.getState().dirty).toBe(false);
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 5 });
  });

  it("keeps changes made while a save is in flight", async () => {
    const { editor, autosave, save } = setup();
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const original = save.getMockImplementation()!;
    save.mockImplementationOnce(async (id, rev, next) => {
      await gate;
      return original(id, rev, next);
    });

    editor.rename("urgent", "First");
    await vi.advanceTimersByTimeAsync(500);
    expect(autosave.getState().kind).toBe("saving");

    editor.rename("urgent", "Second");
    expect(editor.getState().dirty).toBe(true);
    release();
    await vi.advanceTimersByTimeAsync(0);
    expect(autosave.getState()).toEqual({ kind: "unsaved" });
    expect(editor.getState().dirty).toBe(true);

    await vi.advanceTimersByTimeAsync(500);
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[1]![2].nodes[1]!.name).toBe("Second");
    expect(editor.getState().dirty).toBe(false);
  });

  it("returns to saved when an undo reaches the saved draft before the timer", async () => {
    const { editor, autosave, save } = setup();
    editor.rename("urgent", "A");
    expect(autosave.getState().kind).toBe("unsaved");
    editor.undo();
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 3 });
    await vi.advanceTimersByTimeAsync(1000);
    expect(save).not.toHaveBeenCalled();
  });
});

describe("lost connection while saving", () => {
  it("shows the failure, keeps the changes, and saves on retry", async () => {
    const { editor, autosave, save } = setup();
    save.mockRejectedValueOnce(offline());

    editor.rename("urgent", "Offline edit");
    await vi.advanceTimersByTimeAsync(500);
    expect(autosave.getState()).toEqual({
      kind: "error",
      message: "The server can't be reached. Check your connection and try again.",
    });
    expect(editor.getState().dirty).toBe(true);
    expect(autosave.hasUnsaved()).toBe(true);
    expect(save).toHaveBeenCalledTimes(1);

    // Editing again does not spin or throw away the error.
    editor.rename("urgent", "Still offline");
    await vi.advanceTimersByTimeAsync(1000);
    expect(save).toHaveBeenCalledTimes(1);
    expect(autosave.getState().kind).toBe("error");

    const outcome = await autosave.retry();
    expect(outcome).toEqual({ ok: true });
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 4 });
    expect(editor.getState().dirty).toBe(false);
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[1]![2].nodes[1]!.name).toBe("Still offline");
  });

  it("flush reports the failure instead of pretending the draft was saved", async () => {
    const { editor, autosave, save } = setup();
    save.mockRejectedValueOnce(offline());
    editor.rename("urgent", "Change");
    const outcome = await autosave.flush();
    expect(outcome).toMatchObject({ ok: false, reason: "error" });
    expect(editor.getState().dirty).toBe(true);
    expect(autosave.hasUnsaved()).toBe(true);
  });
});

describe("unknown save result", () => {
  it("stays unsaved after a lost reply and an undo until a save settles the server copy", async () => {
    const editor = createEditorStore(draft(), nodeTypes);
    let serverRevision = 3;
    let serverDraft = draft();
    let loseReply = true;
    const save = vi.fn(async (_id: string, rev: number, next: Workflow) => {
      if (rev !== serverRevision) throw conflict();
      serverRevision++;
      serverDraft = next;
      if (loseReply) {
        loseReply = false;
        // The server stored the draft, but the response never arrived.
        throw offline();
      }
      return detail(next, serverRevision);
    });
    const load = vi.fn(async () => detail(serverDraft, serverRevision));
    const autosave = createAutosave({
      workflowId: "wf_chat",
      editor,
      revision: 3,
      debounceMs: 500,
      save,
      load,
    });

    editor.rename("urgent", "Only on the server");
    await vi.advanceTimersByTimeAsync(500);
    expect(autosave.getState().kind).toBe("error");
    expect(serverDraft.nodes[1]!.name).toBe("Only on the server");

    // Undoing back to the old text must not claim everything is saved.
    editor.undo();
    expect(editor.getState().dirty).toBe(false);
    expect(autosave.getState().kind).toBe("error");
    expect(autosave.hasUnsaved()).toBe(true);
    await vi.advanceTimersByTimeAsync(1000);
    expect(autosave.getState().kind).toBe("error");

    // A save now finds the server's newer revision and asks which copy wins.
    const outcome = await autosave.flush();
    expect(outcome).toMatchObject({ ok: false, reason: "conflict" });
    expect(autosave.getState()).toMatchObject({ kind: "conflict", latest: { revision: 4 } });
    expect(serverDraft.nodes[1]!.name).toBe("Only on the server");

    const kept = await autosave.resolveConflict("mine");
    expect(kept).toEqual({ ok: true });
    expect(save).toHaveBeenLastCalledWith("wf_chat", 4, expect.anything());
    expect(serverDraft.nodes[1]!.name).toBe("Is it urgent?");
    expect(editor.getState().dirty).toBe(false);
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 5 });
  });

  it("confirms a clean draft with a save when the failed save never reached the server", async () => {
    const { editor, autosave, save } = setup();
    save.mockRejectedValueOnce(offline());
    editor.rename("urgent", "Never stored");
    await vi.advanceTimersByTimeAsync(500);
    expect(autosave.getState().kind).toBe("error");

    editor.undo();
    expect(editor.getState().dirty).toBe(false);
    const outcome = await autosave.flush();
    expect(outcome).toEqual({ ok: true });
    expect(save).toHaveBeenCalledTimes(2);
    expect(save.mock.calls[1]![1]).toBe(3);
    expect(save.mock.calls[1]![2].nodes[1]!.name).toBe("Is it urgent?");
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 4 });
  });

  it("does not clear a conflict when an undo makes the editor clean", async () => {
    const { editor, autosave, save, load } = setup();
    save.mockRejectedValueOnce(conflict());
    load.mockResolvedValueOnce(detail({ ...draft(), name: "Other tab" }, 4));
    editor.rename("urgent", "Mine");
    await vi.advanceTimersByTimeAsync(500);
    expect(autosave.getState().kind).toBe("conflict");

    editor.undo();
    expect(editor.getState().dirty).toBe(false);
    expect(autosave.getState().kind).toBe("conflict");
    expect(autosave.hasUnsaved()).toBe(true);
    expect(await autosave.flush()).toMatchObject({ ok: false, reason: "conflict" });
    expect(save).toHaveBeenCalledTimes(1);

    const outcome = await autosave.resolveConflict("theirs");
    expect(outcome).toEqual({ ok: true });
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 4 });
  });
});

describe("revision conflicts between tabs", () => {
  it("stops saving on 409 and waits for the person to choose", async () => {
    const { editor, autosave, save, load } = setup();
    // Another tab saved revision 4 first.
    let serverRevision = 4;
    save.mockImplementation(async (_id, rev, next) => {
      if (rev !== serverRevision) throw conflict();
      serverRevision++;
      return detail(next, serverRevision);
    });
    const latest = detail({ ...draft(), name: "Saved by the other tab" }, 4);
    load.mockResolvedValueOnce(latest);

    editor.rename("urgent", "Mine");
    await vi.advanceTimersByTimeAsync(500);
    expect(save).toHaveBeenCalledTimes(1);
    expect(save).toHaveBeenCalledWith("wf_chat", 3, expect.anything());
    expect(autosave.getState()).toMatchObject({ kind: "conflict", loading: false, latest: { revision: 4 } });
    expect(load).toHaveBeenCalledWith("wf_chat");
    expect(editor.getState().dirty).toBe(true);

    // Later edits do not attempt another save while the conflict is unresolved.
    editor.rename("urgent", "Mine again");
    await vi.advanceTimersByTimeAsync(1000);
    expect(await autosave.flush()).toMatchObject({ ok: false, reason: "conflict" });
    expect(save).toHaveBeenCalledTimes(1);
  });

  it("loads the latest version and discards local changes when asked", async () => {
    const { editor, autosave, save, load } = setup();
    let serverRevision = 4;
    save.mockImplementation(async (_id, rev, next) => {
      if (rev !== serverRevision) throw conflict();
      serverRevision++;
      return detail(next, serverRevision);
    });
    const other = structuredClone(draft());
    other.name = "Saved by the other tab";
    load.mockResolvedValue(detail(other, 4));

    editor.rename("urgent", "Mine");
    await vi.advanceTimersByTimeAsync(500);
    expect(autosave.getState().kind).toBe("conflict");

    const outcome = await autosave.resolveConflict("theirs");
    expect(outcome).toEqual({ ok: true });
    expect(editor.getState().workflow.name).toBe("Saved by the other tab");
    expect(editor.getState().dirty).toBe(false);
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 4 });

    // The next edit saves against the loaded revision.
    editor.rename("urgent", "After reload");
    await vi.advanceTimersByTimeAsync(500);
    expect(save.mock.calls.at(-1)![1]).toBe(4);
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 5 });
  });

  it("overwrites only when the person keeps their changes, using the latest revision", async () => {
    const editor = createEditorStore(draft(), nodeTypes);
    let serverRevision = 4;
    const serverDraft = { ...draft(), name: "Saved by the other tab" };
    const save = vi.fn(async (_id: string, rev: number, next: Workflow) => {
      if (rev !== serverRevision) throw conflict();
      serverRevision++;
      return detail(next, serverRevision);
    });
    const load = vi.fn(async () => detail(structuredClone(serverDraft), serverRevision));
    const autosave = createAutosave({
      workflowId: "wf_chat",
      editor,
      revision: 3,
      debounceMs: 500,
      save,
      load,
    });

    editor.rename("urgent", "Mine");
    await vi.advanceTimersByTimeAsync(500);
    expect(autosave.getState()).toMatchObject({ kind: "conflict", latest: { revision: 4 } });

    const outcome = await autosave.resolveConflict("mine");
    expect(outcome).toEqual({ ok: true });
    expect(save).toHaveBeenLastCalledWith("wf_chat", 4, expect.objectContaining({ nodes: expect.any(Array) }));
    expect(save.mock.calls.at(-1)![2].nodes[1]!.name).toBe("Mine");
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 5 });
    expect(editor.getState().dirty).toBe(false);
  });

  it("keeps the conflict open when loading the latest version fails", async () => {
    const { editor, autosave, save, load } = setup();
    save.mockRejectedValueOnce(conflict());
    load.mockRejectedValueOnce(offline());
    editor.rename("urgent", "Mine");
    await vi.advanceTimersByTimeAsync(500);
    expect(autosave.getState()).toMatchObject({ kind: "conflict", latest: null, loading: false });

    load.mockResolvedValueOnce(detail(draft(), 4));
    const outcome = await autosave.resolveConflict("theirs");
    expect(outcome).toEqual({ ok: true });
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 4 });
  });
});

describe("adopting a restored version", () => {
  it("replaces the draft and saves later edits against its revision", async () => {
    const { editor, autosave, save } = setup();
    const restored = detail({ ...draft(), name: "Restored" }, 9);
    autosave.adopt(restored);
    expect(editor.getState().workflow.name).toBe("Restored");
    expect(editor.getState().dirty).toBe(false);
    expect(autosave.getState()).toEqual({ kind: "saved", revision: 9 });
    editor.rename("urgent", "After restore");
    await vi.advanceTimersByTimeAsync(500);
    expect(save.mock.calls.at(-1)![1]).toBe(9);
  });
});
