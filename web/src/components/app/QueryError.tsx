import { CircleXIcon } from "lucide-react";

import { Button } from "@/components/ui/button";

/** A failed load, with what happened and a way to try again. */
export function QueryError({ error, onRetry }: { error: Error; onRetry?: () => void }) {
  return (
    <div role="alert" className="flex flex-col items-center gap-3 px-4 py-12 text-center">
      <CircleXIcon aria-hidden className="size-6 text-failed" />
      <p className="max-w-sm">{error.message}</p>
      {onRetry && (
        <Button variant="outline" onClick={onRetry}>
          Try again
        </Button>
      )}
    </div>
  );
}
