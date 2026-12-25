import { CheckIcon, CircleAlertIcon, CircleIcon, LoaderCircleIcon } from "lucide-react";

import { cn } from "@/lib/utils";

import type { SaveState } from "./autosave";

export function SaveStatus({ state }: { state: SaveState }) {
  if (state.kind === "saved") {
    return (
      <span role="status" aria-live="polite" className="inline-flex items-center gap-1 text-xs text-muted-foreground">
        <CheckIcon aria-hidden className="size-3.5" />
        Saved
      </span>
    );
  }
  if (state.kind === "saving") {
    return (
      <span role="status" aria-live="polite" className="inline-flex items-center gap-1 text-xs text-muted-foreground">
        <LoaderCircleIcon aria-hidden className="size-3.5 motion-safe:animate-spin" />
        Saving…
      </span>
    );
  }
  if (state.kind === "unsaved") {
    return (
      <span role="status" aria-live="polite" className="inline-flex items-center gap-1 text-xs text-muted-foreground">
        <CircleIcon aria-hidden className="size-3.5" />
        Unsaved changes
      </span>
    );
  }
  if (state.kind === "conflict") {
    return (
      <span role="status" aria-live="polite" className="inline-flex items-center gap-1 text-xs text-failed">
        <CircleAlertIcon aria-hidden className="size-3.5" />
        Save conflict
      </span>
    );
  }
  return (
    <span
      role="status"
      aria-live="polite"
      title={state.message}
      className={cn("inline-flex items-center gap-1 text-xs text-failed")}
    >
      <CircleAlertIcon aria-hidden className="size-3.5" />
      Not saved
    </span>
  );
}
