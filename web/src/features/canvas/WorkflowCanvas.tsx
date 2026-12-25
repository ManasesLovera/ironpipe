import {
  Background,
  BackgroundVariant,
  MiniMap,
  Panel,
  ReactFlow,
  ReactFlowProvider,
  useReactFlow,
  useReactFlowStoreApi,
  type Connection,
  type FinalConnectionState,
  type OnConnect,
  type OnEdgesChange,
  type OnNodesChange,
  type XYPosition,
} from "@xyflow/react";
import { XIcon } from "lucide-react";
import { forwardRef, useCallback, useEffect, useImperativeHandle, useMemo, useRef, useState, type Ref } from "react";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import {
  edgeId,
  edgeRef,
  GRID,
  inputsOf,
  outputsOf,
  portLabel,
  snap,
  type AddOptions,
  type EdgeRef,
  type EditorStore,
} from "@/features/editor-state";
import type { StepStatus } from "@/lib/api/types";

import { describeChanges } from "./announce";
import { CanvasContext, type CanvasActions } from "./context";
import { dropTarget } from "./drop";
import { toFlowEdges, toFlowNodes, type RunStepView } from "./flow";
import { stepIcon } from "./icons";
import { PickDialog, type PickGroup } from "./PickDialog";
import { searchSteps } from "./search";
import { StepEdge, type StepFlowEdge } from "./StepEdge";
import { StepNode, type StepFlowNode } from "./StepNode";
import { TOOL_ICONS, Toolbar, type Tool } from "./Toolbar";
import { useCanvasKeys } from "./useCanvasKeys";

import "./canvas.css";

export interface CanvasHandle {
  fit: () => void;
  /** Selects, shows, and focuses a step, such as one from a problem list. */
  focusStep: (nodeId: string) => void;
  openAddStep: () => void;
}

export interface WorkflowCanvasProps {
  editor: EditorStore;
  /** Allows looking around and copying, but no changes. */
  readOnly?: boolean;
  /** The run to show; its statuses are announced as they change. */
  steps?: readonly RunStepView[];
  /** Enter or a double click on a step. */
  onOpenInspector?: (nodeId: string) => void;
  /** Ctrl+Enter. */
  onTestRun?: () => void;
  ref?: Ref<CanvasHandle>;
}

const nodeTypes = { step: StepNode };
const edgeTypes = { step: StepEdge };
const NO_STEPS: readonly RunStepView[] = [];
const FIT = { padding: "40px", maxZoom: 1 } as const;
const SNAP: [number, number] = [GRID, GRID];
/** React Flow's connection as an edge of the workflow. */
const toEdge = (c: { source: string; sourceHandle?: string | null; target: string; targetHandle?: string | null }): EdgeRef => ({
  from: c.source,
  output: c.sourceHandle ?? "main",
  to: c.target,
  input: c.targetHandle ?? "main",
});
const ARROWS: Record<string, [number, number]> = {
  ArrowLeft: [-1, 0],
  ArrowRight: [1, 0],
  ArrowUp: [0, -1],
  ArrowDown: [0, 1],
};

type Picking = { kind: "add"; options: AddOptions; returnTo: string | null } | { kind: "connect"; from: string };

/**
 * The workflow as a graph. It fills its parent, which must have a height.
 *
 * Measured with 200 steps and 190 connections (production build, headless
 * Chromium, 1440x760, i7-4712MQ with Intel HD 4600, 2026-12-25), over 120
 * pointer moves. The machine was busy (load 12 to 22 on 8 threads), so runs vary.
 * The median frame was 16.7 ms (60 fps) for every gesture.
 *
 * | p95 frame time | GPU | Software rendering |
 * | --- | --- | --- |
 * | Drag a step | 17 to 33 ms | 17 ms |
 * | Pan at 114% | 17 to 33 ms | 17 to 50 ms |
 * | Pan with all 200 visible | 33 to 133 ms | 50 to 100 ms |
 *
 * Smooth drags depend on every React Flow handler being stable: with inline
 * ones, p95 was 50 to 67 ms.
 */
