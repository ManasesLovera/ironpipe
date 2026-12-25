import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useBlocker } from "@tanstack/react-router";
import { TriangleAlertIcon } from "lucide-react";
import {
  useCallback,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FormEvent,
} from "react";
import { toast } from "sonner";

import { QueryError } from "@/components/app/QueryError";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { api, ApiError, type Issue, type Settings } from "@/lib/api";

import { SettingsSection } from "./Sections";

const MAX_RETENTION_DAYS = 3650;
const MAX_CONCURRENT_RUNS = 1000;
const SELECT_CLASS =
  "h-[34px] w-full rounded-md border border-input bg-card px-2 text-base aria-invalid:border-destructive disabled:pointer-events-none disabled:opacity-50";

const RESTART_LABELS: Partial<Record<keyof Settings, string>> = {
  timezone: "the timezone",
  run_retention_days: "the retention period",
  public_url: "the public URL",
  max_concurrent_runs: "the maximum concurrent runs",
};

interface FormValues {
  timezone: string;
  run_retention_days: string;
  public_url: string;
  max_concurrent_runs: string;
}

type FieldKey = keyof FormValues;

function toForm(settings: Settings): FormValues {
  return {
    timezone: settings.timezone,
    run_retention_days: String(settings.run_retention_days),
    public_url: settings.public_url,
    max_concurrent_runs: String(settings.max_concurrent_runs),
  };
}

function sameForm(a: FormValues, b: FormValues) {
  return (Object.keys(a) as FieldKey[]).every((key) => a[key] === b[key]);
}

function parseWhole(text: string): number | undefined {
  const trimmed = text.trim();
  if (!/^\d+$/.test(trimmed)) return undefined;
  const value = Number(trimmed);
  return Number.isSafeInteger(value) ? value : undefined;
}

function validateField(key: FieldKey, values: FormValues): string | undefined {
  switch (key) {
    case "timezone": {
      const timezone = values.timezone.trim();
      if (!timezone) return "Choose a timezone.";
      try {
        new Intl.DateTimeFormat(undefined, { timeZone: timezone });
      } catch {
        return "Choose a valid timezone.";
      }
      return undefined;
    }
    case "run_retention_days": {
      const days = parseWhole(values.run_retention_days);
      if (days === undefined || days < 1 || days > MAX_RETENTION_DAYS) {
        return `Enter a number of days from 1 to ${MAX_RETENTION_DAYS}.`;
      }
      return undefined;
    }
    case "public_url": {
      const raw = values.public_url.trim();
      try {
        const url = new URL(raw);
        if (url.protocol !== "http:" && url.protocol !== "https:") throw new Error("protocol");
      } catch {
        return "Enter a full URL starting with http:// or https://, such as http://localhost:7878.";
      }
      return undefined;
    }
    case "max_concurrent_runs": {
      const runs = parseWhole(values.max_concurrent_runs);
      if (runs === undefined || runs < 1 || runs > MAX_CONCURRENT_RUNS) {
        return `Enter a number from 1 to ${MAX_CONCURRENT_RUNS}.`;
      }
      return undefined;
    }
  }
}

/** Settings that load and save together, with validation and leave protection. */
export function GeneralSettings() {
  const settings = useQuery({
    queryKey: ["settings"],
    queryFn: ({ signal }) => api.settings(signal),
  });

  return (
    <SettingsSection
      title="General"
      description="Timezones, retention, and how ironpipe presents itself to the outside."
    >
      {settings.data ? (
        <GeneralForm settings={settings.data} />
      ) : settings.error ? (
        <QueryError error={settings.error} onRetry={() => void settings.refetch()} />
      ) : (
        <Loading />
      )}
    </SettingsSection>
  );
}

