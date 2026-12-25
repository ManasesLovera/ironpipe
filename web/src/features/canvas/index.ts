/**
 * The workflow canvas.
 *
 * ```tsx
 * const [editor] = useState(() => createEditorStore(draft, nodeTypes));
 * <WorkflowCanvas editor={editor} onOpenInspector={open} onTestRun={run} steps={run?.steps} />
 * ```
 *
 * A run view passes `readOnly`, the run's `definition` as the workflow, and its `steps`.
 */
export type { RunStepView } from "./flow";
export { WorkflowCanvas, type CanvasHandle, type WorkflowCanvasProps } from "./WorkflowCanvas";
