import { useState } from "react";

import { Button } from "@/components/ui/button";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetFooter,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import type { WorkflowSettings, WorkflowSummary } from "@/lib/api/types";

const SAVE_RUNS: { value: WorkflowSettings["save_runs"]; label: string }[] = [
  { value: "all", label: "Save every run" },
  { value: "failed", label: "Save failed runs only" },
  { value: "none", label: "Don't save finished runs" },
];

const NONE = "__none__";

function validTimezone(value: string): boolean {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: value });
    return true;
  } catch {
    return false;
  }
}

function secondsText(ms: number): string {
  const seconds = ms / 1000;
  return Number.isInteger(seconds) ? String(seconds) : String(Number(seconds.toFixed(3)));
}

export interface WorkflowSettingsDialogProps {
  workflowId: string;
  workflowName: string;
  settings: WorkflowSettings;
  workflows: readonly WorkflowSummary[];
  onChange: (patch: Partial<WorkflowSettings>) => void;
  onClose: () => void;
  /** Small screens show the settings without editing. */
  readOnly?: boolean;
}

export function WorkflowSettingsDialog({
  workflowId,
  workflowName,
  settings,
  workflows,
  onChange,
  onClose,
  readOnly = false,
}: WorkflowSettingsDialogProps) {
  const [timezone, setTimezone] = useState(settings.timezone);
  const [timezoneError, setTimezoneError] = useState<string | null>(null);
  const [timeout, setTimeoutMs] = useState(() => secondsText(settings.timeout_ms));
  const [timeoutError, setTimeoutError] = useState<string | null>(null);

  const commitTimezone = () => {
    if (readOnly) return;
    const trimmed = timezone.trim();
    if (!trimmed) {
      setTimezoneError("Enter a time zone, such as Europe/Madrid.");
      return;
    }
    if (!validTimezone(trimmed)) {
      setTimezoneError(`"${trimmed}" is not a time zone. Use a name such as Europe/Madrid.`);
      return;
    }
    setTimezoneError(null);
    if (trimmed !== settings.timezone) onChange({ timezone: trimmed });
  };

  const commitTimeout = () => {
    if (readOnly) return;
    const trimmed = timeout.trim();
    const value = Number(trimmed);
    if (!trimmed || !Number.isFinite(value) || value < 0) {
      setTimeoutError("Enter a number of seconds, zero or more.");
      return;
    }
    const ms = Math.round(value * 1000);
    if (!Number.isSafeInteger(ms)) {
      setTimeoutError("Enter a smaller number of seconds.");
      return;
    }
    setTimeoutError(null);
    if (ms !== settings.timeout_ms) onChange({ timeout_ms: ms });
  };

  const options = workflows
    .filter((w) => w.id !== workflowId)
    .map((w) => ({ value: w.id, label: w.name }));
  if (settings.error_workflow && !options.some((o) => o.value === settings.error_workflow)) {
    options.push({ value: settings.error_workflow, label: "Missing workflow" });
  }
  options.unshift({ value: NONE, label: "None" });

  return (
    <Sheet open onOpenChange={(open) => !open && onClose()}>
      <SheetContent side="right" className="gap-0 data-[side=right]:w-full data-[side=right]:sm:max-w-md">
        <SheetHeader className="border-b px-4 py-4">
          <SheetTitle>Workflow settings</SheetTitle>
          <SheetDescription>
            {workflowName}. {readOnly ? "Read-only on small screens." : "Changes save automatically."}
          </SheetDescription>
        </SheetHeader>
        <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto p-4">
          <Field
            label="Time zone"
            hint="Used by schedules and by $now, such as America/Santo_Domingo."
            error={timezoneError ?? undefined}
          >
            {(control) => (
              <Input
                {...control}
                value={timezone}
                spellcheck={false}
                disabled={readOnly}
                onChange={(event) => setTimezone(event.currentTarget.value)}
                onBlur={commitTimezone}
              />
            )}
          </Field>
          <Field
            label="Timeout in seconds"
            hint="Counts active time, not time spent waiting."
            error={timeoutError ?? undefined}
          >
            {(control) => (
              <Input
                {...control}
                inputMode="decimal"
                value={timeout}
                disabled={readOnly}
                onChange={(event) => setTimeoutMs(event.currentTarget.value)}
                onBlur={commitTimeout}
              />
            )}
          </Field>
          <Field label="When this workflow fails" hint="The workflow to run when this one fails.">
            {(control) => (
              <Select
                value={settings.error_workflow ?? NONE}
                disabled={readOnly}
                onValueChange={(value) => !readOnly && onChange({ error_workflow: value === NONE ? null : value })}
              >
                <SelectTrigger {...control} disabled={readOnly}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {options.map((option) => (
                    <SelectItem key={option.value} value={option.value}>
                      {option.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          </Field>
          <Field
            label="Save runs"
            hint="Active and waiting runs are always stored. This applies when a run ends."
          >
            {(control) => (
              <Select
                value={settings.save_runs}
                disabled={readOnly}
                onValueChange={(value) => !readOnly && onChange({ save_runs: value as WorkflowSettings["save_runs"] })}
              >
                <SelectTrigger {...control} disabled={readOnly}>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {SAVE_RUNS.map((option) => (
                    <SelectItem key={option.value} value={option.value}>
                      {option.label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          </Field>
        </div>
        <SheetFooter className="border-t">
          <Button onClick={onClose}>Done</Button>
        </SheetFooter>
      </SheetContent>
    </Sheet>
  );
}
