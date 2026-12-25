import type { VersionSummary, Workflow, WorkflowDetail, WorkflowEdge, WorkflowNode } from "@/lib/api/types";

function isWorkflow(value: unknown): value is Workflow {
  if (!value || typeof value !== "object") return false;
  const record = value as Record<string, unknown>;
  return (
    record.format === 1 &&
    typeof record.name === "string" &&
    Array.isArray(record.nodes) &&
    Array.isArray(record.edges)
  );
}

/**
 * Reads a version's workflow definition. The versions endpoint includes it in
 * the contract; the runtime check keeps a summary payload without one from
 * breaking step comparisons.
 */
export function versionDefinition(version: VersionSummary): Workflow | null {
  const candidate: unknown = (version as VersionSummary & { definition?: unknown }).definition;
  return isWorkflow(candidate) ? candidate : null;
}

export interface DiffStep {
  id: string;
  name: string;
  type: string;
}

export interface ChangedStep extends DiffStep {
  changes: string[];
}

export interface WorkflowDiff {
  added: DiffStep[];
  removed: DiffStep[];
  changed: ChangedStep[];
  connectionsAdded: number;
  connectionsRemoved: number;
  settingsChanged: boolean;
  isEmpty: boolean;
}

const edgeKey = (edge: WorkflowEdge) =>
  `${edge.from}:${edge.output ?? "main"}->${edge.to}:${edge.input ?? "main"}`;

function stableStringify(value: unknown): string {
  if (value === null || typeof value !== "object") return JSON.stringify(value);
  if (Array.isArray(value)) return `[${value.map(stableStringify).join(",")}]`;
  const entries = Object.entries(value as Record<string, unknown>).sort(([a], [b]) => a.localeCompare(b));
  return `{${entries.map(([k, v]) => `${JSON.stringify(k)}:${stableStringify(v)}`).join(",")}}`;
}

function describeNodeChanges(before: WorkflowNode, after: WorkflowNode): string[] {
  const changes: string[] = [];
  if (before.name !== after.name) changes.push(`renamed from "${before.name}"`);
  if (before.type !== after.type || before.type_version !== after.type_version) {
    changes.push("changed step type");
  }
  if (Boolean(before.disabled) !== Boolean(after.disabled)) {
    changes.push(after.disabled ? "disabled" : "enabled");
  }
  if ((before.notes ?? "") !== (after.notes ?? "")) changes.push("updated notes");
  if ((before.on_error ?? "stop") !== (after.on_error ?? "stop")) {
    changes.push("changed error handling");
  }
  if (Boolean(before.always_output) !== Boolean(after.always_output)) {
    changes.push("changed always-output setting");
  }
  const defaultRetry = { max_attempts: 1, delay_ms: 1000, backoff: "fixed" };
  if (stableStringify(before.retry ?? defaultRetry) !== stableStringify(after.retry ?? defaultRetry)) {
    changes.push("changed retry settings");
  }
  if ((before.timeout_ms ?? 60_000) !== (after.timeout_ms ?? 60_000)) {
    changes.push("changed timeout");
  }
  if (stableStringify(before.mock_output ?? null) !== stableStringify(after.mock_output ?? null)) {
    changes.push("changed mock output");
  }

  const beforeParams = before.params ?? {};
  const afterParams = after.params ?? {};
  const paramKeys = new Set([...Object.keys(beforeParams), ...Object.keys(afterParams)]);
  const changedKeys = [...paramKeys].filter(
    (key) => stableStringify(beforeParams[key]) !== stableStringify(afterParams[key]),
  );
  if (changedKeys.length === 1) {
    changes.push(`updated ${changedKeys[0]}`);
  } else if (changedKeys.length > 1) {
    changes.push(`updated ${changedKeys.sort().join(", ")}`);
  }

  return changes;
}

/**
 * Computes a readable summary of added, removed, and changed steps between two
 * workflow definitions. Ignores canvas position changes so the summary stays
 * focused on behavior.
 */
