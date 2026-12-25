/** Which steps run before a given step in the workflow graph. */
import type { Workflow, WorkflowNode } from "@/lib/api";

type Graph = Pick<Workflow, "nodes" | "edges">;

/**
 * The steps that can have finished before `nodeId`: its transitive predecessors.
 * Parallel branches and later steps are left out, so suggestions never offer data
 * that may not exist yet. The result follows the graph's topological order.
 */
export function earlierSteps(workflow: Graph, nodeId: string): WorkflowNode[] {
  const nodes = workflow.nodes;
  const byId = new Map(nodes.map((node) => [node.id, node]));
  const incoming = new Map<string, string[]>();
  const outgoing = new Map<string, string[]>();
  for (const node of nodes) {
    incoming.set(node.id, []);
    outgoing.set(node.id, []);
  }
  for (const edge of workflow.edges) {
    if (!byId.has(edge.from) || !byId.has(edge.to) || edge.from === edge.to) continue;
    outgoing.get(edge.from)!.push(edge.to);
    incoming.get(edge.to)!.push(edge.from);
  }

  const ancestors = new Set<string>();
  const pending = [...(incoming.get(nodeId) ?? [])];
  while (pending.length) {
    const id = pending.pop()!;
    if (id === nodeId || ancestors.has(id)) continue;
    ancestors.add(id);
    pending.push(...(incoming.get(id) ?? []));
  }
  if (!ancestors.size) return [];

  // Kahn's algorithm, starting in definition order for a stable result.
  const indegree = new Map<string, number>();
  for (const node of nodes) indegree.set(node.id, 0);
  for (const edge of workflow.edges) {
    if (!byId.has(edge.from) || !byId.has(edge.to) || edge.from === edge.to) continue;
    indegree.set(edge.to, (indegree.get(edge.to) ?? 0) + 1);
  }
  const queue = nodes.filter((node) => (indegree.get(node.id) ?? 0) === 0).map((node) => node.id);
  const order: string[] = [];
  for (let head = 0; head < queue.length; head++) {
    const id = queue[head]!;
    order.push(id);
    for (const next of outgoing.get(id) ?? []) {
      const left = (indegree.get(next) ?? 0) - 1;
      indegree.set(next, left);
      if (left === 0) queue.push(next);
    }
  }
  const seen = new Set(order);
  // A malformed draft can have a cycle; still offer its ancestors in definition order.
  for (const node of nodes) if (!seen.has(node.id)) order.push(node.id);

  return order.map((id) => byId.get(id)!).filter((node) => ancestors.has(node.id));
}
