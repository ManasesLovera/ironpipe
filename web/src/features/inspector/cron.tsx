import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import type { FieldControlProps } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { api } from "@/lib/api";

import { explainCron, isExpression } from "./params";

function useDebounced<Value>(value: Value, ms: number) {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), ms);
    return () => clearTimeout(timer);
  }, [value, ms]);
  return debounced;
}

function formatRun(timestamp: string, timeZone: string) {
  const options: Intl.DateTimeFormatOptions = { dateStyle: "medium", timeStyle: "short" };
  try {
    return new Intl.DateTimeFormat(undefined, { ...options, timeZone }).format(new Date(timestamp));
  } catch {
    // A timezone the browser does not know.
    return new Intl.DateTimeFormat(undefined, options).format(new Date(timestamp));
  }
}

/** The schedule in words and its next runs, below the cron input. */
function Preview({ cron, timezone }: { cron: string; timezone: string }) {
  const settled = useDebounced(cron, 400);
  const explained = explainCron(cron);
  const preview = useQuery({
    queryKey: ["schedule-preview", settled, timezone],
    queryFn: () => api.previewSchedule({ cron: settled, timezone, count: 5 }),
    enabled: "text" in explainCron(settled),
  });
  if (!cron.trim() || "error" in explained) return null;
  return (
    <div className="text-xs text-muted-foreground">
      <p className="text-foreground">{explained.text}</p>
      {cron === settled && preview.data && (
        <>
          <p className="mt-2">Next runs ({timezone}):</p>
          <ul aria-label="Next runs" className="tabular-nums">
            {preview.data.next.map((run) => (
              <li key={run}>{formatRun(run, timezone)}</li>
            ))}
          </ul>
        </>
      )}
      {cron === settled && preview.error && <p role="alert" className="text-destructive">{preview.error.message}</p>}
    </div>
  );
}

export function CronInput({ control, value, timezone, onChange, onBlur }: {
  control: FieldControlProps;
  value: string;
  timezone: string;
  onChange: (value: string) => void;
  onBlur: () => void;
}) {
  return (
    <>
      <Input {...control} className="font-mono" spellcheck={false} value={value} onChange={(e) => onChange(e.currentTarget.value)} onBlur={onBlur} />
      {!isExpression(value) && <Preview cron={value} timezone={timezone} />}
    </>
  );
}
