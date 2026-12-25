/** Parameter kinds stored as rows: key and value pairs, conditions, and form fields. */
import { useId, useState } from "react";

import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import type { ConditionOperator, Conditions, FormFieldDefinition, Json, KeyValue } from "@/lib/api";

import { useForm, useRowKeys } from "./context";
import { AddButton, CheckField, Choice, Group, RemoveButton, RowActions } from "./controls";
import { coerceRight, formatOperand, parseOperand, UNARY } from "./params";

interface RowsProps<Value> {
  path: string;
  label: string;
  hint?: string;
  value: Value;
  onChange: (value: Value) => void;
}

/** A one-line input, or the expression editor where expressions are allowed. */
function Cell({ label, value, expressions, onChange, onBlur }: {
  label: string;
  value: string;
  expressions: boolean;
  onChange: (value: string) => void;
  onBlur: () => void;
}) {
  const { ExpressionEditor, nodeId } = useForm();
  const id = useId();
  return (
    <div className="min-w-0 flex-1 basis-28">
      {expressions ? (
        <ExpressionEditor
          id={id}
          aria-label={label}
          aria-describedby={undefined}
          aria-invalid={undefined}
          value={value}
          onChange={onChange}
          onBlur={onBlur}
          language="expression"
          multiline={false}
          nodeId={nodeId}
        />
      ) : (
        <Input aria-label={label} value={value} onChange={(e) => onChange(e.currentTarget.value)} onBlur={onBlur} />
      )}
    </div>
  );
}

/**
 * A condition operand. The typed text is kept while it may not match the stored
 * value yet, such as `1.05` or `-0.5` on the way to a number, so nothing is
 * rewritten under the cursor. It is parsed into the stored type as it is typed.
 */
function OperandInput({ label, value, operator, side, expressions, error, onChange, onBlur }: {
  label: string;
  value: Json | undefined;
  operator: ConditionOperator;
  side: "left" | "right";
  expressions: boolean;
  error?: string;
  onChange: (value: Json) => void;
  onBlur: () => void;
}) {
  const { ExpressionEditor, nodeId } = useForm();
  const id = useId();
  const errorId = `${id}-error`;
  const [draft, setDraft] = useState<{ text: string; emitted: Json } | null>(null);
  // An outside change, such as undo, replaces the draft.
  const external = draft !== null && JSON.stringify(draft.emitted) !== JSON.stringify(value);
  const text = draft && !external ? draft.text : formatOperand(value, operator, side);
  const describedBy = error ? errorId : undefined;
  const commit = (typed: string) => {
    const parsed = parseOperand(typed, operator, side);
    setDraft({ text: typed, emitted: parsed });
    onChange(parsed);
  };
  const blur = () => {
    setDraft(null);
    onBlur();
  };
  return (
    <div className="flex min-w-0 flex-1 basis-28 flex-col gap-1">
      {expressions ? (
        <ExpressionEditor
          id={id}
          aria-label={label}
          aria-describedby={describedBy}
          aria-invalid={error ? true : undefined}
          value={text}
          onChange={commit}
          onBlur={blur}
          language="expression"
          multiline={false}
          nodeId={nodeId}
        />
      ) : (
        <Input
          id={id}
          aria-label={label}
          aria-describedby={describedBy}
          aria-invalid={error ? true : undefined}
          value={text}
          onChange={(e) => commit(e.currentTarget.value)}
          onBlur={blur}
        />
      )}
      {error && <p id={errorId} className="text-xs text-destructive">{error}</p>}
    </div>
  );
}

