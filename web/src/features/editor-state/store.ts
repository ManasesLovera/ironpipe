import type { NodeDescriptor, ValidationReport, Workflow, WorkflowNode } from "@/lib/api/types";
import { createStore } from "@/lib/store";

import { copySteps, readSteps, type StepsClip } from "./clipboard";
import {
  checkConnection,
  edgeId,
  edgeRef,
  GAP_X,
  GRID,
  nodeHeight,
  inputsOf,
  NODE_WIDTH,
  outputsOf,
  type ConnectionCheck,
  type EdgeRef,
} from "./graph";
import { freshId, rewriteReferences } from "./ids";
import { covers, freePosition, snap, tidyPositions, type Position } from "./layout";
import { validateWorkflow } from "./validate";

export interface Selection {
  nodes: readonly string[];
  edge: EdgeRef | null;
}

export interface EditorState {
  workflow: Workflow;
  catalog: readonly NodeDescriptor[];
  selection: Selection;
  /** The workflow differs from the one last loaded or saved. */
  dirty: boolean;
  canUndo: boolean;
  canRedo: boolean;
  problems: ValidationReport;
}

export type AddResult = { ok: true; id: string } | { ok: false; reason: string };
export type PasteResult = { ok: true; ids: string[] } | { ok: false; reason: string | null };

export interface AddOptions {
  position?: Position;
  /** Connect the new step after this one. Without `output`, its first free one. */
  from?: { node: string; output?: string };
  /** Connect the new step before this one. */
  to?: { node: string; input?: string };
  /** Insert the new step into this connection. */
  edge?: EdgeRef;
}

export type NodePatch = Partial<Omit<WorkflowNode, "id" | "type" | "type_version">>;

interface Entry {
  workflow: Workflow;
  selection: Selection;
}

const HISTORY_LIMIT = 200;
const NOTHING: Selection = { nodes: [], edge: null };

const sameSelection = (a: Selection, b: Selection) =>
  a.nodes.length === b.nodes.length &&
  a.nodes.every((id, i) => id === b.nodes[i]) &&
  (a.edge && edgeId(a.edge)) === (b.edge && edgeId(b.edge));

/** Drops steps and connections the workflow no longer has. */
function prune(workflow: Workflow, selection: Selection): Selection {
  const ids = new Set(workflow.nodes.map((n) => n.id));
  const edge = selection.edge && workflow.edges.some((e) => edgeId(e) === edgeId(selection.edge!)) ? selection.edge : null;
  return { nodes: selection.nodes.filter((id) => ids.has(id)), edge };
}

/**
 * The editor's state: the workflow, what is selected, and its history. It knows
 * nothing about the canvas. Every change replaces the objects it touches, so
 * unchanged steps keep their identity.
 */
