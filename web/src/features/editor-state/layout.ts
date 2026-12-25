import dagre from "@dagrejs/dagre";

import type { Workflow, WorkflowNode } from "@/lib/api/types";

import { GAP_X, GAP_Y, GRID, NODE_WIDTH, nodeHeight } from "./graph";

export type Position = WorkflowNode["position"];

export const snap = ({ x, y }: Position): Position => ({
  x: Math.round(x / GRID) * GRID || 0,
  y: Math.round(y / GRID) * GRID || 0,
});

/** Whether a card of this height at `at` would overlap one of the steps. */
export const covers = (nodes: readonly WorkflowNode[], at: Position, height = 68) =>
  nodes.some(
    (n) => Math.abs(n.position.x - at.x) < NODE_WIDTH && at.y < n.position.y + nodeHeight(n) && n.position.y < at.y + height,
  );

/** The first spot at or below `wanted` that no step covers. */
export function freePosition(workflow: Workflow, wanted: Position): Position {
  const at = snap(wanted);
  while (covers(workflow.nodes, at)) at.y += GRID;
  return at;
}

/** Left-to-right layout that keeps the workflow's top left corner in place. */
export function tidyPositions(workflow: Workflow): Map<string, Position> {
  if (workflow.nodes.length === 0) return new Map();
  const graph = new dagre.graphlib.Graph();
  graph.setGraph({ rankdir: "LR", nodesep: GAP_Y, ranksep: GAP_X });
  graph.setDefaultEdgeLabel(() => ({}));
  for (const node of workflow.nodes) graph.setNode(node.id, { width: NODE_WIDTH, height: nodeHeight(node) });
  for (const edge of workflow.edges) {
    if (graph.hasNode(edge.from) && graph.hasNode(edge.to)) graph.setEdge(edge.from, edge.to);
  }
  dagre.layout(graph);
  const corners = workflow.nodes.map((node) => {
    const { x, y } = graph.node(node.id);
    return { id: node.id, x: x - NODE_WIDTH / 2, y: y - nodeHeight(node) / 2 };
  });
  const left = Math.min(...corners.map((c) => c.x));
  const top = Math.min(...corners.map((c) => c.y));
  const origin = snap({
    x: Math.min(...workflow.nodes.map((n) => n.position.x)),
    y: Math.min(...workflow.nodes.map((n) => n.position.y)),
  });
  return new Map(corners.map((c) => [c.id, snap({ x: origin.x + c.x - left, y: origin.y + c.y - top })]));
}
