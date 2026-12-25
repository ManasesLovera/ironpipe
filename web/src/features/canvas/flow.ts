import type { Status } from "@/components/ui/status-label";
import {
  edgeId,
  edgeRef,
  inputsOf,
  needsSetup,
  NODE_WIDTH,
  nodeHeight,
  outputsOf,
  portLabel,
  type EditorState,
  findDescriptor,
} from "@/features/editor-state";
import type { StepSummary } from "@/lib/api/types";

import type { StepEdgeData, StepFlowEdge } from "./StepEdge";
import type { StepData, StepFlowNode } from "./StepNode";

export type RunStepView = Pick<StepSummary, "node_id" | "status" | "item_counts">;

const WORDS: Partial<Record<Status, string>> = { not_run: "Not run", needs_setup: "Needs setup", disabled: "Skipped" };

const sameData = (a: StepData, b: StepData) =>
  (Object.keys(b) as (keyof StepData)[]).every((key) => {
    const x = a[key];
    const y = b[key];
    return Array.isArray(x) && Array.isArray(y) ? x.join("\n") === y.join("\n") : x === y;
  });

/**
 * The canvas's nodes, in workflow order so Tab follows it. A node that did not
 * change keeps its object, so React Flow does not render it again.
 */
export function toFlowNodes(
  { workflow, catalog, selection, problems }: EditorState,
  steps: readonly RunStepView[],
  editing: string | null,
  previous: readonly StepFlowNode[],
): StepFlowNode[] {
  const before = new Map(previous.map((n) => [n.id, n]));
  const run = new Map(steps.map((s) => [s.node_id, s.status]));
  const selected = new Set(selection.nodes);
  const wired = new Map<string, Set<string>>();
  const waiting = new Map<string, number>();
  const next = new Map<string, string[]>();
  for (const edge of workflow.edges) {
    const { from, output, to } = edgeRef(edge);
    wired.set(from, (wired.get(from) ?? new Set()).add(output));
    next.set(from, [...(next.get(from) ?? []), to]);
    waiting.set(to, (waiting.get(to) ?? 0) + 1);
  }

  // Sources first, top to bottom; steps caught in a loop keep their place at the end.
  const byId = new Map(workflow.nodes.map((n) => [n.id, n]));
  const order = workflow.nodes
    .filter((n) => !waiting.get(n.id))
    .sort((a, b) => a.position.y - b.position.y || a.position.x - b.position.x);
  for (const node of order) {
    for (const to of next.get(node.id) ?? []) {
      waiting.set(to, waiting.get(to)! - 1);
      const target = byId.get(to);
      if (waiting.get(to) === 0 && target) order.push(target);
    }
  }
  const ordered = new Set(order);
  order.push(...workflow.nodes.filter((n) => !ordered.has(n)));

  return order.map((node) => {
    const descriptor = findDescriptor(catalog, node);
    const status: Status =
      run.get(node.id) ?? (node.disabled ? "disabled" : needsSetup(problems, node.id) ? "needs_setup" : "not_run");
    const data: StepData = {
      name: node.name,
      icon: descriptor?.icon,
      trigger: node.type.startsWith("trigger."),
      status,
      disabled: !!node.disabled,
      problems: problems.errors
        .filter((i) => i.node_id === node.id)
        .map((i) => i.message)
        .join(" "),
      height: nodeHeight(node),
      inputs: inputsOf(node, catalog),
      // Connections to outputs the step no longer has stay visible, to be fixed.
      outputs: [...new Set([...outputsOf(node), ...(wired.get(node.id) ?? [])])],
      wired: [...(wired.get(node.id) ?? [])],
      editing: editing === node.id,
    };
    const old = before.get(node.id);
    const position = old?.dragging ? old.position : node.position;
    const isSelected = selected.has(node.id);
    if (
      old &&
      old.selected === isSelected &&
      old.position.x === position.x &&
      old.position.y === position.y &&
      sameData(old.data, data)
    ) {
      return old;
    }
    const word = WORDS[status] ?? status.charAt(0).toUpperCase() + status.slice(1);
    return {
      ...old,
      id: node.id,
      type: "step",
      position,
      selected: isSelected,
      data,
      initialWidth: NODE_WIDTH,
      initialHeight: data.height,
      ariaRole: "group",
      ariaLabel: [node.name, `${descriptor?.name ?? node.type} step`, word, node.disabled ? "disabled" : "", data.problems]
        .filter(Boolean)
        .join(", "),
      domAttributes: { "aria-roledescription": "step", "aria-keyshortcuts": "Shift+F10" },
    };
  });
}

export function toFlowEdges({ workflow, selection }: EditorState, steps: readonly RunStepView[]): StepFlowEdge[] {
  const names = new Map(workflow.nodes.map((n) => [n.id, n.name]));
  const counts = new Map(steps.map((s) => [s.node_id, s.item_counts]));
  const chosen = selection.edge && edgeId(selection.edge);
  return workflow.edges
    .filter((e) => names.has(e.from) && names.has(e.to))
    .map((e) => {
      const edge = edgeRef(e);
      const id = edgeId(edge);
      const data: StepEdgeData = {
        edge,
        label: portLabel(edge.output),
        count: counts.get(edge.from)?.[edge.output],
        names: `${names.get(edge.from)} and ${names.get(edge.to)}`,
      };
      return {
        id,
        type: "step",
        source: edge.from,
        sourceHandle: edge.output,
        target: edge.to,
        targetHandle: edge.input,
        selected: id === chosen,
        focusable: false,
        data,
      };
    });
}
