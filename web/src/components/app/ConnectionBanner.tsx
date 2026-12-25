import { useQueryClient } from "@tanstack/react-query";
import { WifiOffIcon } from "lucide-react";
import { useCallback, useEffect } from "react";

import { Button } from "@/components/ui/button";
import { api } from "@/lib/api";
import { connectionLost } from "@/lib/status";

const RETRY_MS = 5000;

/** Shown while the server cannot be reached; checks again until it can. */
export function ConnectionBanner() {
  const lost = connectionLost.use();
  const queryClient = useQueryClient();

  const check = useCallback(async () => {
    try {
      await api.health();
    } catch {
      return; // Still unreachable.
    }
    await queryClient.invalidateQueries();
  }, [queryClient]);

  useEffect(() => {
    const offline = () => connectionLost.set(true);
    window.addEventListener("offline", offline);
    window.addEventListener("online", check);
    return () => {
      window.removeEventListener("offline", offline);
      window.removeEventListener("online", check);
    };
  }, [check]);

  useEffect(() => {
    if (!lost) return;
    const timer = setInterval(check, RETRY_MS);
    return () => clearInterval(timer);
  }, [lost, check]);

  // The live region stays mounted so that its message is announced.
  return (
    <div role="status" className="pointer-events-none fixed inset-x-0 top-[60px] z-[60] flex justify-center px-4 empty:hidden">
      {lost && (
        <div className="pointer-events-auto flex items-center gap-3 rounded-lg border bg-card py-2 pr-2 pl-4 shadow-(--shadow-overlay)">
          <WifiOffIcon aria-hidden className="size-4 shrink-0 text-failed" />
          <span>Connection lost. Trying to reconnect.</span>
          <Button variant="outline" size="sm" onClick={() => void check()}>
            Retry now
          </Button>
        </div>
      )}
    </div>
  );
}