export const WorkflowCanvas = forwardRef<CanvasHandle, Omit<WorkflowCanvasProps, "ref">>(
  function WorkflowCanvas(props, ref) {
    return (
      <ReactFlowProvider>
        <Canvas ref={ref} {...props} />
      </ReactFlowProvider>
    );
  },
);

const Canvas = forwardRef<CanvasHandle, Omit<WorkflowCanvasProps, "ref">>(function Canvas(
  { editor, readOnly = false, steps = NO_STEPS, onOpenInspector, onTestRun },
  ref,
) {
  const state = editor.use();
  const { workflow, selection } = state;
  const flow = useReactFlow<StepFlowNode>();
  const stores = useReactFlowStoreApi();
  const root = useRef<HTMLDivElement>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [picking, setPicking] = useState<Picking | null>(null);
  const [menu, setMenu] = useState<{ id: string; x: number; y: number } | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [minimap, setMinimap] = useState(false);
  const [message, setMessage] = useState({ text: "", n: 0 });
  const focusNext = useRef<string | null>(null);
  const pointer = useRef(false);
  /** Space builds a selection, which moving focus then leaves alone. */
  const marking = useRef(false);

  // React Flow owns drag positions and measurements between editor changes.
  const build = (previous: readonly StepFlowNode[]) => ({
    state,
    steps,
    editing,
    nodes: toFlowNodes(state, steps, editing, previous),
    edges: toFlowEdges(state, steps),
  });
  const [view, setView] = useState(() => build([]));
  if (view.state !== state || view.steps !== steps || view.editing !== editing) setView(build(view.nodes));

  const announce = useCallback((text: string) => setMessage(({ n }) => ({ text, n: n + 1 })), []);
  const refuse = useCallback(
    (reason: string) => {
      setRefusal(reason);
      announce(reason);
    },
    [announce],
  );
  const done = useCallback(
    (text: string) => {
      setRefusal(null);
      announce(text);
    },
    [announce],
  );

  const nameOf = useCallback(
    (id: string) => editor.getState().workflow.nodes.find((n) => n.id === id)?.name ?? id,
    [editor],
  );
  const element = (id: string) =>
    [...(root.current?.querySelectorAll<HTMLElement>(".react-flow__node") ?? [])].find((n) => n.dataset.id === id);

  const reveal = useCallback(
    (id: string) => {
      const node = editor.getState().workflow.nodes.find((n) => n.id === id);
      const { transform, width, height } = stores.viewportStore.getState();
      if (!node || !width) return;
      const [tx, ty, zoom] = transform;
      const x = node.position.x * zoom + tx;
      const y = node.position.y * zoom + ty;
      if (x < 0 || y < 0 || x + 200 * zoom > width || y + 68 * zoom > height) {
        void flow.setCenter(node.position.x + 100, node.position.y + 34, { zoom });
      }
    },
    [editor, flow, stores],
  );

  // Focus a step once React Flow has rendered it.
  useEffect(() => {
    const id = focusNext.current;
    const target = id && element(id);
    if (!target) return;
    focusNext.current = null;
    target.focus({ preventScroll: true });
    reveal(id);
  });

  const focusStep = useCallback(
    (id: string | null) => {
      const target = id && element(id);
      if (target) target.focus({ preventScroll: true });
      else root.current?.focus({ preventScroll: true });
    },
    [],
  );

  /** The middle of what is visible, for steps added without a place. */
  const center = useCallback(() => {
    const box = root.current!.getBoundingClientRect();
    const at = flow.screenToFlowPosition({ x: box.x + box.width / 2, y: box.y + box.height / 2 });
    return snap({ x: at.x - 100, y: at.y - 34 });
  }, [flow]);

  const openAdd = useCallback(
    (options?: AddOptions, returnTo: string | null = null) => {
      if (readOnly) return;
      const { selection, workflow } = editor.getState();
      // With one step selected, the new one follows it.
      const only = selection.nodes.length === 1 ? workflow.nodes.find((n) => n.id === selection.nodes[0]) : undefined;
      const implied = only && outputsOf(only).some((o) => !workflow.edges.some((e) => e.from === only.id && edgeRef(e).output === o));
      setPicking({
        kind: "add",
        options: options ?? (implied ? { from: { node: only.id } } : { position: center() }),
        returnTo: returnTo ?? only?.id ?? null,
      });
    },
    [center, editor, readOnly, setPicking],
  );

  const remove = useCallback(
    (ids: readonly string[], edge: EdgeRef | null) => {
      if (readOnly || (ids.length === 0 && !edge)) return;
      const what = ids.length === 1 ? nameOf(ids[0]!) : ids.length > 1 ? `${ids.length} steps` : "the connection";
      if (ids.length) editor.removeNodes(ids);
      else editor.removeEdge(edge!);
      const after = editor.getState().workflow;
      done(`Deleted ${what}. Press Ctrl+Z to undo.`);
      toast(`Deleted ${what}`, {
        // Only undoes this deletion, not whatever came after it.
        action: { label: "Undo", onClick: () => editor.getState().workflow === after && editor.undo() },
      });
      root.current?.focus({ preventScroll: true });
    },
    [done, editor, nameOf, readOnly],
  );

  const actions = useMemo<CanvasActions>(
    () => ({
      openMenu(id) {
        const box = root.current!.getBoundingClientRect();
        const node = element(id)?.getBoundingClientRect() ?? box;
        editor.select(editor.getState().selection.nodes.includes(id) ? editor.getState().selection.nodes : [id]);
        setMenu({ id, x: node.left - box.left + 16, y: node.bottom - box.top });
      },
      rename: (id) => !readOnly && setEditing(id),
      endRename(id, name) {
        setEditing(null);
        if (name !== null) editor.rename(id, name);
        // A blur means focus already went elsewhere.
        if (document.activeElement?.getAttribute("aria-label") === "Step name") focusNext.current = id;
      },
      insertOnEdge: (edge) => openAdd({ edge }),
      removeEdge: (edge) => remove([], edge),
    }),
    [editor, openAdd, readOnly, remove],
  );
  const context = useMemo(() => ({ readOnly, actions }), [readOnly, actions]);

  const link = useCallback(
    (edge: EdgeRef) => {
      const result = editor.connect(edge);
      if (result.ok) done(`Connected ${nameOf(edge.from)} to ${nameOf(edge.to)}.`);
      else refuse(result.reason);
    },
    [done, editor, nameOf, refuse],
  );

  function add(type: string, options: AddOptions) {
    const result = editor.addNode(type, options);
    setPicking(null);
    if (result.ok) {
      done(`Added ${nameOf(result.id)}.`);
      focusNext.current = result.id;
    } else refuse(result.reason);
  }

  function duplicate(ids: readonly string[]) {
    if (readOnly || ids.length === 0) return;
    const added = editor.duplicate(ids);
    done(`Duplicated ${added.length === 1 ? nameOf(ids[0]!) : `${added.length} steps`}.`);
    focusNext.current = added[0] ?? null;
  }

  function toggle(ids: readonly string[]) {
    if (readOnly || ids.length === 0) return;
    editor.toggleDisabled(ids);
    const off = editor.getState().workflow.nodes.find((n) => n.id === ids[0])?.disabled;
    done(`${off ? "Disabled" : "Enabled"} ${ids.length === 1 ? nameOf(ids[0]!) : `${ids.length} steps`}.`);
  }

  function history(direction: "undo" | "redo") {
    if (readOnly) return;
    const focused = document.activeElement?.closest<HTMLElement>(".react-flow__node")?.dataset.id;
    const worked = editor[direction]();
    // Do not let focus fall out of the canvas with a step that went away.
    const { workflow, selection } = editor.getState();
    if (focused && !workflow.nodes.some((n) => n.id === focused)) {
      focusNext.current = selection.nodes[0] ?? null;
      root.current?.focus({ preventScroll: true });
    }
    done(worked ? (direction === "undo" ? "Undone." : "Redone.") : `Nothing to ${direction}.`);
  }

  function paste(text: string, at?: XYPosition) {
    if (readOnly) return false;
    const result = editor.paste(text, at);
    if (result.ok) {
      done(`Pasted ${result.ids.length === 1 ? nameOf(result.ids[0]!) : `${result.ids.length} steps`}.`);
      focusNext.current = result.ids[0] ?? null;
    } else if (result.reason) refuse(result.reason);
    return result.ok || !!result.reason;
  }

  function copyText(ids: readonly string[]) {
    if (ids.length === 0) return null;
    announce(`Copied ${ids.length === 1 ? nameOf(ids[0]!) : `${ids.length} steps`}.`);
    return editor.copy(ids);
  }

  useCanvasKeys(root, {
    onCopy: () => copyText(editor.getState().selection.nodes),
    onPaste: (text) => paste(text),
    onKeyDown(event, nodeId) {
      const { selection } = editor.getState();
      const key = event.key.toLowerCase();
      const onButton = event.target instanceof Element && !!event.target.closest("button");
      // The focused step counts even if nothing selected it yet.
      const ids = nodeId && !selection.nodes.includes(nodeId) ? [nodeId] : selection.nodes;
      const handle = (run: () => void) => {
        event.preventDefault();
        event.stopPropagation();
        run();
      };

      if (event.ctrlKey || event.metaKey) {
        // Read-only leaves Ctrl+K to the app's command menu.
        if (key === "k" && !readOnly) handle(() => openAdd());
        else if (key === "enter" && onTestRun) handle(onTestRun);
        else if (key === "z") handle(() => history(event.shiftKey ? "redo" : "undo"));
        else if (key === "d") handle(() => duplicate(ids));
        else if (key === "a") {
          handle(() => {
            marking.current = true;
            editor.selectAll();
            announce("All steps selected.");
          });
        }
        return;
      }
      if (event.altKey) return;
      if (event.shiftKey && event.code === "Digit1") handle(() => void flow.fitView(FIT));
      else if (key === "+" || key === "=") handle(() => void flow.zoomIn());
      else if (key === "-") handle(() => void flow.zoomOut());
      else if (key === "escape") {
        handle(() => {
          marking.current = false;
          setRefusal(null);
          editor.select([]);
        });
      } else if (onButton) return;
      else if (key === "delete" || key === "backspace") handle(() => remove(ids, selection.edge));
      else if (key === "d") handle(() => toggle(ids));
      else if (Object.hasOwn(ARROWS, event.key) && ids.length && !readOnly) {
        const [x, y] = ARROWS[event.key]!;
        const distance = event.shiftKey ? GRID * 5 : GRID;
        handle(() => {
          editor.nudge(ids, x * distance, y * distance);
          const moved = editor.getState().workflow.nodes.find((n) => n.id === ids[0])!.position;
          announce(ids.length === 1 ? `Moved ${nameOf(ids[0]!)} to ${moved.x}, ${moved.y}.` : `Moved ${ids.length} steps.`);
        });
      } else if (!nodeId) return;
      else if (key === "enter") handle(() => onOpenInspector?.(nodeId));
      else if (key === " ") {
        handle(() => {
          // The first press keeps the step that focus selected.
          const first = !marking.current && selection.nodes.length === 1 && selection.nodes[0] === nodeId;
          marking.current = true;
          const chosen = !first && selection.nodes.includes(nodeId);
          editor.select(chosen ? selection.nodes.filter((id) => id !== nodeId) : [...selection.nodes, nodeId]);
          announce(`${nameOf(nodeId)} ${chosen ? "removed from" : "added to"} the selection.`);
        });
      } else if (key === "f2") handle(() => actions.rename(nodeId));
      else if (key === "contextmenu" || (event.shiftKey && key === "f10")) handle(() => actions.openMenu(nodeId));
    },
  });

  useImperativeHandle(
    ref,
    () => ({
      fit: () => void flow.fitView(FIT),
      focusStep(id) {
        editor.select([id]);
        focusStep(id);
        reveal(id);
      },
      openAddStep: () => openAdd(),
    }),
    [editor, flow, focusStep, openAdd, reveal],
  );

  // Status changes are collected for a moment and announced together.
  const seen = useRef(new Map(steps.map((s) => [s.node_id, s.status])));
  const changed = useRef(new Map<string, StepStatus>());
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => {
    for (const step of steps) {
      if (seen.current.get(step.node_id) !== step.status) changed.current.set(step.node_id, step.status);
    }
    seen.current = new Map(steps.map((s) => [s.node_id, s.status]));
    if (changed.current.size === 0) return;
    // Not restarted by later changes, so a busy run is still announced.
    timer.current ??= setTimeout(() => {
      timer.current = null;
      const text = describeChanges(changed.current, nameOf);
      changed.current = new Map();
      if (text) announce(text);
    }, 500);
  }, [announce, nameOf, steps]);
  useEffect(
    () => () => {
      clearTimeout(timer.current ?? undefined);
      timer.current = null;
    },
    [],
  );

  const onNodesChange: OnNodesChange<StepFlowNode> = useCallback(
    (changes) => {
      // Positions and sizes stay here; selection belongs to the editor.
      setView((current) => ({ ...current, nodes: changes.applyTo(current.nodes) }));
      const { selection } = editor.getState();
      const next = new Set(selection.nodes);
      let selected = false;
      for (const change of changes) {
        if (change.type !== "select") continue;
        selected = true;
        if (change.selected) next.add(change.id);
        else next.delete(change.id);
      }
      if (selected) editor.select([...next], next.size ? null : selection.edge);
    },
    [editor],
  );

  const onEdgesChange: OnEdgesChange = useCallback(
    (changes) => {
      for (const change of changes) {
        if (change.type !== "select") continue;
        const { workflow, selection } = editor.getState();
        const found = workflow.edges.map(edgeRef).find((e) => edgeId(e) === change.id);
        if (change.selected && found) editor.select([], found);
        else if (!change.selected && selection.edge) editor.select(selection.nodes);
      }
    },
    [editor],
  );

  const commitDrag = useCallback(
    (_: unknown, ...rest: (StepFlowNode | StepFlowNode[])[]) => {
      const moved = rest.at(-1) as StepFlowNode[];
      editor.moveNodes(new Map(moved.map((n) => [n.id, snap(n.position)])));
    },
    [editor],
  );

  // Every React Flow handler is stable: a new one would render all 200 steps
  // again on each frame of a drag.
  const openNode = useCallback((_: unknown, node: StepFlowNode) => onOpenInspector?.(node.id), [onOpenInspector]);
  const nodeMenu = useCallback(
    (event: React.MouseEvent<Element>, node: StepFlowNode) => {
      event.preventDefault();
      actions.openMenu(node.id);
    },
    [actions],
  );
  const clearSelection = useCallback(() => editor.select([]), [editor]);
  const onConnect = useCallback<OnConnect>((c) => link(toEdge(c)), [link]);
  const isValidConnection = useCallback((c: Connection | StepFlowEdge) => editor.canConnect(toEdge(c)).ok, [editor]);

  const connectEnd = useCallback((event: MouseEvent | TouchEvent, end: FinalConnectionState) => {
    const { fromNode, fromHandle, toNode, to, isValid } = end;
    if (readOnly || isValid || !fromNode || !fromHandle) return;
    const forward = fromHandle.type === "source";
    const port = fromHandle.id ?? "main";
    // A touch ends on the element it started on, so look under the finger.
    const point = "changedTouches" in event ? event.changedTouches[0]! : event;
    // React Flow only reports a step near one of its ports; the body counts too.
    const under = toNode ? { node: toNode.id } : dropTarget(document.elementFromPoint(point.clientX, point.clientY));
    if (under === "canvas") {
      if (!to) return;
      const position = snap({ x: forward ? to.x : to.x - 200, y: to.y - 34 });
      openAdd(
        forward ? { position, from: { node: fromNode.id, output: port } } : { position, to: { node: fromNode.id, input: port } },
        fromNode.id,
      );
    } else if (under && (toNode || under.node !== fromNode.id)) {
      // Use the port dropped on, else the step's first.
      const { workflow, catalog } = editor.getState();
      const other = workflow.nodes.find((n) => n.id === under.node)!;
      const ports = forward ? inputsOf(other, catalog) : outputsOf(other);
      const otherPort = end.toHandle?.id ?? ports[0] ?? "main";
      link(
        forward
          ? { from: fromNode.id, output: port, to: other.id, input: otherPort }
          : { from: other.id, output: otherPort, to: fromNode.id, input: port },
      );
    }
  }, [editor, link, openAdd, readOnly]);

  // What the add menu may offer depends on what the step must connect to.
  const addGroups = (options: AddOptions) => (search: string): PickGroup[] =>
    searchSteps(
      state.catalog.filter((d) => {
        const takesInput = d.inputs.length > 0;
        const givesOutput = d.type !== "logic.stop";
        return (!(options.from || options.edge) || takesInput) && (!(options.to || options.edge) || givesOutput);
      }),
      search,
    ).map(({ heading, steps }) => ({
      heading,
      items: steps.map((d) => ({ id: d.type, label: d.name, hint: d.description, icon: stepIcon(d.icon) })),
    }));

  // Every connection the step could make, so none can end in a refusal.
  const connectTargets = (from: string) => {
    const source = workflow.nodes.find((n) => n.id === from);
    if (!source) return [];
    return outputsOf(source).flatMap((output) =>
      workflow.nodes.flatMap((target) =>
        inputsOf(target, state.catalog).flatMap((input) => {
          const edge = { from, output, to: target.id, input };
          if (!editor.canConnect(edge).ok) return [];
          const label = [target.name, portLabel(input) && `input ${portLabel(input)}`].filter(Boolean).join(", ");
          return [{ edge, label, hint: portLabel(output) && `from ${portLabel(output)}` }];
        }),
      ),
    );
  };
  const connectGroups = (from: string) => (search: string): PickGroup[] => {
    const found = connectTargets(from)
      .filter(({ label, hint }) => `${label} ${hint ?? ""}`.toLowerCase().includes(search.trim().toLowerCase()))
      .map(({ edge, label, hint }) => ({ id: JSON.stringify(edge), label, hint }));
    return found.length ? [{ heading: "Steps", items: found }] : [];
  };

  const menuNode = menu && workflow.nodes.find((n) => n.id === menu.id);
  const tools: Tool[] = [
    ...(readOnly ? [] : [{ name: "Add step", icon: TOOL_ICONS.add, run: () => openAdd() }]),
    { name: "Zoom out", icon: TOOL_ICONS.zoomOut, run: () => void flow.zoomOut() },
    { name: "Zoom in", icon: TOOL_ICONS.zoomIn, run: () => void flow.zoomIn() },
    { name: "Fit to screen", icon: TOOL_ICONS.fit, run: () => void flow.fitView(FIT) },
    ...(readOnly
      ? []
      : [
          { name: "Undo", icon: TOOL_ICONS.undo, run: () => history("undo"), disabled: !state.canUndo },
          { name: "Redo", icon: TOOL_ICONS.redo, run: () => history("redo"), disabled: !state.canRedo },
          {
            name: "Tidy up",
            icon: TOOL_ICONS.tidy,
            run: () => {
              editor.tidy();
              done("Tidied up.");
              requestAnimationFrame(() => void flow.fitView(FIT));
            },
          },
        ]),
    { name: "Minimap", icon: TOOL_ICONS.minimap, run: () => setMinimap(!minimap), pressed: minimap },
  ];

  return (
    <CanvasContext.Provider value={context}>
      <div
        ref={root}
        role="region"
        aria-label="Workflow canvas"
        tabIndex={-1}
        className="ip-canvas relative size-full outline-hidden"
        onPointerDownCapture={() => {
          pointer.current = true;
          marking.current = false;
        }}
        onPointerUpCapture={() => (pointer.current = false)}
        onKeyDownCapture={() => (pointer.current = false)}
        onFocus={(event) => {
          const el = event.target instanceof Element ? event.target : null;
          const id = el?.classList.contains("react-flow__node") ? el.getAttribute("data-id") : null;
          if (!id || pointer.current) return;
          reveal(id);
          if (!marking.current && !editor.getState().selection.nodes.includes(id)) editor.select([id]);
        }}
      >
        <ReactFlow
          nodes={view.nodes}
          edges={view.edges}
          nodeTypes={nodeTypes}
          edgeTypes={edgeTypes}
          onNodesChange={onNodesChange}
          onEdgesChange={onEdgesChange}
          onNodeDragStop={commitDrag}
          onSelectionDragStop={commitDrag}
          onNodeDoubleClick={openNode}
          onNodeContextMenu={nodeMenu}
          onPaneClick={clearSelection}
          onConnect={onConnect}
          isValidConnection={isValidConnection}
          onConnectEnd={connectEnd}
          nodesDraggable={!readOnly}
          nodesConnectable={!readOnly}
          edgesReconnectable={false}
          connectionRadius={24}
          snapToGrid
          snapGrid={SNAP}
          minZoom={0.1}
          maxZoom={2}
          fitView
          fitViewOptions={FIT}
          // Keys are handled here, so that every change goes through the editor.
          disableKeyboardA11y
          deleteKeyCode={null}
          zoomOnDoubleClick={false}
        >
          <Background variant={BackgroundVariant.Dots} gap={GRID} size={1.5} />
          <Panel position="bottom-left">
            <Toolbar tools={tools} />
          </Panel>
          {minimap && <MiniMap pannable zoomable ariaLabel="Minimap" className="mb-6! rounded-md border" />}
          {refusal && (
            <Panel position="top-center">
              <div className="flex max-w-md items-start gap-2 rounded-lg border border-failed bg-card p-2 pl-3 text-sm shadow-(--shadow-overlay)">
                <span className="py-1">{refusal}</span>
                <Button variant="ghost" size="icon-sm" aria-label="Dismiss" onClick={() => setRefusal(null)}>
                  <XIcon aria-hidden />
                </Button>
              </div>
            </Panel>
          )}
        </ReactFlow>

        <div aria-live="polite" className="sr-only">
          {/* A new element each time, so a repeated message is read again. */}
          <span key={message.n}>{message.text}</span>
        </div>

        <DropdownMenu modal={false} open={!!menuNode} onOpenChange={(open) => !open && setMenu(null)}>
          <DropdownMenuTrigger asChild>
            <span aria-hidden tabIndex={-1} className="absolute size-0" style={{ left: menu?.x, top: menu?.y }} />
          </DropdownMenuTrigger>
          {menuNode && (
            <DropdownMenuContent
              aria-label={`Actions for ${menuNode.name}`}
              aria-labelledby={undefined}
              className="w-64"
              onCloseAutoFocus={(event) => {
                event.preventDefault();
                // Whatever the item focused, such as a dialog or a new step, keeps it.
                const active = document.activeElement;
                const lost = !active || active === document.body || !!active.closest("[role=menu]");
                if (lost && !focusNext.current) focusStep(menuNode.id);
              }}
            >
              {onOpenInspector && (
                <DropdownMenuItem onSelect={() => onOpenInspector(menuNode.id)}>Open settings</DropdownMenuItem>
              )}
              {!readOnly && (
                <>
                  <DropdownMenuItem onSelect={() => setPicking({ kind: "connect", from: menuNode.id })}>
                    Connect to…
                  </DropdownMenuItem>
                  {outputsOf(menuNode).length > 0 && (
                    <DropdownMenuItem onSelect={() => openAdd({ from: { node: menuNode.id } }, menuNode.id)}>
                      Add step after
                    </DropdownMenuItem>
                  )}
                  {workflow.edges
                    .map(edgeRef)
                    .filter((e) => e.from === menuNode.id)
                    .flatMap((e) => {
                      const branch = portLabel(e.output);
                      const target = `${nameOf(e.to)}${branch ? ` (${branch})` : ""}`;
                      const id = JSON.stringify(e);
                      return [
                        <DropdownMenuItem key={`insert ${id}`} onSelect={() => openAdd({ edge: e }, menuNode.id)}>
                          Insert step before {target}
                        </DropdownMenuItem>,
                        <DropdownMenuItem key={`remove ${id}`} onSelect={() => remove([], e)}>
                          Disconnect from {target}
                        </DropdownMenuItem>,
                      ];
                    })}
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onSelect={() => actions.rename(menuNode.id)}>Rename</DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => duplicate(selection.nodes)}>Duplicate</DropdownMenuItem>
                  <DropdownMenuItem onSelect={() => toggle(selection.nodes)}>
                    {menuNode.disabled ? "Enable" : "Disable"}
                  </DropdownMenuItem>
                </>
              )}
              <DropdownMenuItem
                onSelect={() => {
                  const text = copyText(selection.nodes);
                  if (!text) return;
                  const blocked = () => refuse("Copying was blocked. Press Ctrl+C instead.");
                  // Browsers leave the clipboard out of plain HTTP pages, such as on a LAN.
                  if (navigator.clipboard) navigator.clipboard.writeText(text).catch(blocked);
                  else blocked();
                }}
              >
                Copy
              </DropdownMenuItem>
              {!readOnly && (
                <DropdownMenuItem variant="destructive" onSelect={() => remove(selection.nodes, null)}>
                  Delete
                </DropdownMenuItem>
              )}
            </DropdownMenuContent>
          )}
        </DropdownMenu>

        <PickDialog
          open={picking?.kind === "add"}
          title="Search steps"
          empty="No matching step."
          groups={picking?.kind === "add" ? addGroups(picking.options) : () => []}
          onPick={(type) => picking?.kind === "add" && add(type, picking.options)}
          onClose={() => {
            if (picking?.kind === "add") focusNext.current = picking.returnTo;
            if (picking?.kind === "add" && !picking.returnTo) root.current?.focus();
            setPicking(null);
          }}
        />
        <PickDialog
          open={picking?.kind === "connect"}
          title={picking?.kind === "connect" ? `Connect ${nameOf(picking.from)} to` : "Connect to"}
          empty="No step can be connected."
          groups={picking?.kind === "connect" ? connectGroups(picking.from) : () => []}
          onPick={(edge) => {
            link(JSON.parse(edge) as EdgeRef);
            if (picking?.kind === "connect") focusNext.current = picking.from;
            setPicking(null);
          }}
          onClose={() => {
            if (picking?.kind === "connect") focusNext.current = picking.from;
            setPicking(null);
          }}
        />
      </div>
    </CanvasContext.Provider>
  );
});
