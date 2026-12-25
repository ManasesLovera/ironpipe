import type { Json, JsonObject } from "@/lib/api/types";

/** A step ID not in `taken`, matching `[a-z][a-z0-9_]{0,63}`. */
export function freshId(wanted: string, taken: ReadonlySet<string>): string {
  const base = wanted.toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^[^a-z]+|_+$/g, "") || "step";
  for (let n = 1; ; n++) {
    const suffix = n === 1 ? "" : `_${n}`;
    const id = base.slice(0, 64 - suffix.length) + suffix;
    if (!taken.has(id)) return id;
  }
}

// `$steps.id`, `$steps?.id`, and `$steps["id"]` with any quote.
const REFERENCE = /(?<![\w$])(\$steps)(?:(\??\.)([A-Za-z_][\w]*)|((?:\?\.)?\[\s*(["'`]))([^"'`\]]*)(\5\s*\]))/g;

/** Renames `$steps` references in every string, in one pass so renames never chain. */
export function rewriteReferences(params: JsonObject, renames: ReadonlyMap<string, string>): JsonObject {
  const visit = (value: Json): Json => {
    if (typeof value === "string") {
      return value.replace(REFERENCE, (match, steps, dot, id, open, _quote, quoted, close) => {
        const next = renames.get(dot ? id : quoted);
        if (next === undefined) return match;
        return dot ? `${steps}${dot}${next}` : `${steps}${open}${next}${close}`;
      });
    }
    if (Array.isArray(value)) return value.map(visit);
    if (value && typeof value === "object") {
      return Object.fromEntries(Object.entries(value).map(([key, inner]) => [key, visit(inner)]));
    }
    return value;
  };
  return visit(params) as JsonObject;
}
