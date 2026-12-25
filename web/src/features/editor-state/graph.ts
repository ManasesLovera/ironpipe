import type { NodeDescriptor, Workflow, WorkflowEdge, WorkflowNode } from "@/lib/api/types";

/** An edge with its ports spelled out. */
export interface EdgeRef {
  from: string;
  output: string;
  to: string;
  input: string;
}

export type ConnectionCheck = { ok: true } | { ok: false; reason: string };

export const NODE_WIDTH = 200;
export const GRID = 20;
/** Default gaps between steps, from DESIGN.md. */
export const GAP_X = 60;
export const GAP_Y = 40;

export const edgeRef = (edge: WorkflowEdge): EdgeRef => ({
  from: edge.from,
  output: edge.output ?? "main",
  to: edge.to,
  input: edge.input ?? "main",
});

export const edgeId = (edge: WorkflowEdge) => {
  const { from, output, to, input } = edgeRef(edge);
  return JSON.stringify([from, output, to, input]);
};

export const findDescriptor = (catalog: readonly NodeDescriptor[], node: Pick<WorkflowNode, "type" | "type_version">) =>
  catalog.find((d) => d.type === node.type && d.version === node.type_version);

export function inputsOf(node: WorkflowNode, catalog: readonly NodeDescriptor[]): string[] {
  return findDescriptor(catalog, node)?.inputs ?? (node.type.startsWith("trigger.") ? [] : ["main"]);
}

/**
 * Output names. The API's descriptors do not list them, so this mirrors the
 * "Step types" table of ARCHITECTURE.md and the Switch step's naming rules.
 */
export function outputsOf(node: WorkflowNode): string[] {
  const outputs = baseOutputs(node);
  return node.on_error === "error_output" ? [...outputs, "error"] : outputs;
}

function baseOutputs(node: WorkflowNode): string[] {
  switch (node.type) {
    case "logic.if":
      return ["true", "false"];
    case "logic.switch": {
      const rules = Array.isArray(node.params.rules) ? node.params.rules : [];
      const names = rules.flatMap((rule) => {
        const name = rule && typeof rule === "object" && !Array.isArray(rule) ? rule.name : null;
        const trimmed = typeof name === "string" ? name.trim() : "";
        return trimmed && !/\{\{|\}\}/.test(trimmed) && trimmed !== "fallback" && trimmed !== "error" ? [trimmed] : [];
      });
      return [...new Set(names), "fallback"];
    }
    case "logic.stop":
      return [];
    case "logic.approval":
      return ["approved", "rejected", "timeout"];
    case "logic.wait":
      return ["main", "timeout"];
    default:
      return ["main"];
  }
}

/** The label of a branch; plain `main` outputs have none. */
export function portLabel(port: string): string | undefined {
  const labels: Record<string, string> = { main: "", true: "yes", false: "no", input_a: "A", input_b: "B" };
  return (Object.hasOwn(labels, port) ? labels[port] : port) || undefined;
}

/** Height of a step's card: tall enough to keep its ports apart. */
export function nodeHeight(node: WorkflowNode): number {
  const ports = outputsOf(node).length;
  return ports < 3 ? 68 : Math.ceil((ports * 24 + 16) / GRID) * GRID;
}

/** The steps from `start` to `goal`, or null. */
function path(edges: readonly WorkflowEdge[], start: string, goal: string): string[] | null {
  const next = new Map<string, string[]>();
  for (const edge of edges) next.set(edge.from, [...(next.get(edge.from) ?? []), edge.to]);
  const cameFrom = new Map<string, string | null>([[start, null]]);
  const queue = [start];
  for (const id of queue) {
    if (id === goal) {
      const steps: string[] = [];
      for (let at: string | null = id; at !== null; at = cameFrom.get(at) ?? null) steps.unshift(at);
      return steps;
    }
    for (const to of next.get(id) ?? []) {
      if (!cameFrom.has(to)) {
        cameFrom.set(to, id);
        queue.push(to);
      }
    }
  }
  return null;
}

/** Whether a new connection is allowed, and if not, why. */
export function checkConnection(
  workflow: Workflow,
  catalog: readonly NodeDescriptor[],
  edge: EdgeRef,
): ConnectionCheck {
  const no = (reason: string): ConnectionCheck => ({ ok: false, reason });
  const from = workflow.nodes.find((n) => n.id === edge.from);
  const to = workflow.nodes.find((n) => n.id === edge.to);
  if (!from || !to) return no("That step no longer exists.");
  if (from === to) return no("A step cannot connect to itself.");
  const inputs = inputsOf(to, catalog);
  if (inputs.length === 0) return no(`${to.name} is a trigger. It starts the workflow, so nothing can connect into it.`);
  if (!outputsOf(from).includes(edge.output)) return no(`${from.name} has no output "${edge.output}".`);
  if (!inputs.includes(edge.input)) return no(`${to.name} has no input "${edge.input}".`);
  const id = edgeId(edge);
  if (workflow.edges.some((e) => edgeId(e) === id)) return no("These steps are already connected this way.");
  const loop = path(workflow.edges, edge.to, edge.from);
  if (loop) {
    const names = [edge.from, ...loop].map((step) => workflow.nodes.find((n) => n.id === step)?.name ?? step);
    return no(`This would create a loop: ${names.join(" → ")}. Workflows cannot loop.`);
  }
  return { ok: true };
}
