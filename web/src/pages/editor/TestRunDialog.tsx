import { ExternalLinkIcon } from "lucide-react";
import { useState, type FormEvent } from "react";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { Textarea } from "@/components/ui/textarea";
import { ListenPanel, type ListenSaveCheck, type StartOutcome } from "@/features/run-live";
import type { Item, JsonObject, ManualRunRequest } from "@/lib/api/types";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";

export interface TriggerOption {
  id: string;
  name: string;
  type: string;
  path: string;
}

const isObject = (value: unknown): value is JsonObject =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const isItem = (value: unknown): value is Item =>
  isObject(value) &&
  Object.keys(value).length === 1 &&
  isObject(value.json) &&
  !Array.isArray(value.json);

/**
 * Reads the test input: an item list, a list of objects, or one object. No input means one
 * empty item, as on the server.
 */
export function parseRunInput(text: string): { ok: true; items: Item[] } | { ok: false; message: string } {
  if (!text.trim()) return { ok: true, items: [{ json: {} }] };
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return { ok: false, message: 'Enter valid JSON, such as [{"json": {"message": "Hi"}}].' };
  }
  if (Array.isArray(value)) {
    if (value.length === 0) return { ok: true, items: [{ json: {} }] };
    if (value.every(isItem)) return { ok: true, items: value };
    if (value.every(isObject)) return { ok: true, items: value.map((json) => ({ json })) };
    return { ok: false, message: 'Each input entry must be an object, or an item like {"json": {...}}.' };
  }
  if (isObject(value)) return { ok: true, items: [{ json: value }] };
  return { ok: false, message: "Enter an object or a list of items." };
}

export interface TestRunDialogProps {
  workflowId: string;
  triggers: readonly TriggerOption[];
  /** Pre-selected trigger, such as the one being edited. */
  initialTriggerId?: string | null;
  /** A selected step that can be run alone. */
  targetNodeId?: string | null;
  targetNodeName?: string | null;
  /** Start on the single-step option, from the inspector's Test step. */
  initialTarget?: "all" | "step";
  onStart: (request: ManualRunRequest) => Promise<StartOutcome>;
  /** Saves the draft before listening for a test event. */
  ensureSaved?: () => Promise<ListenSaveCheck>;
  /** A test event started a run; follow it. */
  onTestEvent?: (runId: string, triggerNode: string) => void;
  onClose: () => void;
}

function defaultTrigger(triggers: readonly TriggerOption[]): string {
  return triggers.find((t) => t.type === "trigger.manual")?.id ?? triggers[0]?.id ?? "";
}