export function KeyValueRows({ path, label, hint, value, onChange, expressions }: RowsProps<KeyValue> & { expressions: boolean }) {
  const { errorFor, touch } = useForm();
  const rows = useRowKeys(value.length);
  const set = (index: number, patch: Partial<KeyValue[number]>) =>
    onChange(value.map((row, i) => (i === index ? { ...row, ...patch } : row)));
  return (
    <Group label={label} hint={hint} error={errorFor(path)}>
      {value.map((row, i) => (
        <div key={rows.keys[i]} className="flex gap-2">
          <Cell label={`${label} name ${i + 1}`} value={row.name} expressions={expressions} onChange={(name) => set(i, { name })} onBlur={() => touch(path)} />
          <Cell label={`${label} value ${i + 1}`} value={row.value} expressions={expressions} onChange={(next) => set(i, { value: next })} onBlur={() => touch(path)} />
          <RemoveButton label={`Remove ${label} row ${i + 1}`} onClick={() => { rows.remove(i); onChange(value.filter((_, j) => j !== i)); }} />
        </div>
      ))}
      <AddButton onClick={() => onChange([...value, { name: "", value: "" }])}>Add to {label.toLowerCase()}</AddButton>
    </Group>
  );
}

const OPERATORS: { value: ConditionOperator; label: string }[] = [
  { value: "equals", label: "equals" },
  { value: "not_equals", label: "does not equal" },
  { value: "exists", label: "exists" },
  { value: "not_exists", label: "does not exist" },
  { value: "is_empty", label: "is empty" },
  { value: "is_not_empty", label: "is not empty" },
  { value: "contains", label: "contains" },
  { value: "not_contains", label: "does not contain" },
  { value: "starts_with", label: "starts with" },
  { value: "ends_with", label: "ends with" },
  { value: "matches", label: "matches pattern" },
  { value: "greater", label: "is greater than" },
  { value: "greater_or_equal", label: "is at least" },
  { value: "less", label: "is less than" },
  { value: "less_or_equal", label: "is at most" },
  { value: "before", label: "is before" },
  { value: "after", label: "is after" },
  { value: "is_true", label: "is true" },
  { value: "is_false", label: "is false" },
];

const MATCH = [
  { value: "all", label: "All conditions" },
  { value: "any", label: "Any condition" },
];

const TYPE_NOTE = "Numbers, true, false, and null keep their type. Put quotes around them to compare as text.";

export function ConditionRows({ path, label, hint, value, onChange, expressions }: RowsProps<Conditions> & { expressions: boolean }) {
  const { errorFor, touch } = useForm();
  const list = value.conditions ?? [];
  const rows = useRowKeys(list.length);
  const emit = (conditions: Conditions["conditions"], match = value.match ?? "all") => onChange({ match, conditions });
  const set = (index: number, patch: Partial<Conditions["conditions"][number]>) =>
    emit(list.map((row, i) => (i === index ? { ...row, ...patch } : row)));
  return (
    <Group label={label} hint={hint ? `${hint} ${TYPE_NOTE}` : TYPE_NOTE} error={errorFor(path)}>
      <Choice
        control={{ "aria-label": `${label} match` }}
        value={value.match ?? "all"}
        options={MATCH}
        onChange={(match) => emit(list, match as Conditions["match"])}
      />
      {list.map((row, i) => (
        <div key={rows.keys[i]} className="flex flex-wrap gap-2 rounded-md border p-2">
          <OperandInput
            label={`Value ${i + 1}`}
            side="left"
            value={row.left}
            operator={row.operator}
            expressions={expressions}
            onChange={(left) => set(i, { left })}
            onBlur={() => touch(path)}
          />
          <Choice
            control={{ "aria-label": `Operator ${i + 1}` }}
            className="min-w-0 flex-1 basis-28"
            value={row.operator}
            options={OPERATORS}
            onChange={(next) => {
              const operator = next as ConditionOperator;
              // Keeps the right side usable by the operator now chosen.
              const right = coerceRight(row.right, operator);
              set(i, right === row.right ? { operator } : { operator, right });
              touch(`${path}.conditions[${i}].right`);
            }}
          />
          {!UNARY.has(row.operator) && (
            <OperandInput
              key={row.operator}
              label={`Compare with ${i + 1}`}
              side="right"
              value={row.right}
              operator={row.operator}
              expressions={expressions}
              error={errorFor(`${path}.conditions[${i}].right`)}
              onChange={(right) => set(i, { right })}
              onBlur={() => touch(`${path}.conditions[${i}].right`)}
            />
          )}
          <RemoveButton label={`Remove condition ${i + 1}`} onClick={() => { rows.remove(i); emit(list.filter((_, j) => j !== i)); }} />
        </div>
      ))}
      <AddButton onClick={() => emit([...list, { left: "", operator: "equals", right: "" }])}>Add condition</AddButton>
    </Group>
  );
}