export function summarizeWorkflowDiff(
  before: Workflow | null | undefined,
  after: Workflow,
): WorkflowDiff {
  if (!before) {
    return {
      added: after.nodes.map((n) => ({ id: n.id, name: n.name, type: n.type })),
      removed: [],
      changed: [],
      connectionsAdded: after.edges.length,
      connectionsRemoved: 0,
      settingsChanged: false,
      isEmpty: after.nodes.length === 0 && after.edges.length === 0,
    };
  }

  const beforeNodes = new Map(before.nodes.map((node) => [node.id, node]));
  const afterNodes = new Map(after.nodes.map((node) => [node.id, node]));

  const added: DiffStep[] = [];
  const removed: DiffStep[] = [];
  const changed: ChangedStep[] = [];

  for (const node of after.nodes) {
    const previous = beforeNodes.get(node.id);
    if (!previous) {
      added.push({ id: node.id, name: node.name, type: node.type });
      continue;
    }
    const changes = describeNodeChanges(previous, node);
    if (changes.length > 0) {
      changed.push({ id: node.id, name: node.name, type: node.type, changes });
    }
  }

  for (const node of before.nodes) {
    if (!afterNodes.has(node.id)) {
      removed.push({ id: node.id, name: node.name, type: node.type });
    }
  }

  const beforeEdges = new Set(before.edges.map(edgeKey));
  const afterEdges = new Set(after.edges.map(edgeKey));
  let connectionsAdded = 0;
  let connectionsRemoved = 0;
  for (const key of afterEdges) {
    if (!beforeEdges.has(key)) connectionsAdded += 1;
  }
  for (const key of beforeEdges) {
    if (!afterEdges.has(key)) connectionsRemoved += 1;
  }

  const settingsChanged = stableStringify(before.settings) !== stableStringify(after.settings);
  const isEmpty =
    added.length === 0 &&
    removed.length === 0 &&
    changed.length === 0 &&
    connectionsAdded === 0 &&
    connectionsRemoved === 0 &&
    !settingsChanged;

  return { added, removed, changed, connectionsAdded, connectionsRemoved, settingsChanged, isEmpty };
}

/** One-line summary text suitable for compact UI rows or screen readers. */
export function formatDiffHeadline(diff: WorkflowDiff): string {
  if (diff.isEmpty) return "No step changes";
  const parts: string[] = [];
  if (diff.added.length > 0) parts.push(`${diff.added.length} added`);
  if (diff.removed.length > 0) parts.push(`${diff.removed.length} removed`);
  if (diff.changed.length > 0) parts.push(`${diff.changed.length} changed`);
  if (parts.length === 0) {
    if (diff.connectionsAdded > 0 || diff.connectionsRemoved > 0) {
      parts.push("Connections updated");
    } else if (diff.settingsChanged) {
      parts.push("Settings updated");
    }
  }
  return parts.join(", ");
}

/**
 * Determines whether a workflow's draft has changes that have not been
 * published yet. Uses full definitions when available; otherwise falls back
 * to timestamps and publish state.
 */
export function hasUnpublishedChanges(
  workflow: WorkflowDetail,
  versions: VersionSummary[],
): boolean {
  if (!workflow.published_version_id) {
    return workflow.draft.nodes.length > 0 || workflow.draft.edges.length > 0;
  }
  const published = versions.find((v) => v.id === workflow.published_version_id);
  if (!published) return true;
  const definition = versionDefinition(published);
  if (definition) {
    return !summarizeWorkflowDiff(definition, workflow.draft).isEmpty;
  }
  const updatedMs = Date.parse(workflow.updated_at);
  const publishedMs = Date.parse(published.created_at);
  if (Number.isFinite(updatedMs) && Number.isFinite(publishedMs)) {
    return updatedMs > publishedMs;
  }
  return workflow.revision > 1;
}

/** Formats an ISO timestamp as a short relative phrase like "5 min ago". */
export function formatRelativeTime(timestamp: string, now: number = Date.now()): string {
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return "Unknown";
  const diffSeconds = Math.round((now - time) / 1000);
  if (diffSeconds < 45) return "Just now";
  const diffMinutes = Math.round(diffSeconds / 60);
  if (diffMinutes < 60) return `${diffMinutes} min ago`;
  const diffHours = Math.round(diffMinutes / 60);
  if (diffHours < 24) return `${diffHours} hr ago`;
  const diffDays = Math.round(diffHours / 24);
  if (diffDays < 30) return `${diffDays} d ago`;
  return new Date(time).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
}

/** Formats an ISO timestamp for full date/time display. */
export function formatDateTime(timestamp: string): string {
  const time = Date.parse(timestamp);
  if (!Number.isFinite(time)) return timestamp;
  return new Date(time).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}
