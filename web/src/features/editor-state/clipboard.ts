import type { Json, Workflow, WorkflowEdge, WorkflowNode } from "@/lib/api/types";

import { edgeRef } from "./graph";

const KIND = "ironpipe/steps";

export interface StepsClip {
  nodes: WorkflowNode[];
  edges: WorkflowEdge[];
}

export type ClipResult = { ok: true; clip: StepsClip } | { ok: false; reason: string | null };

/** The chosen steps, and the connections among them, as JSON. */
export function copySteps(workflow: Workflow, ids: readonly string[]): string {
  const chosen = new Set(ids);
  return JSON.stringify(
    {
      kind: KIND,
      nodes: workflow.nodes.filter((n) => chosen.has(n.id)),
      edges: workflow.edges.filter((e) => chosen.has(e.from) && chosen.has(e.to)),
    },
    null,
    2,
  );
}

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

// The server rejects unknown fields, so only these are taken over, with these types.
const OPTIONAL: Record<string, (value: unknown) => boolean> = {
  disabled: (v) => typeof v === "boolean",
  notes: (v) => typeof v === "string",
  on_error: (v) => v === "stop" || v === "continue" || v === "error_output",
  always_output: (v) => typeof v === "boolean",
  retry: (v) =>
    isObject(v) &&
    typeof v.max_attempts === "number" &&
    typeof v.delay_ms === "number" &&
    (v.backoff === "fixed" || v.backoff === "exponential"),
  timeout_ms: (v) => typeof v === "number",
  mock_output: (v) => v === null || (Array.isArray(v) && v.every((item) => isObject(item) && isObject(item.json))),
};

function readNode(value: unknown): WorkflowNode | null {
  if (!isObject(value)) return null;
  const { id, type, type_version, name, position, params } = value;
  if (
    typeof id !== "string" ||
    typeof type !== "string" ||
    typeof type_version !== "number" ||
    typeof name !== "string" ||
    !isObject(position) ||
    !Number.isFinite(position.x) ||
    !Number.isFinite(position.y) ||
    !isObject(params)
  ) {
    return null;
  }
  const node: Record<string, unknown> = {
    id,
    type,
    type_version,
    name,
    position: { x: position.x, y: position.y },
    params: params as Record<string, Json>,
  };
  for (const [key, valid] of Object.entries(OPTIONAL)) {
    if (value[key] === undefined) continue;
    if (!valid(value[key])) return null;
    node[key] = value[key];
  }
  return node as unknown as WorkflowNode;
}

/** Reads clipboard text. A null reason means the text is not steps at all. */
export function readSteps(text: string): ClipResult {
  let data: unknown;
  try {
    data = JSON.parse(text);
  } catch {
    return { ok: false, reason: null };
  }
  if (!isObject(data) || data.kind !== KIND) return { ok: false, reason: null };
  const damaged: ClipResult = { ok: false, reason: "The copied steps are damaged. Copy them again." };
  if (!Array.isArray(data.nodes) || !Array.isArray(data.edges)) return damaged;
  const nodes = data.nodes.map(readNode);
  const edges = data.edges.map((e) =>
    isObject(e) &&
    typeof e.from === "string" &&
    typeof e.to === "string" &&
    [e.output, e.input].every((port) => port === undefined || typeof port === "string")
      ? edgeRef(e as unknown as WorkflowEdge)
      : null,
  );
  if (nodes.length === 0 || nodes.includes(null) || edges.includes(null)) return damaged;
  if (new Set(nodes.map((n) => n!.id)).size !== nodes.length) return damaged;
  return { ok: true, clip: { nodes: nodes as WorkflowNode[], edges: edges as WorkflowEdge[] } };
}
