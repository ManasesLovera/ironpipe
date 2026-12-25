/** Suggestions for `$` names, earlier steps, and fields found in real run data. */
import type { JsonObject, WorkflowNode } from "@/lib/api";

import { fieldExpression, fieldsOf, type FieldInfo } from "./paths";

export interface Suggestion {
  /** The text inserted, such as `$json["customer name"]`. */
  label: string;
  /** Short text beside the label, such as `text · current item`. */
  detail: string;
  type: "variable" | "property" | "keyword";
  /** Longer explanation shown for the selected item. */
  info?: string;
}

export interface StepSource {
  node: WorkflowNode;
  /** Output JSON objects of this step from the last run, when available. */
  items?: readonly JsonObject[];
}

export interface SuggestionSources {
  /** Input items of the step being edited, for `$json`. */
  currentItems?: readonly JsonObject[];
  /** Steps that come before the current one, in graph order. */
  steps?: readonly StepSource[];
  /** Precomputed fields, so callers can cache the inspection. */
  currentFields?: readonly FieldInfo[];
  stepFields?: ReadonlyMap<string, readonly FieldInfo[]>;
}

export const DATA_VARIABLES: readonly Suggestion[] = [
  { label: "$json", detail: "current item", type: "variable", info: "The JSON object of the current item." },
  { label: "$items", detail: "all input items", type: "variable", info: "The JSON object of every input item, without the json wrapper." },
  { label: "$index", detail: "item index", type: "variable", info: "Index of the current item, starting at 0." },
  { label: "$steps", detail: "earlier step outputs", type: "variable", info: "Outputs of finished steps, by step ID." },
  { label: "$run", detail: "id, mode, start time", type: "variable", info: "The current run." },
  { label: "$workflow", detail: "id and name", type: "variable", info: "The workflow being run." },
  { label: "$vars", detail: "workspace variables", type: "variable", info: "Variables saved in the workspace." },
  { label: "$now", detail: "current time", type: "variable", info: "Current time in the workflow timezone." },
];

const KNOWN_FIELDS: readonly Suggestion[] = [
  { label: "$run.id", detail: "text", type: "property" },
  { label: "$run.mode", detail: "text", type: "property" },
  { label: "$run.started_at", detail: "text", type: "property" },
  { label: "$workflow.id", detail: "text", type: "property" },
  { label: "$workflow.name", detail: "text", type: "property" },
];

const MAX_TOTAL = 300;

/**
 * Completion items from the workflow and run data. Only `$` names, the current
 * item's fields, and fields of steps listed in `steps` are offered.
 */
export function suggestionsFor(sources: SuggestionSources): Suggestion[] {
  const currentFields = sources.currentFields ?? fieldsOf(sources.currentItems ?? []);
  const items: Suggestion[] = [...DATA_VARIABLES, ...KNOWN_FIELDS];

  for (const field of currentFields) {
    items.push({
      label: fieldExpression("$json", field.path),
      detail: `${field.type} · current item`,
      type: "property",
    });
  }

  for (const { node, items: stepItems } of sources.steps ?? []) {
    const fields = sources.stepFields?.get(node.id) ?? fieldsOf(stepItems ?? []);
    const root = `$steps.${node.id}`;
    items.push({ label: `${root}.json`, detail: `${node.name} output`, type: "property" });
    items.push({ label: `${root}.items`, detail: `${node.name} · every output item`, type: "property" });
    for (const field of fields) {
      items.push({
        label: fieldExpression(`${root}.json`, field.path),
        detail: `${field.type} · ${node.name}`,
        type: "property",
      });
    }
  }

  return dedupe(items).slice(0, MAX_TOTAL);
}

function dedupe(items: Suggestion[]): Suggestion[] {
  const seen = new Set<string>();
  return items.filter((item) => {
    if (seen.has(item.label)) return false;
    seen.add(item.label);
    return true;
  });
}

/** Suggestions whose label starts with the typed path token. */
export function filterSuggestions(suggestions: readonly Suggestion[], token: string): Suggestion[] {
  const needle = token.toLowerCase();
  if (!needle) return [...suggestions];
  return suggestions.filter((item) => item.label.toLowerCase().startsWith(needle));
}

/**
 * Whether a token can start a data suggestion. Empty tokens only show on an
 * explicit request, so typing spaces or operators in an expression stays quiet.
 */
export function wantsSuggestions(token: string, explicit: boolean): boolean {
  if (token.startsWith("$")) return true;
  return token === "" && explicit;
}
