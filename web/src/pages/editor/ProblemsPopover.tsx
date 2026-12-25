import { CircleAlertIcon, CircleCheckIcon, TriangleAlertIcon } from "lucide-react";
import { useState } from "react";

import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import type { ValidationReport } from "@/lib/api/types";

export function ProblemsPopover({
  problems,
  onSelect,
}: {
  problems: ValidationReport;
  onSelect: (nodeId: string | null) => void;
}) {
  const [open, setOpen] = useState(false);
  const errors = problems.errors;
  const warnings = problems.warnings;
  const count = errors.length + warnings.length;
  const label = count === 0 ? "No problems" : `${count} ${count === 1 ? "problem" : "problems"}`;

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          aria-label={`Problems: ${label}`}
          className="gap-1.5"
        >
          {errors.length > 0 ? (
            <CircleAlertIcon aria-hidden className="text-failed" />
          ) : warnings.length > 0 ? (
            <TriangleAlertIcon aria-hidden className="text-waiting" />
          ) : (
            <CircleCheckIcon aria-hidden className="text-success" />
          )}
          <span className="hidden sm:inline">Problems</span>
          <span className="rounded-full border px-1.5 text-xs tabular-nums">{count}</span>
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-96 max-w-[calc(100vw-16px)] p-0">
        <div className="border-b px-3 py-2 text-sm font-medium">
          {count === 0 ? "No problems" : `${label} in this workflow`}
        </div>
        {count === 0 ? (
          <p className="px-3 py-4 text-sm text-muted-foreground">This workflow is ready to publish and run.</p>
        ) : (
          <div className="flex max-h-80 flex-col overflow-y-auto p-1">
            {errors.length > 0 ? (
              <section aria-label="Errors" className="flex flex-col gap-0.5">
                <h3 className="px-2 py-1 text-xs font-medium text-failed">Errors · {errors.length}</h3>
                {errors.map((issue, index) => (
                  <IssueRow
                    key={`${issue.path}-${index}`}
                    tone="error"
                    message={issue.message}
                    path={issue.path}
                    onSelect={() => {
                      onSelect(issue.node_id);
                      setOpen(false);
                    }}
                    disabled={!issue.node_id}
                  />
                ))}
              </section>
            ) : null}
            {warnings.length > 0 ? (
              <section aria-label="Warnings" className="flex flex-col gap-0.5">
                <h3 className="px-2 py-1 text-xs font-medium text-waiting">Warnings · {warnings.length}</h3>
                {warnings.map((issue, index) => (
                  <IssueRow
                    key={`${issue.path}-${index}`}
                    tone="warning"
                    message={issue.message}
                    path={issue.path}
                    onSelect={() => {
                      onSelect(issue.node_id);
                      setOpen(false);
                    }}
                    disabled={!issue.node_id}
                  />
                ))}
              </section>
            ) : null}
          </div>
        )}
      </PopoverContent>
    </Popover>
  );
}

function IssueRow({
  tone,
  message,
  path,
  onSelect,
  disabled,
}: {
  tone: "error" | "warning";
  message: string;
  path: string;
  onSelect: () => void;
  disabled: boolean;
}) {
  const Icon = tone === "error" ? CircleAlertIcon : TriangleAlertIcon;
  return (
    <button
      type="button"
      disabled={disabled}
      onClick={onSelect}
      className="flex items-start gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-muted disabled:cursor-default disabled:hover:bg-transparent"
    >
      <Icon aria-hidden className={tone === "error" ? "mt-0.5 size-3.5 shrink-0 text-failed" : "mt-0.5 size-3.5 shrink-0 text-waiting"} />
      <span className="min-w-0 flex-1">
        <span className="block">{message}</span>
        {path ? <span className="block font-mono text-xs text-muted-foreground">{path}</span> : null}
      </span>
    </button>
  );
}
