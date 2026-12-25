/** Pure functions that turn items into the rows each view draws. */
import type { Item, Json, JsonObject } from "@/lib/api";

export type Path = (string | number)[];

const MAX_TEXT = 300;
const MAX_COLUMNS = 100;
/** Lists and objects longer than this start closed. */
const COLLAPSE_AT = 20;

const clip = (text: string) => (text.length > MAX_TEXT ? `${text.slice(0, MAX_TEXT)}…` : text);

export const preview = (value: Json | undefined) =>
  value === undefined ? "" : clip(typeof value === "string" ? value : JSON.stringify(value));

function typeOf(value: Json) {
  if (value === null) return "null";
  if (Array.isArray(value)) return "list";
  return typeof value === "string" ? "text" : typeof value;
}

/** Lowercase JSON of each item, built once and only when searching. */
const searchText = new WeakMap<Item, string>();

export function filterItems(items: Item[], query: string): Item[] {
  const needle = query.toLowerCase();
  if (!needle) return items;
  return items.filter((item) => {
    let text = searchText.get(item);
    if (text === undefined) searchText.set(item, (text = JSON.stringify(item.json).toLowerCase()));
    return text.includes(needle);
  });
}

export function columnsOf(items: Item[]): string[] {
  const columns = new Set<string>();
  for (const item of items) {
    for (const key in item.json) if (columns.size < MAX_COLUMNS) columns.add(key);
  }
  return [...columns];
}

export interface JsonRow {
  id: string;
  depth: number;
  text: string;
  /** Set on the first line of a list or object. */
  open?: boolean;
}

/** The visible lines of the JSON view. `toggled` holds rows the user opened or closed. */
export function jsonRows(items: JsonObject[], toggled: ReadonlySet<string>, expandAll: boolean): JsonRow[] {
  const rows: JsonRow[] = [];
  const visit = (value: Json, id: string, depth: number, prefix: string, comma: string) => {
    if (value === null || typeof value !== "object") {
      const text = JSON.stringify(typeof value === "string" ? clip(value) : value);
      rows.push({ id, depth, text: prefix + text + comma });
      return;
    }
    const list = Array.isArray(value);
    const entries: [string | number, Json][] = list ? value.map((v, i) => [i, v]) : Object.entries(value);
    const [start, end] = list ? ["[", "]"] : ["{", "}"];
    if (!entries.length) {
      rows.push({ id, depth, text: prefix + start + end + comma });
      return;
    }
    const byDefault = depth === 0 || expandAll || entries.length <= COLLAPSE_AT;
    const open = toggled.has(id) ? !byDefault : byDefault;
    if (!open) {
      const summary = `${entries.length} ${list ? "items" : "fields"}`;
      rows.push({ id, depth, open, text: `${prefix}${start} ${summary} ${end}${comma}` });
      return;
    }
    rows.push({ id, depth, open, text: prefix + start });
    entries.forEach(([key, child], i) => {
      visit(child, `${id}/${i}`, depth + 1, list ? "" : `${JSON.stringify(key)}: `, i === entries.length - 1 ? "" : ",");
    });
    rows.push({ id: `${id}/end`, depth, text: end + comma });
  };
  visit(items, "$", 0, "", "");
  return rows;
}

interface SchemaNode {
  types: Set<string>;
  sample?: Json;
  children: Map<string | number, SchemaNode>;
}

export interface SchemaRow {
  id: string;
  depth: number;
  name: string;
  /** Path inside an item's JSON; `0` stands for any list entry. */
  path: Path;
  types: string;
  sample: string;
}

const emptyNode = (): SchemaNode => ({ types: new Set(), children: new Map() });

function merge(target: SchemaNode, value: Json) {
  target.types.add(typeOf(value));
  if (value === null || typeof value !== "object") {
    target.sample ??= value;
    return;
  }
  // List entries share one child, keyed 0.
  const entries = Array.isArray(value) ? value.map((v) => [0, v] as const) : Object.entries(value);
  for (const [key, child] of entries) {
    let next = target.children.get(key);
    if (!next) target.children.set(key, (next = emptyNode()));
    merge(next, child);
  }
}

/** Every field found in any item, with its types and a first value. */
export function schemaRows(items: Item[], query: string): SchemaRow[] {
  const root = emptyNode();
  for (const item of items) merge(root, item.json);
  const needle = query.toLowerCase();
  const rows: SchemaRow[] = [];
  /** Keeps a row when it, an ancestor, or a descendant matches. */
  const visit = (current: SchemaNode, path: Path, parentMatches: boolean) => {
    for (const [key, child] of current.children) {
      const childPath = [...path, key];
      const name = typeof key === "number" ? "[each]" : key;
      const sample = preview(child.sample);
      const matches = parentMatches || name.toLowerCase().includes(needle) || sample.toLowerCase().includes(needle);
      const at = rows.length;
      rows.push({ id: JSON.stringify(childPath), depth: path.length, name, path: childPath, types: [...child.types].join(" or "), sample });
      visit(child, childPath, matches);
      if (!matches && rows.length === at + 1) rows.pop();
    }
  };
  visit(root, [], !needle);
  return rows;
}
