/**
 * The editor's state, independent of the canvas library.
 *
 * ```ts
 * const editor = createEditorStore(detail.draft, nodeTypes);
 * const { workflow, selection, dirty, problems } = editor.use(); // in a component
 * const snapshot = editor.getState().workflow;
 * await api.workflows.save(snapshot);
 * editor.markSaved(snapshot); // history is kept, so undo still works
 * ```
 */
export * from "./clipboard";
export * from "./graph";
export * from "./ids";
export * from "./layout";
export * from "./store";
export * from "./validate";
