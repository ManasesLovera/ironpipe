import { useState } from "react";

import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import type { Item, Json, WorkflowNode } from "@/lib/api";

import { useDraft } from "./context";
import { CheckField, Choice } from "./controls";
import { DurationInput } from "./inputs";

const ON_ERROR = [
  { value: "stop", label: "Stop the workflow" },
  { value: "continue", label: "Continue with the input" },
  { value: "error_output", label: "Send to the error output" },
];
const BACKOFF = [
  { value: "fixed", label: "Same delay" },
  { value: "exponential", label: "Longer each time" },
];
const DEFAULT_RETRY = { max_attempts: 1, delay_ms: 1000, backoff: "fixed" } as const;

const isItem = (value: unknown) => {
  const json = (value as Partial<Item> | null)?.json;
  return typeof json === "object" && json !== null && !Array.isArray(json);
};

/** Error handling, retries, timeout, mock data, and notes. */
export function StepSettings({ node, onChange }: { node: WorkflowNode; onChange: (node: WorkflowNode) => void }) {
  const retry = node.retry ?? DEFAULT_RETRY;
  const set = (patch: Partial<WorkflowNode>) => onChange({ ...node, ...patch });
  const [delayError, setDelayError] = useState<string | null>(null);
  const [timeoutError, setTimeoutError] = useState<string | null>(null);

  const attempts = useDraft(
    String(retry.max_attempts),
    (text) => {
      const value = Number(text);
      return Number.isInteger(value) && value >= 1 && value <= 10
        ? {
            commit: () => {
              // The delay field hides at 1 attempt; drop any error it left.
              if (value <= 1) setDelayError(null);
              set({ retry: { ...retry, max_attempts: value } });
            },
          }
        : { error: "Enter a whole number from 1 to 10." };
    },
  );
  const mock = useDraft(
    node.mock_output ? JSON.stringify(node.mock_output, null, 2) : "",
    (text) => {
      if (!text.trim()) return { commit: () => set({ mock_output: null }) };
      try {
        const items = JSON.parse(text) as Json;
        if (Array.isArray(items) && items.every(isItem)) {
          return { commit: () => set({ mock_output: items as unknown as Item[] }) };
        }
      } catch {
        // Reported below.
      }
      return { error: 'Enter a list of items, such as [{"json": {"id": 1}}].' };
    },
  );

  return (
    <>
      <Field label="When this step fails">
        {(control) => (
          <Choice control={control} value={node.on_error ?? "stop"} options={ON_ERROR} onChange={(v) => set({ on_error: v as WorkflowNode["on_error"] })} />
        )}
      </Field>
      <Field label="Attempts" hint="1 to 10. More than 1 retries errors that may pass." error={attempts.error}>
        {(control) => <Input {...control} inputMode="numeric" value={attempts.text} onChange={(e) => attempts.onChange(e.currentTarget.value)} onBlur={attempts.onBlur} />}
      </Field>
      {retry.max_attempts > 1 && (
        <>
          <Field label="Delay between attempts" error={delayError ?? undefined}>
            {(control) => (
              <DurationInput control={control} label="Delay between attempts" value={retry.delay_ms} onChange={(ms) => set({ retry: { ...retry, delay_ms: ms ?? DEFAULT_RETRY.delay_ms } })} onError={setDelayError} />
            )}
          </Field>
          <Field label="Backoff">
            {(control) => (
              <Choice control={control} value={retry.backoff} options={BACKOFF} onChange={(v) => set({ retry: { ...retry, backoff: v as "fixed" | "exponential" } })} />
            )}
          </Field>
        </>
      )}
      <Field label="Step timeout" hint="Leave empty for no step limit." error={timeoutError ?? undefined}>
        {(control) => <DurationInput control={control} label="Step timeout" value={node.timeout_ms ?? null} onChange={(ms) => set({ timeout_ms: ms })} onError={setTimeoutError} />}
      </Field>
      <CheckField
        label="Always output data"
        hint="Emits one empty item when the step produces nothing."
        checked={node.always_output ?? false}
        onChange={(always_output) => set({ always_output })}
      />
      <Field label="Mock data" hint="Items used instead of running this step in manual test runs." error={mock.error}>
        {(control) => (
          <Textarea {...control} className="max-h-60 font-mono text-sm" spellcheck={false} value={mock.text} onChange={(e) => mock.onChange(e.currentTarget.value)} onBlur={mock.onBlur} />
        )}
      </Field>
      <Field label="Notes">
        {(control) => <Textarea {...control} value={node.notes ?? ""} onChange={(e) => set({ notes: e.currentTarget.value })} />}
      </Field>
    </>
  );
}
