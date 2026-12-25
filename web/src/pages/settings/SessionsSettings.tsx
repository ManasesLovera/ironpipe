import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { toast } from "sonner";

import { QueryError } from "@/components/app/QueryError";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ConfirmDialog } from "@/components/ui/confirm-dialog";
import { Loading } from "@/components/ui/spinner";
import { api, type Session } from "@/lib/api";
import { sessionExpired } from "@/lib/status";

import { formatTimestamp } from "./format";
import { SettingsSection } from "./Sections";

function deviceName(session: Session) {
  return session.user_agent ?? "Unknown device";
}

export function SessionsSettings() {
  const queryClient = useQueryClient();
  const sessions = useQuery({
    queryKey: ["sessions"],
    queryFn: ({ signal }) => api.sessions(signal),
  });
  const [revokeTarget, setRevokeTarget] = useState<Session | null>(null);

  const rows = sessions.data ?? [];

  return (
    <SettingsSection
      title="Active sessions"
      description="Browsers and devices that are signed in to this server."
    >
      {sessions.error ? (
        <QueryError error={sessions.error} onRetry={() => void sessions.refetch()} />
      ) : sessions.isLoading ? (
        <Loading />
      ) : rows.length === 0 ? (
        <p className="text-sm text-muted-foreground">No active sessions.</p>
      ) : (
        <ul className="flex flex-col divide-y rounded-md border">
          {rows.map((session) => {
            const device = deviceName(session);
            return (
              <li
                key={session.id}
                className="flex flex-col gap-3 p-3 sm:flex-row sm:items-center sm:justify-between"
              >
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-medium break-words">{device}</span>
                    {session.current && <Badge variant="outline">This device</Badge>}
                  </div>
                  <p className="mt-1 text-xs text-muted-foreground">
                    Signed in {formatTimestamp(session.created_at)} · Last active{" "}
                    {formatTimestamp(session.last_seen_at)}
                    {session.ip ? ` · ${session.ip}` : ""}
                  </p>
                </div>
                <Button
                  variant="destructive"
                  size="sm"
                  className="self-start sm:self-auto"
                  onClick={() => setRevokeTarget(session)}
                  aria-label={
                    session.current ? "Sign out this device" : `Revoke session for ${device}`
                  }
                >
                  {session.current ? "Sign out" : "Revoke"}
                </Button>
              </li>
            );
          })}
        </ul>
      )}

      <ConfirmDialog
        open={revokeTarget !== null}
        onOpenChange={(open) => {
          if (!open) setRevokeTarget(null);
        }}
        title={revokeTarget?.current ? "Sign out this device?" : "Revoke this session?"}
        description={
          revokeTarget
            ? `${deviceName(revokeTarget)}${revokeTarget.ip ? ` (${revokeTarget.ip})` : ""} will be signed out immediately.${revokeTarget.current ? " You will need to sign in again." : ""}`
            : ""
        }
        confirmLabel={revokeTarget?.current ? "Sign out device" : "Revoke session"}
        destructive
        onConfirm={async () => {
          if (!revokeTarget) return;
          const target = revokeTarget;
          await api.deleteSession(target.id);
          queryClient.setQueryData<Session[]>(["sessions"], (old = []) =>
            old.filter((session) => session.id !== target.id),
          );
          void queryClient.invalidateQueries({ queryKey: ["sessions"] });
          toast.success(target.current ? "Signed out this device" : "Session revoked");
          if (target.current) sessionExpired.set(true);
        }}
      />
    </SettingsSection>
  );
}
