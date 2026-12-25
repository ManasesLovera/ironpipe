import { useState, type ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { Field, type FieldControlProps } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import type { Conditions, FormFieldDefinition, Json, JsonObject, KeyValue, ParamField } from "@/lib/api";

import { ConditionRows, FormFieldRows, KeyValueRows } from "./composite";
import { useForm, useRowKeys } from "./context";
import { AddButton, CheckField, Choice, Group, RowActions } from "./controls";
import { CredentialPicker } from "./credential";
import { CronInput } from "./cron";
import { DurationInput, JsonInput, NumberInput, WorkflowPicker } from "./inputs";
import { isExpression, isVisible, valueOf } from "./params";

/** Kinds whose own control can't hold `{{ }}` text. */
const SWITCHABLE = new Set(["number", "boolean", "select", "duration", "credential", "workflow"]);
/** Kinds whose own control already holds it. */
const TEXTUAL = new Set(["text", "long_text", "json", "code", "cron"]);

function ParamInput({ field, path, value, onChange }: {
  field: ParamField;
  path: string;
  value: Json;
  /** `undefined` removes the key, so the default applies. */
  onChange: (value: Json | undefined) => void;
}) {
  const { errorFor, touch, ExpressionEditor, nodeId, timezone } = useForm();
  const { kind, label } = field;
  const hint = field.help ?? undefined;
  // Half-typed input that can't be stored yet is shown in place of the stored error.
  const [draftError, setDraftError] = useState<string | null>(null);
  const error = draftError ?? errorFor(path);
  const blur = () => touch(path);
  const text = typeof value === "string" ? value : "";
  // Also covers an imported expression in a list or conditions field, so it is not overwritten.
  const asExpression = field.expressions && isExpression(value) && !TEXTUAL.has(kind.type);

  const editor = (control: FieldControlProps, language: "expression" | "javascript", multiline: boolean) => (
    <ExpressionEditor {...control} value={text} onChange={onChange} onBlur={blur} language={language} multiline={multiline} nodeId={nodeId} />
  );
  const labelled = (render: (control: FieldControlProps) => ReactNode) => (
    <Field label={label} hint={hint} error={error}>
      {render}
    </Field>
  );

  const fixed = () => {
    switch (kind.type) {
      case "text":
      case "long_text": {
        const multiline = kind.type === "long_text";
        const Control = multiline ? Textarea : Input;
        return labelled((control) =>
          field.expressions ? (
            editor(control, "expression", multiline)
          ) : (
            <Control {...control} value={text} onChange={(e) => onChange(e.currentTarget.value)} onBlur={blur} />
          ),
        );
      }
      case "code":
        return labelled((control) => editor(control, "javascript", true));
      case "number":
        return labelled((control) => (
          <NumberInput control={control} value={value} onChange={onChange} onError={setDraftError} onBlur={blur} />
        ));
      case "boolean":
        return <CheckField label={label} hint={hint} error={error} checked={value === true} onChange={onChange} />;
      case "select":
        return labelled((control) => <Choice control={control} value={text} options={kind.value} onChange={onChange} onBlur={blur} />);
      case "json":
        return labelled((control) => (
          <JsonInput control={control} value={value} expressions={field.expressions} onChange={onChange} onError={setDraftError} onBlur={blur} />
        ));
      case "duration":
        return labelled((control) => (
          <DurationInput control={control} label={label} value={typeof value === "number" ? value : null} onChange={onChange} onError={setDraftError} onBlur={blur} />
        ));
      case "cron":
        return labelled((control) => <CronInput control={control} value={text} timezone={timezone} onChange={onChange} onBlur={blur} />);
      case "credential":
        return labelled((control) => <CredentialPicker control={control} type={kind.value} value={text} onChange={onChange} onBlur={blur} />);
      case "workflow":
        return labelled((control) => <WorkflowPicker control={control} value={text} onChange={onChange} onBlur={blur} />);
      case "key_value":
        return (
          <KeyValueRows path={path} label={label} hint={hint} expressions={field.expressions}
            value={Array.isArray(value) ? (value as KeyValue) : []} onChange={onChange} />
        );
      case "conditions":
        return (
          <ConditionRows path={path} label={label} hint={hint} expressions={field.expressions}
            value={(value ?? { match: "all", conditions: [] }) as unknown as Conditions}
            onChange={(next) => onChange(next as unknown as Json)} />
        );
      case "form_fields":
        return (
          <FormFieldRows path={path} label={label} hint={hint}
            value={Array.isArray(value) ? (value as unknown as FormFieldDefinition[]) : []}
            onChange={(next) => onChange(next as unknown as Json)} />
        );
      case "list":
        return <ListRows field={field} fields={kind.value} path={path} value={Array.isArray(value) ? (value as JsonObject[]) : []} onChange={onChange} />;
    }
  };

  const expression = () => labelled((control) => editor(control, "expression", false));
  if (!field.expressions || !SWITCHABLE.has(kind.type)) return asExpression ? expression() : fixed();
  const action = asExpression ? "Use a fixed value" : "Use an expression";
  return (
    <div className="flex flex-col gap-1">
      {asExpression ? expression() : fixed()}
      <Button
        type="button"
        variant="ghost"
        size="xs"
        className="self-end"
        aria-label={`${action} for ${label}`}
        onClick={() => onChange(asExpression ? undefined : `{{ ${JSON.stringify(value)} }}`)}
      >
        {action}
      </Button>
    </div>
  );
}

function ListRows({ field, fields, path, value, onChange }: {
  field: ParamField;
  fields: ParamField[];
  path: string;
  value: JsonObject[];
  onChange: (value: Json) => void;
}) {
  const { errorFor } = useForm();
  const rows = useRowKeys(value.length);
  const name = field.label.toLowerCase();
  const newEntry = () =>
    Object.fromEntries(fields.filter((f) => f.default !== null).map((f) => [f.key, structuredClone(f.default)]));
  return (
    <Group label={field.label} hint={field.help ?? undefined} error={errorFor(path)}>
      {value.map((entry, i) => (
        <fieldset key={rows.keys[i]} className="flex min-w-0 flex-col gap-4 rounded-md border p-2">
          <legend className="px-1 text-xs text-muted-foreground">
            {field.label} {i + 1}
          </legend>
          <ParamForm fields={fields} params={entry} prefix={`${path}[${i}].`} onChange={(next) => onChange(value.map((old, j) => (j === i ? next : old)))} />
          <RowActions
            name={`${name} ${i + 1}`}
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
      ))}
      <AddButton onClick={() => onChange([...value, newEntry()])}>Add to {name}</AddButton>
    </Group>
  );
}

/** The visible fields of a descriptor. Hidden values are kept, so switching back restores them. */
export function ParamForm({ fields, params, onChange, prefix = "" }: {
  fields: ParamField[];
  params: JsonObject;
  onChange: (params: JsonObject) => void;
  prefix?: string;
}) {
  return fields
    .filter((field) => isVisible(field, fields, params))
    .map((field) => (
      <ParamInput
        key={field.key}
        field={field}
        path={prefix + field.key}
        value={valueOf(field, params)}
        onChange={(value) => {
          const next = { ...params };
          if (value === undefined) delete next[field.key];
          else next[field.key] = value;
          onChange(next);
        }}
      />
    ));
}
