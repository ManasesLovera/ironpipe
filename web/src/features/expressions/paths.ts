/** Field paths of run data as JavaScript expressions. */
import type { Json, JsonObject } from "@/lib/api";

import { pathToken } from "./template";

export type PathSegment = string | number;

export interface FieldInfo {
  path: PathSegment[];
  /** JSON types found in the sampled items, such as `text` or `text or null`. */
  type: string;
}

const IDENTIFIER = /^[A-Za-z_$][A-Za-z0-9_$]*$/;
const MAX_ITEMS = 100;
const MAX_ARRAY = 50;
const MAX_DEPTH = 4;
const MAX_FIELDS = 80;

/** ` .name` or `["name with spaces"]`, always valid JavaScript property access. */
export function formatPath(path: readonly PathSegment[]): string {
  let out = "";
  for (const part of path) {
    if (typeof part === "number") {
      out += `[${part}]`;
    } else if (IDENTIFIER.test(part)) {
      out += `.${part}`;
    } else {
      // JSON.stringify escapes quotes, backslashes, newlines, and control characters.
      const quoted = JSON.stringify(part).replace(/\u2028/g, "\\u2028").replace(/\u2029/g, "\\u2029");
      out += `[${quoted}]`;
    }
  }
  return out;
}

const typeOf = (value: Json): string => {
  if (value === null) return "null";
  if (Array.isArray(value)) return "list";
  return typeof value === "string" ? "text" : typeof value;
};

interface SchemaNode {
  types: Set<string>;
  children: Map<PathSegment, SchemaNode>;
}

const emptyNode = (): SchemaNode => ({ types: new Set(), children: new Map() });

function merge(node: SchemaNode, value: Json, depth: number) {
  node.types.add(typeOf(value));
  if (depth >= MAX_DEPTH || value === null || typeof value !== "object") return;
  if (Array.isArray(value)) {
    for (let i = 0; i < Math.min(value.length, MAX_ARRAY); i++) {
      let child = node.children.get(0);
      if (!child) node.children.set(0, (child = emptyNode()));
      merge(child, value[i]!, depth + 1);
    }
    return;
  }
  for (const [key, childValue] of Object.entries(value)) {
    let child = node.children.get(key);
    if (!child) node.children.set(key, (child = emptyNode()));
    merge(child, childValue, depth + 1);
  }
}

/**
 * The fields present in a sample of the items, with list entries collapsed to `[0]`.
 * Large inputs are sampled, so inspecting run data never blocks typing.
 */
export function fieldsOf(items: readonly JsonObject[]): FieldInfo[] {
  const root = emptyNode();
  for (let i = 0; i < Math.min(items.length, MAX_ITEMS); i++) merge(root, items[i]!, 0);

  const fields: FieldInfo[] = [];
  const visit = (node: SchemaNode, path: PathSegment[]) => {
    for (const [key, child] of node.children) {
      if (fields.length >= MAX_FIELDS) return;
      const childPath = [...path, key];
      fields.push({ path: childPath, type: [...child.types].join(" or ") });
      visit(child, childPath);
    }
  };
  visit(root, []);
  return fields;
}

/** The path inside one item as an expression root, such as `$json.customer`. */
export function fieldExpression(root: string, path: readonly PathSegment[]): string {
  return root + formatPath(path);
}

/** The expression inserted when a field is dragged from the data viewer. */
export function pathToExpression(path: readonly PathSegment[]): string {
  return `{{ ${fieldExpression("$json", path)} }}`;
}

/** Reads the `PATH_MIME` payload of a dragged data viewer row. */
export function parseDraggedPath(raw: string | null | undefined): PathSegment[] | null {
  if (!raw) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!Array.isArray(parsed) || parsed.length > 20) return null;
  const path: PathSegment[] = [];
  for (const part of parsed) {
    if (typeof part === "string") path.push(part);
    else if (typeof part === "number" && Number.isInteger(part) && part >= 0) path.push(part);
    else return null;
  }
  return path;
}

export interface Insertion {
  from: number;
  to: number;
  text: string;
}

/**
 * Where an expression goes for a cursor position. Inside `{{ }}` only the path is
 * inserted, replacing a partially typed path; elsewhere it is wrapped in `{{ }}`.
 */
export function planInsertion(
  from: number,
  to: number,
  expression: string,
  expressionSegment: { contentFrom: number; contentTo: number; source: string } | null,
): Insertion {
  if (expressionSegment && from >= expressionSegment.contentFrom && from <= expressionSegment.contentTo) {
    const token = pathToken(expressionSegment.source, from - expressionSegment.contentFrom);
    const tokenStart = expressionSegment.contentFrom + token.start;
    if (token.text.startsWith("$")) {
      return { from: tokenStart, to, text: expression };
    }
    return { from, to, text: expression };
  }
  const text = `{{ ${expression} }}`;
  return { from, to, text };
}

/**
 * Where a path goes in a JavaScript script, where data names are used directly
 * without `{{ }}`. A partially typed `$` path at the cursor is replaced.
 */
export function planScriptInsertion(from: number, to: number, expression: string, doc: string): Insertion {
  const token = pathToken(doc, from);
  if (token.text.startsWith("$")) {
    return { from: token.start, to, text: expression };
  }
  return { from, to, text: expression };
}
