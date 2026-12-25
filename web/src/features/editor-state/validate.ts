import type { Issue, Json, NodeDescriptor, ParamField, ValidationReport, Workflow } from "@/lib/api/types";

import { findDescriptor, inputsOf, outputsOf, edgeRef, edgeId } from "./graph";

const isBlank = (value: Json) =>
  value === null || (typeof value === "string" && !value.trim()) || (Array.isArray(value) && value.length === 0);

function checkRequired(fields: ParamField[], params: Record<string, Json>, path: string, id: string, errors: Issue[]) {
  for (const field of fields) {
    const condition = field.show_when;
    if (condition) {
      const other = params[condition.key] ?? fields.find((f) => f.key === condition.key)?.default ?? null;
      if (!condition.equals.some((v) => JSON.stringify(v) === JSON.stringify(other))) continue;
    }
    const value = params[field.key] === undefined ? field.default : params[field.key]!;
    if (field.required && isBlank(value)) {
      errors.push({ path: `${path}.${field.key}`, node_id: id, message: `Enter a value for ${field.label}.` });
    }
    if (field.kind.type === "list" && Array.isArray(value)) {
      const inner = field.kind.value;
      value.forEach((entry, i) => {
        if (entry && typeof entry === "object" && !Array.isArray(entry)) {
          checkRequired(inner, entry, `${path}.${field.key}[${i}]`, id, errors);
        }
      });
    }
  }
}

/**
 * The checks the editor can make without the server, in the server's shape and
 * wording (`crates/core/src/validate.rs`). An empty catalog means it has not
 * loaded yet, so types and parameters are not checked.
 */
export function validateWorkflow(workflow: Workflow, catalog: readonly NodeDescriptor[]): ValidationReport {
  const errors: Issue[] = [];
  const warnings: Issue[] = [];
  const byId = new Map(workflow.nodes.map((n) => [n.id, n]));
  const triggers: string[] = [];

  workflow.nodes.forEach((node, i) => {
    if (node.type.startsWith("trigger.")) triggers.push(node.id);
    if (catalog.length === 0) return;
    const descriptor = findDescriptor(catalog, node);
    if (!descriptor) {
      errors.push({
        path: `nodes[${i}].type`,
        node_id: node.id,
        message: `Unknown step type "${node.type}" version ${node.type_version}.`,
      });
    } else {
      checkRequired(descriptor.params, node.params, `nodes[${i}].params`, node.id, errors);
    }
  });

  const next = new Map<string, string[]>();
  const waiting = new Map<string, number>();
  const seen = new Set<string>();
  workflow.edges.forEach((edge, i) => {
    const { from, output, to, input } = edgeRef(edge);
    const source = byId.get(from);
    const target = byId.get(to);
    const add = (part: string, node_id: string | null, message: string) =>
      errors.push({ path: `edges[${i}]${part}`, node_id, message });
    if (seen.has(edgeId(edge))) return add("", null, "This connection appears twice.");
    seen.add(edgeId(edge));
    if (!source || !target) return add("", null, "A connection points to a step that does not exist.");
    if (!outputsOf(source).includes(output)) add(".output", from, `The step has no output "${output}".`);
    const inputs = inputsOf(target, catalog);
    if (target.type.startsWith("trigger.")) add(".to", to, "A trigger cannot have incoming connections.");
    else if (!inputs.includes(input)) add(".input", to, `The step has no input "${input}".`);
    next.set(from, [...(next.get(from) ?? []), to]);
    waiting.set(to, (waiting.get(to) ?? 0) + 1);
  });

  // Peel off steps with no predecessor left; anything that stays is in or after a loop.
  const free = workflow.nodes.filter((n) => !waiting.get(n.id)).map((n) => n.id);
  for (const id of free) {
    for (const to of next.get(id) ?? []) {
      waiting.set(to, waiting.get(to)! - 1);
      if (waiting.get(to) === 0) free.push(to);
    }
  }
  const stuck = [...waiting].filter(([, count]) => count > 0).map(([id]) => id);
  if (stuck.length > 0) {
    errors.push({
      path: "edges",
      node_id: stuck[0]!,
      message: `The connections form a loop through: ${stuck.join(", ")}. Remove one of them.`,
    });
  }

  if (triggers.length === 0) errors.push({ path: "nodes", node_id: null, message: "Add a trigger to start the workflow." });
  const reached = new Set(triggers);
  for (const id of reached) for (const to of next.get(id) ?? []) reached.add(to);
  workflow.nodes.forEach((node, i) => {
    if (!reached.has(node.id)) {
      warnings.push({ path: `nodes[${i}]`, node_id: node.id, message: "No trigger reaches this step, so it never runs." });
    }
  });
  return { errors, warnings };
}

/** Whether a step's own settings are incomplete. */
export const needsSetup = (report: ValidationReport, nodeId: string) =>
  report.errors.some((issue) => issue.node_id === nodeId && /^nodes\[\d+\]\.(params|type)/.test(issue.path));