export function createEditorStore(initial: Workflow, initialCatalog: readonly NodeDescriptor[] = []) {
  let past: Entry[] = [];
  let future: Entry[] = [];
  let saved = initial;
  let server: { workflow: Workflow; report: ValidationReport } | null = null;
  let merging: string | null = null;
  let checked: { workflow: Workflow; catalog: readonly NodeDescriptor[]; report: ValidationReport } | null = null;

  function problemsOf(workflow: Workflow, catalog: readonly NodeDescriptor[]) {
    if (checked?.workflow !== workflow || checked.catalog !== catalog) {
      checked = { workflow, catalog, report: validateWorkflow(workflow, catalog) };
    }
    if (server?.workflow !== workflow) return checked.report;
    const local = checked.report;
    const merge = (mine: ValidationReport["errors"], theirs: ValidationReport["errors"]) => {
      const known = new Set(mine.map((i) => `${i.path} ${i.node_id}`));
      return [...mine, ...theirs.filter((i) => !known.has(`${i.path} ${i.node_id}`))];
    };
    return { errors: merge(local.errors, server.report.errors), warnings: merge(local.warnings, server.report.warnings) };
  }

  function build(workflow: Workflow, catalog: readonly NodeDescriptor[], selection: Selection): EditorState {
    return {
      workflow,
      catalog,
      selection,
      dirty: workflow !== saved,
      canUndo: past.length > 0,
      canRedo: future.length > 0,
      problems: problemsOf(workflow, catalog),
    };
  }

  const store = createStore(build(initial, initialCatalog, NOTHING));

  const publish = (changes: Partial<Pick<EditorState, "workflow" | "catalog" | "selection">> = {}) => {
    const { workflow, catalog, selection } = { ...store.get(), ...changes };
    store.set(build(workflow, catalog, selection));
  };

  /** One undo step. Consecutive changes with the same `merge` key share it. */
  function commit(workflow: Workflow, selection?: Selection, merge: string | null = null) {
    const current = store.get();
    if (workflow === current.workflow) return;
    if (merge === null || merge !== merging) {
      past = [...past.slice(1 - HISTORY_LIMIT), { workflow: current.workflow, selection: current.selection }];
    }
    merging = merge;
    future = [];
    publish({ workflow, selection: prune(workflow, selection ?? current.selection) });
  }

  function travel(from: Entry[], to: Entry[]) {
    const entry = from.pop();
    if (!entry) return false;
    const { workflow, selection } = store.get();
    to.push({ workflow, selection });
    merging = null;
    publish({ workflow: entry.workflow, selection: prune(entry.workflow, entry.selection) });
    return true;
  }

  const state = () => store.get();
  const nodeById = (id: string) => state().workflow.nodes.find((n) => n.id === id);

  /** Replaces the chosen nodes; returns the same workflow if nothing changed. */
  function mapNodes(ids: Iterable<string>, change: (node: WorkflowNode) => WorkflowNode): Workflow {
    const { workflow } = state();
    const chosen = new Set(ids);
    let changed = false;
    const nodes = workflow.nodes.map((node) => {
      if (!chosen.has(node.id)) return node;
      const next = change(node);
      changed ||= next !== node;
      return next;
    });
    return changed ? { ...workflow, nodes } : workflow;
  }

  function moveNodes(positions: ReadonlyMap<string, Position>, merge: string | null = null) {
    commit(
      mapNodes(positions.keys(), (node) => {
        const { x, y } = positions.get(node.id)!;
        return x === node.position.x && y === node.position.y ? node : { ...node, position: { x, y } };
      }),
      undefined,
      merge,
    );
  }

  function canConnect(edge: EdgeRef): ConnectionCheck {
    return checkConnection(state().workflow, state().catalog, edge);
  }

  function connect(edge: EdgeRef): ConnectionCheck {
    const check = canConnect(edge);
    if (check.ok) {
      const { workflow } = state();
      commit({ ...workflow, edges: [...workflow.edges, edge] });
    }
    return check;
  }

  /** `id` and every step after it. */
  function downstream(id: string): Set<string> {
    const found = new Set([id]);
    for (const from of found) for (const e of state().workflow.edges) if (e.from === from) found.add(e.to);
    return found;
  }

  function addNode(type: string, options: AddOptions = {}): AddResult {
    const { workflow, catalog } = state();
    const descriptor = catalog.filter((d) => d.type === type).sort((a, b) => b.version - a.version)[0];
    if (!descriptor) return { ok: false, reason: "That step type is not available." };

    const names = new Set(workflow.nodes.map((n) => n.name));
    let name = descriptor.name;
    for (let n = 2; names.has(name); n++) name = `${descriptor.name} ${n}`;
    const node: WorkflowNode = {
      id: freshId(descriptor.name, new Set(workflow.nodes.map((n) => n.id))),
      type,
      type_version: descriptor.version,
      name,
      position: { x: 0, y: 0 },
      params: Object.fromEntries(
        descriptor.params.filter((f) => f.default !== null).map((f) => [f.key, structuredClone(f.default)]),
      ),
      disabled: false,
      notes: "",
      on_error: "stop",
      always_output: false,
      retry: { max_attempts: 1, delay_ms: 1000, backoff: "fixed" },
      timeout_ms: 60_000,
      mock_output: null,
    };

    let nodes = workflow.nodes;
    let edges = workflow.edges;
    let wanted = options.position;
    const links: EdgeRef[] = [];
    const input = inputsOf(node, catalog)[0];
    const output = outputsOf(node)[0];

    if (options.edge) {
      const old = options.edge;
      const source = nodeById(old.from);
      const target = nodeById(old.to);
      const at = edges.findIndex((e) => edgeId(e) === edgeId(old));
      if (!source || !target || at < 0) return { ok: false, reason: "That connection no longer exists." };
      if (!input || !output) return { ok: false, reason: `${descriptor.name} cannot go between two steps.` };
      // Keep the edge's place in the file, which orders the items a step receives.
      edges = edges.toSpliced(at, 1, { ...old, to: node.id, input }, { from: node.id, output, to: old.to, input: old.input });
      const x = source.position.x + NODE_WIDTH + GAP_X;
      wanted = { x, y: (source.position.y + target.position.y) / 2 };
      const shift = x + NODE_WIDTH + GAP_X - target.position.x;
      if (shift > 0) {
        const after = downstream(target.id);
        nodes = nodes.map((n) => (after.has(n.id) ? { ...n, position: snap({ x: n.position.x + shift, y: n.position.y }) } : n));
      }
    }
    if (options.from) {
      const source = nodeById(options.from.node);
      if (!source) return { ok: false, reason: "That step no longer exists." };
      if (!input) return { ok: false, reason: `${descriptor.name} is a trigger, so nothing can connect into it.` };
      const outputs = outputsOf(source);
      const port =
        options.from.output ?? outputs.find((o) => !edges.some((e) => e.from === source.id && edgeRef(e).output === o)) ?? outputs[0];
      if (!port) return { ok: false, reason: `${source.name} has no outputs.` };
      links.push({ from: source.id, output: port, to: node.id, input });
      wanted ??= { x: source.position.x + NODE_WIDTH + GAP_X, y: source.position.y };
    }
    if (options.to) {
      const target = nodeById(options.to.node);
      if (!target) return { ok: false, reason: "That step no longer exists." };
      if (!output) return { ok: false, reason: `${descriptor.name} has no outputs.` };
      const port = options.to.input ?? inputsOf(target, catalog)[0];
      if (!port) return { ok: false, reason: `${target.name} is a trigger, so nothing can connect into it.` };
      links.push({ from: node.id, output, to: target.id, input: port });
      wanted ??= { x: target.position.x - NODE_WIDTH - GAP_X, y: target.position.y };
    }
    wanted ??= { x: 0, y: 0 };

    node.position = freePosition({ ...workflow, nodes }, wanted);
    let next: Workflow = { ...workflow, nodes: [...nodes, node], edges };
    for (const link of links) {
      const check = checkConnection(next, catalog, link);
      if (!check.ok) return check;
      next = { ...next, edges: [...next.edges, link] };
    }
    commit(next, { nodes: [node.id], edge: null });
    return { ok: true, id: node.id };
  }

  /** Adds copied steps with new IDs, keeping their connections and references. */
  function insert(clip: StepsClip, at?: Position): string[] {
    const { workflow, catalog } = state();
    const taken = new Set([...workflow.nodes, ...clip.nodes].map((n) => n.id));
    const renames = new Map<string, string>();
    for (const node of clip.nodes) {
      const id = freshId(node.id.replace(/_\d+$/, ""), taken);
      taken.add(id);
      renames.set(node.id, id);
    }

    const left = Math.min(...clip.nodes.map((n) => n.position.x));
    const top = Math.min(...clip.nodes.map((n) => n.position.y));
    const offset = at ? { x: at.x - left, y: at.y - top } : { x: 0, y: 0 };
    // The steps move down together, keeping their shape, until none covers another.
    const place = ({ position }: WorkflowNode) => snap({ x: position.x + offset.x, y: position.y + offset.y });
    while (clip.nodes.some((n) => covers(workflow.nodes, place(n), nodeHeight(n)))) offset.y += GRID;

    const nodes = clip.nodes.map((node) => ({
      ...node,
      id: renames.get(node.id)!,
      position: place(node),
      params: rewriteReferences(node.params, renames),
    }));
    let next: Workflow = { ...workflow, nodes: [...workflow.nodes, ...nodes] };
    for (const edge of clip.edges) {
      const from = renames.get(edge.from);
      const to = renames.get(edge.to);
      if (!from || !to) continue;
      const link = { ...edgeRef(edge), from, to };
      // Clipboard text is untrusted: skip connections this workflow cannot have.
      if (checkConnection(next, catalog, link).ok) next = { ...next, edges: [...next.edges, link] };
    }
    const ids = nodes.map((n) => n.id);
    commit(next, { nodes: ids, edge: null });
    return ids;
  }

  function select(nodes: readonly string[], edge: EdgeRef | null = null) {
    const { workflow, selection } = state();
    const next = prune(workflow, { nodes: [...new Set(nodes)], edge });
    if (sameSelection(selection, next)) return;
    merging = null;
    publish({ selection: next });
  }

  return {
    getState: store.get,
    subscribe: store.subscribe,
    use: store.use,

    select,
    selectAll: () => select(state().workflow.nodes.map((n) => n.id)),

    addNode,
    canConnect,
    connect,
    moveNodes,
    /** Moves steps by a distance; repeated moves undo together. */
    nudge(ids: readonly string[], dx: number, dy: number) {
      const chosen = new Set(ids);
      const positions = new Map(
        state()
          .workflow.nodes.filter((n) => chosen.has(n.id))
          .map((n) => [n.id, { x: n.position.x + dx, y: n.position.y + dy }]),
      );
      moveNodes(positions, `nudge ${ids.join()}`);
    },
    removeEdge(edge: EdgeRef) {
      const { workflow } = state();
      const edges = workflow.edges.filter((e) => edgeId(e) !== edgeId(edge));
      if (edges.length !== workflow.edges.length) commit({ ...workflow, edges });
    },
    removeNodes(ids: readonly string[]) {
      const { workflow } = state();
      const gone = new Set(ids);
      const nodes = workflow.nodes.filter((n) => !gone.has(n.id));
      if (nodes.length === workflow.nodes.length) return;
      commit({ ...workflow, nodes, edges: workflow.edges.filter((e) => !gone.has(e.from) && !gone.has(e.to)) });
    },
    /** Disables the steps, or enables them if all are disabled already. */
    toggleDisabled(ids: readonly string[]) {
      const disabled = ids.some((id) => !nodeById(id)?.disabled);
      commit(mapNodes(ids, (node) => (!!node.disabled === disabled ? node : { ...node, disabled })));
    },
    rename(id: string, name: string) {
      const trimmed = name.trim();
      if (trimmed) commit(mapNodes([id], (node) => (node.name === trimmed ? node : { ...node, name: trimmed })));
    },
    /** Changes a step's settings. Pass `merge` to undo a run of keystrokes at once. */
    updateNode(id: string, patch: NodePatch, merge?: string) {
      commit(
        mapNodes([id], (node) =>
          Object.entries(patch).every(([key, value]) => node[key as keyof NodePatch] === value) ? node : { ...node, ...patch },
        ),
        undefined,
        merge ?? null,
      );
    },
    updateWorkflow(patch: Partial<Pick<Workflow, "name" | "settings">>, merge?: string) {
      const { workflow } = state();
      if (Object.entries(patch).every(([key, value]) => workflow[key as keyof Workflow] === value)) return;
      commit({ ...workflow, ...patch }, undefined, merge ?? null);
    },

    copy: (ids: readonly string[]) => copySteps(state().workflow, ids),
    paste(text: string, at?: Position): PasteResult {
      const result = readSteps(text);
      return result.ok ? { ok: true, ids: insert(result.clip, at) } : result;
    },
    duplicate(ids: readonly string[]): string[] {
      const result = readSteps(copySteps(state().workflow, ids));
      return result.ok ? insert(result.clip) : [];
    },
    tidy() {
      moveNodes(tidyPositions(state().workflow));
    },

    undo: () => travel(past, future),
    redo: () => travel(future, past),

    /** Starts over with another workflow, such as after resolving a save conflict. */
    load(workflow: Workflow) {
      past = [];
      future = [];
      merging = null;
      saved = workflow;
      publish({ workflow, selection: NOTHING });
    },
    /** Pass the exact workflow that was saved; later edits stay dirty. */
    markSaved(workflow: Workflow) {
      saved = workflow;
      publish();
    },
    /** The server's findings about `workflow`; hidden once it changes. */
    setServerProblems(report: ValidationReport, workflow: Workflow) {
      server = { workflow, report };
      publish();
    },
    setCatalog(catalog: readonly NodeDescriptor[]) {
      if (catalog !== state().catalog) publish({ catalog });
    },
  };
}

export type EditorStore = ReturnType<typeof createEditorStore>;