const FIELD_TYPES = [
  { value: "text", label: "Text" },
  { value: "long_text", label: "Long text" },
  { value: "email", label: "Email" },
  { value: "number", label: "Number" },
  { value: "date", label: "Date" },
  { value: "select", label: "Select" },
  { value: "checkbox", label: "Checkbox" },
];

function Options({ value, error, onChange, onBlur }: { value: string[]; error?: string; onChange: (value: string[]) => void; onBlur: () => void }) {
  // Keeps blank lines while typing; only the filled ones are stored.
  const [text, setText] = useState<string | null>(null);
  return (
    <Field label="Options" hint="One per line." error={error}>
      {(control) => (
        <Textarea
          {...control}
          value={text ?? value.join("\n")}
          onChange={(e) => {
            setText(e.currentTarget.value);
            onChange(e.currentTarget.value.split("\n").filter((line) => line.trim()));
          }}
          onBlur={() => {
            setText(null);
            onBlur();
          }}
        />
      )}
    </Field>
  );
}

export function FormFieldRows({ path, label, hint, value, onChange }: RowsProps<FormFieldDefinition[]>) {
  const { errorFor, touch } = useForm();
  const rows = useRowKeys(value.length);
  const set = (index: number, patch: Partial<FormFieldDefinition>) =>
    onChange(value.map((row, i) => (i === index ? { ...row, ...patch } : row)));
  return (
    <Group label={label} hint={hint} error={errorFor(path)}>
      {value.map((row, i) => {
        const at = `${path}[${i}]`;
        const text = (key: "key" | "label" | "placeholder", title: string) => (
          <Field label={title} error={errorFor(`${at}.${key}`)}>
            {(control) => (
              <Input {...control} value={row[key] ?? ""} onChange={(e) => set(i, { [key]: e.currentTarget.value })} onBlur={() => touch(`${at}.${key}`)} />
            )}
          </Field>
        );
        return (
          <fieldset key={rows.keys[i]} className="flex min-w-0 flex-col gap-4 rounded-md border p-2">
            <legend className="px-1 text-xs text-muted-foreground">Form field {i + 1}</legend>
            {text("label", "Label")}
            {text("key", "Key")}
            <Field label="Type">
              {(control) => (
                <Choice control={control} value={row.type} options={FIELD_TYPES} onChange={(type) => set(i, { type: type as FormFieldDefinition["type"] })} />
              )}
            </Field>
            {text("placeholder", "Placeholder")}
            {row.type === "select" && (
              <Options value={row.options ?? []} error={errorFor(`${at}.options`)} onChange={(options) => set(i, { options })} onBlur={() => touch(`${at}.options`)} />
            )}
            <CheckField label="Required" checked={row.required} onChange={(required) => set(i, { required })} />
            <RowActions
              name={`form field ${i + 1}`}
              index={i}
              count={value.length}
              onMove={(to) => {
                const next = [...value];
                [next[i], next[to]] = [next[to]!, next[i]!];
                rows.swap(i, to);
                onChange(next);
              }}
              onRemove={() => {
                rows.remove(i);
                onChange(value.filter((_, j) => j !== i));
              }}
            />
          </fieldset>
        );
      })}
      <AddButton
        onClick={() =>
          onChange([...value, { key: `field_${value.length + 1}`, label: "", type: "text", required: false, placeholder: "", options: [] }])
        }
      >
        Add form field
      </AddButton>
    </Group>
  );
}