function GeneralForm({ settings }: { settings: Settings }) {
  const queryClient = useQueryClient();
  const [draft, setDraft] = useState<FormValues | null>(null);
  const [savedBaseline, setSavedBaseline] = useState<{
    from: Settings;
    values: FormValues;
  } | null>(null);
  const [touched, setTouched] = useState<Partial<Record<FieldKey, boolean>>>({});
  const [submitted, setSubmitted] = useState(false);
  const [serverIssues, setServerIssues] = useState<Issue[]>([]);
  const [saveError, setSaveError] = useState<string>();
  const [restartRequired, setRestartRequired] = useState<(keyof Settings)[]>([]);

  const settingsRef = useRef(settings);
  useLayoutEffect(() => {
    settingsRef.current = settings;
  }, [settings]);

  const fetchedBaseline = toForm(settings);
  // Keep the just-saved baseline only until useQuery delivers a new settings object.
  const staleSaved =
    savedBaseline !== null &&
    settings === savedBaseline.from &&
    !sameForm(fetchedBaseline, savedBaseline.values);
  const baseline = staleSaved ? savedBaseline.values : fetchedBaseline;
  const values = draft ?? baseline;
  const dirty = draft !== null && !sameForm(draft, baseline);

  const zones = useMemo(() => {
    const all = Intl.supportedValuesOf("timeZone");
    const extras = ["UTC", baseline.timezone].filter(
      (zone, index, list) => !all.includes(zone) && list.indexOf(zone) === index,
    );
    return [...extras, ...all];
  }, [baseline.timezone]);

  const save = useMutation({ mutationFn: api.saveSettings });

  // Kept in a ref so the blocker callback always reads the latest value.
  const dirtyRef = useRef(dirty);
  useLayoutEffect(() => {
    dirtyRef.current = dirty;
  }, [dirty]);
  const shouldBlock = useCallback(() => dirtyRef.current, []);
  const blocker = useBlocker({
    shouldBlockFn: shouldBlock,
    withResolver: true,
    enableBeforeUnload: dirty,
    disabled: !dirty,
  });

  // Also covers histories that do not wire the browser unload event.
  useLayoutEffect(() => {
    if (!dirty) return;
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => window.removeEventListener("beforeunload", onBeforeUnload);
  }, [dirty]);

  const busy = save.isPending;

  function clearErrors() {
    setServerIssues([]);
    setSaveError(undefined);
  }

  function updateField(key: FieldKey, value: string, target?: HTMLInputElement | HTMLSelectElement) {
    if (busy) {
      if (target) target.value = values[key];
      return;
    }
    setDraft({ ...(draft ?? baseline), [key]: value });
    clearErrors();
  }

  function touch(key: FieldKey) {
    setTouched((current) => (current[key] ? current : { ...current, [key]: true }));
  }

  function discard() {
    if (busy) return;
    setDraft(null);
    setTouched({});
    setSubmitted(false);
    clearErrors();
  }

  function fieldError(key: FieldKey) {
    const fromServer = serverIssues.find((issue) => issue.path === key)?.message;
    if (fromServer) return fromServer;
    if (!submitted && !touched[key]) return undefined;
    return validateField(key, values);
  }

  function submit(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    setSubmitted(true);
    clearErrors();
    const keys: FieldKey[] = [
      "timezone",
      "run_retention_days",
      "public_url",
      "max_concurrent_runs",
    ];
    if (keys.some((key) => validateField(key, values) !== undefined)) return;

    const payload: Settings = {
      timezone: values.timezone.trim(),
      run_retention_days: Number(values.run_retention_days.trim()),
      public_url: values.public_url.trim(),
      max_concurrent_runs: Number(values.max_concurrent_runs.trim()),
    };
    const sentForm = values;
    save.mutate(payload, {
      onSuccess: (updated) => {
        const next: Settings = {
          timezone: updated.timezone,
          run_retention_days: updated.run_retention_days,
          public_url: updated.public_url,
          max_concurrent_runs: updated.max_concurrent_runs,
        };
        setSavedBaseline({ from: settingsRef.current, values: toForm(next) });
        queryClient.setQueryData<Settings>(["settings"], next);
        void queryClient.invalidateQueries({ queryKey: ["settings"] });
        void queryClient.invalidateQueries({ queryKey: ["me"] });
        // Keep any edit made while the request was in flight.
        setDraft((current) =>
          current !== null && !sameForm(current, sentForm) ? current : null,
        );
        setTouched({});
        setSubmitted(false);
        clearErrors();
        setRestartRequired(updated.restart_required);
        toast.success("Settings saved");
      },
      onError: (cause) => {
        if (cause instanceof ApiError) {
          setServerIssues(cause.issues);
          setSaveError(cause.message);
        } else {
          setSaveError(
            cause instanceof Error ? cause.message : "Could not save settings. Try again.",
          );
        }
      },
    });
  }

  const knownPaths = new Set<FieldKey>([
    "timezone",
    "run_retention_days",
    "public_url",
    "max_concurrent_runs",
  ]);
  const unmatchedIssue = serverIssues.find((issue) => !knownPaths.has(issue.path as FieldKey));
  const generalError =
    unmatchedIssue?.message ??
    (saveError && serverIssues.length === 0 ? saveError : undefined);

  return (
    <form noValidate className="flex flex-col gap-4" onSubmit={submit}>
      <Field
        label="Timezone"
        hint="Schedules and $now use this timezone."
        error={fieldError("timezone")}
      >
        {(control) => (
          // The native list is searchable and works well on phones.
          <select
            {...control}
            className={SELECT_CLASS}
            disabled={busy}
            value={values.timezone}
            onChange={(event) => updateField("timezone", event.currentTarget.value, event.currentTarget)}
            onBlur={() => touch("timezone")}
          >
            {zones.map((zone) => (
              <option key={zone} value={zone}>
                {zone}
              </option>
            ))}
          </select>
        )}
      </Field>

      <div className="grid gap-4 sm:grid-cols-2">
        <Field
          label="Run retention (days)"
          hint="Finished runs older than this many days are deleted."
          error={fieldError("run_retention_days")}
        >
          {(control) => (
            <Input
              {...control}
              type="number"
              min={1}
              max={MAX_RETENTION_DAYS}
              step={1}
              disabled={busy}
              value={values.run_retention_days}
              onChange={(event) => updateField("run_retention_days", event.currentTarget.value, event.currentTarget)}
              onBlur={() => touch("run_retention_days")}
            />
          )}
        </Field>

        <Field
          label="Maximum concurrent runs"
          hint={`Runs that can execute at the same time, from 1 to ${MAX_CONCURRENT_RUNS}.`}
          error={fieldError("max_concurrent_runs")}
        >
          {(control) => (
            <Input
              {...control}
              type="number"
              min={1}
              max={MAX_CONCURRENT_RUNS}
              step={1}
              disabled={busy}
              value={values.max_concurrent_runs}
              onChange={(event) => updateField("max_concurrent_runs", event.currentTarget.value, event.currentTarget)}
              onBlur={() => touch("max_concurrent_runs")}
            />
          )}
        </Field>
      </div>

      <Field
        label="Public URL"
        hint="Base address for links to forms, chats, webhooks, and resume pages."
        error={fieldError("public_url")}
      >
        {(control) => (
          <Input
            {...control}
            type="url"
            inputMode="url"
            autoComplete="off"
            disabled={busy}
            value={values.public_url}
            onChange={(event) => updateField("public_url", event.currentTarget.value, event.currentTarget)}
            onBlur={() => touch("public_url")}
          />
        )}
      </Field>

      {restartRequired.length > 0 && (
        <div
          role="status"
          className="flex items-start gap-2 rounded-md border border-waiting/40 bg-panel px-3 py-2 text-sm"
        >
          <TriangleAlertIcon aria-hidden className="mt-0.5 size-4 shrink-0 text-waiting" />
          <p>
            Restart ironpipe to apply{" "}
            {restartRequired
              .map((key) => RESTART_LABELS[key] ?? key)
              .join(" and ")}
            .
          </p>
        </div>
      )}

      {generalError && (
        <p role="alert" className="text-sm text-destructive">
          {generalError}
        </p>
      )}

      <div className="flex flex-wrap justify-end gap-2">
        {dirty && (
          <Button type="button" variant="outline" disabled={busy} onClick={discard}>
            Discard changes
          </Button>
        )}
        <Button type="submit" loading={busy} disabled={!dirty || busy}>
          Save settings
        </Button>
      </div>

      <ConfirmDialog
        open={blocker.status === "blocked"}
        onOpenChange={(open) => {
          if (!open) blocker.reset?.();
        }}
        title="Discard unsaved changes?"
        description="Your settings changes have not been saved. Leaving this page discards them."
        confirmLabel="Discard changes"
        destructive
        onConfirm={() => {
          blocker.proceed?.();
        }}
      />
    </form>
  );
}
