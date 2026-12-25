import { CircleAlertIcon } from "lucide-react";
import { useState } from "react";

import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Loading } from "@/components/ui/spinner";

import type { SaveOutcome } from "./autosave";

export interface ConflictState {
  latest: { revision: number; updated_at: string; draft: { nodes: unknown[] } } | null;
  loading: boolean;
  message: string;
}

/**
 * Shown when another tab or person saved this workflow first. Saving stays
 * stopped until the person chooses which copy wins.
 */
export function ConflictDialog({
  conflict,
  onResolve,
}: {
  conflict: ConflictState;
  onResolve: (choice: "mine" | "theirs") => Promise<SaveOutcome>;
}) {
  const [pending, setPending] = useState<"mine" | "theirs" | null>(null);
  const busy = conflict.loading || pending !== null;
  const latest = conflict.latest;

  const choose = async (choice: "mine" | "theirs") => {
    setPending(choice);
    try {
      await onResolve(choice);
    } finally {
      setPending(null);
    }
  };

  return (
    <Dialog open onOpenChange={() => {}}>
      <DialogContent showCloseButton={false} onEscapeKeyDown={(event) => event.preventDefault()}>
        <DialogHeader>
          <DialogTitle>This workflow changed in another tab</DialogTitle>
          <DialogDescription>
            Another tab or person saved a newer version. Your edits are still here.
          </DialogDescription>
        </DialogHeader>
        {conflict.loading ? (
          <Loading label="Loading the latest version" />
        ) : latest ? (
          <p className="text-sm text-muted-foreground">
            Revision {latest.revision} has {latest.draft.nodes.length}{" "}
            {latest.draft.nodes.length === 1 ? "step" : "steps"} and was saved{" "}
            {formatSavedAt(latest.updated_at)}.
          </p>
        ) : (
          <p className="text-sm text-muted-foreground">The latest version could not be loaded yet.</p>
        )}
        {!conflict.loading && conflict.message ? (
          <p role="alert" className="flex items-start gap-2 rounded-md border border-failed/40 bg-failed/5 p-2 text-sm text-failed">
            <CircleAlertIcon aria-hidden className="mt-0.5 size-4 shrink-0" />
            <span className="min-w-0 break-words">{conflict.message}</span>
          </p>
        ) : null}
        <p className="text-sm text-muted-foreground">
          Keep your changes to replace the newer version, or load the latest version and discard your edits.
        </p>
        <DialogFooter>
          <Button variant="outline" loading={pending === "theirs"} disabled={busy} onClick={() => void choose("theirs")}>
            Load latest version
          </Button>
          <Button loading={pending === "mine"} disabled={busy} onClick={() => void choose("mine")}>
            Keep my changes
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function formatSavedAt(value: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "recently";
  return date.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}
