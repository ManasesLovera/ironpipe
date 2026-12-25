import cronstrue from "cronstrue";

import type { Conditions, ConditionOperator, FormFieldDefinition, Json, JsonObject, ParamField } from "@/lib/api";

export const UNARY: ReadonlySet<ConditionOperator> = new Set([
  "exists", "not_exists", "is_empty", "is_not_empty", "is_true", "is_false",
]);

/** Operators whose right side is always text. */
const TEXTUAL: ReadonlySet<ConditionOperator> = new Set([
  "contains", "not_contains", "starts_with", "ends_with", "matches", "before", "after",
]);

export const isExpression = (value: unknown): value is string =>
  typeof value === "string" && value.includes("{{");

/** The stored value, or the default when the key is absent, as the server reads it. */
export const valueOf = (field: ParamField, params: JsonObject): Json =>
  Object.hasOwn(params, field.key) ? params[field.key]! : field.default;

/** Mirrors `show_when` in `crates/core/src/validate.rs`. */
export function isVisible(field: ParamField, fields: ParamField[], params: JsonObject): boolean {
  const condition = field.show_when;
  if (!condition) return true;
  const value = Object.hasOwn(params, condition.key)
    ? params[condition.key]
    : fields.find((f) => f.key === condition.key)?.default;
  const wanted = JSON.stringify(value);
  return condition.equals.some((option) => JSON.stringify(option) === wanted);
}

const isBlank = (value: Json) =>
  value === null ||
  (typeof value === "string" && !value.trim()) ||
  (Array.isArray(value) && !value.length);

export function explainCron(cron: string): { text: string } | { error: string } {
  try {
    return { text: cronstrue.toString(cron, { throwExceptionOnParseError: true }) };
  } catch {
    return { error: "Enter a cron schedule, such as 0 8 * * *." };
  }
}

function checkFormFields(fields: FormFieldDefinition[], path: string, errors: Record<string, string>) {
  const seen = new Set<string>();
  fields.forEach((field, i) => {
    const at = `${path}[${i}]`;
    if (!field.key?.trim()) errors[`${at}.key`] = "Enter a key.";
    else if (seen.has(field.key)) errors[`${at}.key`] = "Use a different key; this one is taken.";
    seen.add(field.key);
    if (!field.label?.trim()) errors[`${at}.label`] = "Enter a label.";
    if (field.type === "select" && !field.options?.length) errors[`${at}.options`] = "Add at least one option.";
  });
}

/** Problems in the visible fields only, keyed by parameter path such as `rules[0].name`. */
export function validateParams(
  fields: ParamField[],
  params: JsonObject,
  prefix = "",
  errors: Record<string, string> = {},
): Record<string, string> {
  for (const field of fields) {
    if (!isVisible(field, fields, params)) continue;
    const path = prefix + field.key;
    const value = valueOf(field, params);
    if (field.required && isBlank(value)) {
      errors[path] = `Enter a value for ${field.label}.`;
      continue;
    }
    if (value === null || (field.expressions && isExpression(value))) continue;
    const kind = field.kind;
    if (kind.type === "cron" && typeof value === "string" && value.trim()) {
      const result = explainCron(value);
      if ("error" in result) errors[path] = result.error;
    } else if (kind.type === "list" && Array.isArray(value)) {
      value.forEach((entry, i) => validateParams(kind.value, entry as JsonObject, `${path}[${i}].`, errors));
    } else if (kind.type === "form_fields" && Array.isArray(value)) {
      checkFormFields(value as unknown as FormFieldDefinition[], path, errors);
    } else if (kind.type === "conditions") {
      const { conditions = [] } = value as unknown as Partial<Conditions>;
      if (field.required && !conditions.length) errors[path] = "Add at least one condition.";
    }
  }
  return errors;
}

/** How a condition operand reads in its input. Text that looks like JSON is quoted. */
export function formatOperand(value: Json | undefined, operator: ConditionOperator, side: "left" | "right"): string {
  if (value === undefined) return "";
  if (typeof value !== "string") return JSON.stringify(value);
  return parseOperand(value, operator, side) === value ? value : JSON.stringify(value);
}

/**
 * The engine does not convert types, so numbers, booleans, `null`, lists, and
 * objects are stored as such. Quote them to keep text.
 */
export function parseOperand(text: string, operator: ConditionOperator, side: "left" | "right"): Json {
  if (isExpression(text) || (side === "right" && TEXTUAL.has(operator))) return text;
  try {
    return JSON.parse(text) as Json;
  } catch {
    return text;
  }
}
