/** Single controls for values that are not stored as typed text. */
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";

import type { FieldControlProps } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { api, type Json } from "@/lib/api";

import { useDraft } from "./context";
import { Choice } from "./controls";
import { isExpression } from "./params";

interface InputProps<Value> {
  control: FieldControlProps;
  value: Value;
  onBlur?: () => void;
}

function DraftError({ message }: { message?: string }) {
  return message ? <p role="alert" className="text-xs text-destructive">{message}</p> : null;
}

export function NumberInput({ control, value, onChange, onBlur }: InputProps<Json> & { onChange: (value: number | undefined) => void }) {
  const draft = useDraft(value === null ? "" : String(value), (text) => {
    if (!text.trim()) return { commit: () => onChange(undefined) };
    const number = Number(text);
    return Number.isFinite(number) ? { commit: () => onChange(number) } : { error: "Enter a number." };
  });
  return (
    <>
      <Input
        {...control}
        aria-invalid={draft.error ? true : control["aria-invalid"]}
        inputMode="decimal"
        value={draft.text}
        onChange={(e) => draft.onChange(e.target.value)}
        onBlur={() => {
          draft.onBlur();
          onBlur?.();
        }}
      />
      <DraftError message={draft.error} />
    </>
  );
}

const UNITS = [
  { value: "1", label: "milliseconds" },
  { value: "1000", label: "seconds" },
  { value: "60000", label: "minutes" },
  { value: "3600000", label: "hours" },
  { value: "86400000", label: "days" },
];

/** Whole milliseconds, typed in the unit of the user's choice. */
export function DurationInput({ control, label, value, onChange, onBlur }: InputProps<number | null> & {
  /** The field's label, to name its unit picker. */
  label: string;
  onChange: (value: number | undefined) => void;
}) {
  const [unit, setUnit] = useState(
    () => [...UNITS].reverse().find((u) => value && value % Number(u.value) === 0)?.value ?? "1000",
  );
  const draft = useDraft(value === null ? "" : String(value / Number(unit)), (text) => {
    if (!text.trim()) return { commit: () => onChange(undefined) };
    const ms = Math.round(Number(text) * Number(unit));
    return Number.isSafeInteger(ms) && ms >= 0
      ? { commit: () => onChange(ms) }
      : { error: "Enter a time of zero or more." };
  });
  return (
    <>
      <div className="flex gap-2">
        <Input
          {...control}
          aria-invalid={draft.error ? true : control["aria-invalid"]}
          inputMode="decimal"
          value={draft.text}
          onChange={(e) => draft.onChange(e.target.value)}
          onBlur={() => {
            draft.onBlur();
            onBlur?.();
          }}
        />
        <Choice control={{ "aria-label": `${label} unit` }} className="w-36 shrink-0" value={unit}
          options={UNITS}
          onChange={(next) => {
            // The typed number stays; the unit says what it means.
            if (value !== null) onChange(Math.round((value / Number(unit)) * Number(next)));
            setUnit(next);
          }}
        />
      </div>
      <DraftError message={draft.error} />
    </>
  );
}

export function JsonInput({ control, value, expressions, onChange, onBlur }: InputProps<Json> & {
  expressions: boolean;
  onChange: (value: Json | undefined) => void;
}) {
  const stored = value === null ? "" : expressions && isExpression(value) ? value : JSON.stringify(value, null, 2);
  const draft = useDraft(stored, (text) => {
    if (!text.trim()) return { commit: () => onChange(undefined) };
    try {
      const parsed = JSON.parse(text) as Json;
      return { commit: () => onChange(parsed) };
    } catch {
      return expressions && isExpression(text)
        ? { commit: () => onChange(text) }
        : { error: "Enter valid JSON." };
    }
  });
  return (
    <>
      <Textarea
        {...control}
        aria-invalid={draft.error ? true : control["aria-invalid"]}
        className="max-h-80 font-mono text-sm"
        spellCheck={false}
        value={draft.text}
        onChange={(e) => draft.onChange(e.target.value)}
        onBlur={() => {
          draft.onBlur();
          onBlur?.();
        }}
      />
      <DraftError message={draft.error} />
    </>
  );
}

export function WorkflowPicker({ control, value, onChange, onBlur }: InputProps<string> & { onChange: (value: string) => void }) {
  const workflows = useQuery({
    queryKey: ["workflows", "picker"],
    queryFn: ({ signal }) => api.workflows({ sort: "name", limit: 200 }, signal),
  });
  const options = (workflows.data?.workflows ?? []).map((w) => ({ value: w.id, label: w.name }));
  if (value && !options.some((o) => o.value === value)) {
    options.push({ value, label: workflows.data ? value : "Loading…" });
  }
  return (
    <>
      <Choice control={control} value={value} options={options} placeholder="Choose a workflow" onChange={onChange} onBlur={onBlur} />
      {workflows.error && <p role="alert" className="text-xs text-destructive">{workflows.error.message}</p>}
    </>
  );
}