export function TestRunDialog({
  workflowId,
  triggers,
  initialTriggerId,
  targetNodeId,
  targetNodeName,
  initialTarget = "all",
  onStart,
  ensureSaved,
  onTestEvent,
  onClose,
}: TestRunDialogProps) {
  const [trigger, setTrigger] = useState(() =>
    triggers.some((t) => t.id === initialTriggerId) ? initialTriggerId! : defaultTrigger(triggers),
  );
  const [target, setTarget] = useState<"all" | "step">(
    initialTarget === "step" && targetNodeId ? "step" : "all",
  );
  const [text, setText] = useState("");
  const [touched, setTouched] = useState(false);
  const [inputError, setInputError] = useState<string | null>(null);
  const [startError, setStartError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const selected = triggers.find((t) => t.id === trigger) ?? null;
  const canRunStep = Boolean(targetNodeId && targetNodeName);

  const validate = (value: string) => {
    const parsed = parseRunInput(value);
    setInputError(parsed.ok ? null : parsed.message);
    return parsed;
  };

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (submitting) return;
    setTouched(true);
    setStartError(null);
    const parsed = validate(text);
    if (!parsed.ok) return;
    if (!selected) {
      setStartError("Add a trigger step before running this workflow.");
      return;
    }
    const request: ManualRunRequest = { trigger_node: selected.id, input: parsed.items };
    if (target === "step" && targetNodeId) request.target_node = targetNodeId;
    setSubmitting(true);
    try {
      const outcome = await onStart(request);
      if (outcome.ok) {
        onClose();
      } else {
        setStartError(outcome.message);
      }
    } finally {
      setSubmitting(false);
    }
  }

  const publicLink =
    selected && selected.path && (selected.type === "trigger.chat" || selected.type === "trigger.form")
      ? {
          url: `/${selected.type === "trigger.chat" ? "chat" : "form"}/${selected.path
            .split("/")
            .map(encodeURIComponent)
            .join("/")}`,
          kind: selected.type === "trigger.chat" ? "chat" : "form",
        }
      : null;

  return (
    <Dialog open onOpenChange={(next) => !next && !submitting && onClose()}>
      <DialogContent className="sm:max-w-[520px]">
        <DialogHeader>
          <DialogTitle>{initialTarget === "step" ? "Test step" : "Test run"}</DialogTitle>
          <DialogDescription>
            Saves the draft and runs it. Published versions and active runs are not changed.
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={(event) => void submit(event)} className="flex flex-col gap-4" noValidate>
          {triggers.length === 0 ? (
            <p role="alert" className="rounded-md border border-waiting/40 bg-waiting/5 p-3 text-sm text-waiting">
              This workflow has no trigger. Add a trigger step before running it.
            </p>
          ) : (
            <>
              <Field label="Trigger">
                {(control) => (
                  <Select value={trigger} onValueChange={setTrigger}>
                    <SelectTrigger {...control}>
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      {triggers.map((option) => (
                        <SelectItem key={option.id} value={option.id}>
                          {option.name}
                        </SelectItem>
                      ))}
                    </SelectContent>
                  </Select>
                )}
              </Field>
              {canRunStep ? (
                <Field label="Run" hint={target === "step" ? `Stops after ${targetNodeName}.` : undefined}>
                  {(control) => (
                    <Select value={target} onValueChange={(value) => setTarget(value as "all" | "step")}>
                      <SelectTrigger {...control}>
                        <SelectValue />
                      </SelectTrigger>
                      <SelectContent>
                        <SelectItem value="all">Whole workflow</SelectItem>
                        <SelectItem value="step">Only {targetNodeName}</SelectItem>
                      </SelectContent>
                    </Select>
                  )}
                </Field>
              ) : null}
              <Field
                label="Input"
                hint='Items as JSON, such as [{"json": {"message": "Hi"}}]. Leave empty to pass one empty item.'
                error={touched ? (inputError ?? undefined) : undefined}
              >
                {(control) => (
                  <Textarea
                    {...control}
                    value={text}
                    spellcheck={false}
                    className="max-h-48 font-mono text-sm"
                    placeholder='[{"json": {}}]'
                    onChange={(event) => {
                      setText(event.currentTarget.value);
                      if (touched) validate(event.currentTarget.value);
                    }}
                    onBlur={() => {
                      setTouched(true);
                      validate(text);
                    }}
                  />
                )}
              </Field>
              {publicLink ? (
                <a
                  href={publicLink.url}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex w-fit items-center gap-1 text-sm text-muted-foreground underline underline-offset-4 hover:text-foreground"
                >
                  Open public {publicLink.kind} page
                  <ExternalLinkIcon aria-hidden className="size-3.5" />
                </a>
              ) : null}
              {selected && selected.type === "trigger.webhook" && selected.path ? (
                <div className="border-t pt-3">
                  <ListenPanel
                    key={`${selected.id}-${selected.path}`}
                    workflowId={workflowId}
                    triggerNode={selected.id}
                    triggerName={selected.name}
                    onRun={onTestEvent}
                    beforeListen={ensureSaved}
                  />
                </div>
              ) : null}
            </>
          )}
          {startError ? (
            <p role="alert" className="rounded-md border border-failed/40 bg-failed/5 p-2 text-sm text-failed">
              {startError}
            </p>
          ) : null}
          <DialogFooter>
            <Button type="button" variant="outline" disabled={submitting} onClick={onClose}>
              Cancel
            </Button>
            <Button
              type="submit"
              loading={submitting}
              disabled={triggers.length === 0}
            >
              {target === "step" && canRunStep ? `Run ${targetNodeName}` : "Run workflow"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
